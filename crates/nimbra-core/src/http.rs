//! The HTTP connection shared by the Gmail calls, and the one the push calls use.
//!
//! `ureq::get` and friends build a new agent, and with it a new TCP and TLS connection,
//! for every request. One long-lived agent keeps connections to Google open and takes
//! them up again (keep-alive), so a request after the first one skips the handshakes.
//!
//! The agent holds no sign-in: each request carries its own `Authorization` header, so a
//! connection is safe to reuse for any account. TLS is the engine's own (`tls::https_config`:
//! Mozilla's roots, then the system's), and only HTTPS is allowed.
//!
//! `direct` is the same without following redirects, for requests that carry a token or a
//! secret in their body or headers (Microsoft Graph, the push server): a redirect could
//! take them to another host.
//!
//! A connection left idle for a while is likely closed by the other end (or, on iOS, taken
//! back while the app was suspended), and a request sent over it fails at once. ureq sends
//! again on a new connection only for a GET and only on some of those errors, so a token
//! renewal (a POST) after a quiet spell failed as "offline". So the agents are rebuilt,
//! dropping every kept connection, once they have not been used for `IDLE_LIMIT`.

use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant, SystemTime};

use anyhow::Result;

use crate::mail::Offline;

/// How long making a connection may take. A whole request's limit is set on the request
/// (`HTTP_TIMEOUT` in `gmail.rs`, longer for uploads).
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// The limit for a request that sets none.
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(20);
/// Idle connections kept per host: the list fetches a few things side by side.
const IDLE_PER_HOST: usize = 8;

/// How long the kept connections may go unused before they are dropped: well under the
/// minutes servers wait before closing an idle connection.
const IDLE_LIMIT: Duration = Duration::from_secs(30);

fn shared() -> ureq::Agent {
    builder()
        .https_only(true)
        .timeout_connect(CONNECT_TIMEOUT)
        .timeout(DEFAULT_TIMEOUT)
        .max_idle_connections(32)
        .max_idle_connections_per_host(IDLE_PER_HOST)
        .build()
}

fn no_redirects() -> ureq::Agent {
    builder()
        .https_only(true)
        .redirects(0)
        .timeout_connect(CONNECT_TIMEOUT)
        .timeout(DEFAULT_TIMEOUT)
        .max_idle_connections_per_host(2)
        .build()
}

static AGENT: LazyLock<Pool> = LazyLock::new(|| Pool::new(shared));
static DIRECT: LazyLock<Pool> = LazyLock::new(|| Pool::new(no_redirects));

/// The shared agent. Cloning a `ureq::Agent` shares its connection pool.
pub(crate) fn agent() -> ureq::Agent {
    AGENT.get()
}

/// The shared agent that follows no redirect: a 3xx is the answer.
pub(crate) fn direct() -> ureq::Agent {
    DIRECT.get()
}

/// An agent for a long answer read as it comes (JMAP's event stream): HTTPS only, no
/// redirect followed, no limit on the whole request, only on each read (`read_limit`), so a
/// stream that goes quiet for longer than its pings promised fails. A new one each time:
/// the stream holds its connection for as long as it lasts.
pub(crate) fn streaming(read_limit: Duration) -> ureq::Agent {
    builder()
        .https_only(true)
        .redirects(0)
        .timeout_connect(CONNECT_TIMEOUT)
        .timeout_read(read_limit)
        .max_idle_connections(0)
        .build()
}

/// An agent, made again (with no connection kept) when it was last handed out more than
/// `IDLE_LIMIT` ago.
struct Pool {
    make: fn() -> ureq::Agent,
    current: Mutex<(ureq::Agent, Used)>,
}

impl Pool {
    fn new(make: fn() -> ureq::Agent) -> Self {
        Pool {
            make,
            current: Mutex::new((make(), Used::now())),
        }
    }

    fn get(&self) -> ureq::Agent {
        let now = Used::now();
        let mut current = self
            .current
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if current.1.idle_until(&now) > IDLE_LIMIT {
            current.0 = (self.make)();
        }
        current.1 = now;
        current.0.clone()
    }
}

/// When an agent was used, on two clocks: `Instant` stops while the computer sleeps (on
/// Apple's systems), the wall clock does not but can be set back.
struct Used {
    at: Instant,
    wall: SystemTime,
}

impl Used {
    fn now() -> Self {
        Used {
            at: Instant::now(),
            wall: SystemTime::now(),
        }
    }

    /// How long nothing was used until `now`: the longer of the two clocks' answers.
    fn idle_until(&self, now: &Used) -> Duration {
        let steady = now.at.saturating_duration_since(self.at);
        let wall = now.wall.duration_since(self.wall).unwrap_or_default();
        steady.max(wall)
    }
}

/// How long a request may take: `most`, or less when `deadline` comes first. `Offline`
/// when the deadline has passed (or is too close for a request to finish).
pub(crate) fn within(deadline: Option<Instant>, most: Duration) -> Result<Duration> {
    let Some(deadline) = deadline else {
        return Ok(most);
    };
    let left = deadline.saturating_duration_since(Instant::now());
    if left < Duration::from_millis(250) {
        return Err(anyhow::Error::new(Offline).context("out of time"));
    }
    Ok(left.min(most))
}

#[cfg(not(test))]
fn builder() -> ureq::AgentBuilder {
    crate::tls::https_agent()
}

// Tests answer named hosts from local servers (`fetching::serve`): an https request to a
// routed host goes over plain TCP to 127.0.0.1, and every other host is unreachable, so no
// test touches the internet. Only in this crate's own test build: nothing can turn it on
// in a library build.
#[cfg(test)]
fn builder() -> ureq::AgentBuilder {
    #[derive(Debug)]
    struct Plain;
    impl ureq::TlsConnector for Plain {
        fn connect(
            &self,
            _: &str,
            io: Box<dyn ureq::ReadWrite>,
        ) -> std::result::Result<Box<dyn ureq::ReadWrite>, ureq::Error> {
            Ok(io)
        }
    }
    ureq::AgentBuilder::new()
        .tls_connector(std::sync::Arc::new(Plain))
        .max_idle_connections(0)
        .resolver(|netloc: &str| {
            let host = netloc.rsplit_once(':').map_or(netloc, |(host, _)| host);
            match crate::fetching::port_of(host) {
                Some(port) => Ok(vec![std::net::SocketAddr::from(([127, 0, 0, 1], port))]),
                None => Err(std::io::Error::new(
                    std::io::ErrorKind::NotConnected,
                    "no route in tests",
                )),
            }
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_deadline_shortens_a_request_and_a_passed_one_is_offline() {
        assert_eq!(
            within(None, Duration::from_secs(20)).unwrap(),
            Duration::from_secs(20)
        );
        let soon = Instant::now() + Duration::from_secs(5);
        assert!(within(Some(soon), Duration::from_secs(20)).unwrap() <= Duration::from_secs(5));
        let far = Instant::now() + Duration::from_secs(500);
        assert_eq!(
            within(Some(far), Duration::from_secs(20)).unwrap(),
            Duration::from_secs(20)
        );
        let gone = within(Some(Instant::now()), Duration::from_secs(20)).unwrap_err();
        assert!(gone.is::<Offline>());
    }

    #[test]
    fn idle_time_counts_the_sleep_the_steady_clock_misses() {
        let then = Used::now();
        let soon = Used {
            at: then.at + Duration::from_secs(5),
            wall: then.wall + Duration::from_secs(5),
        };
        assert_eq!(then.idle_until(&soon), Duration::from_secs(5));
        // Asleep for an hour: the steady clock saw a second, the wall clock the hour.
        let woke = Used {
            at: then.at + Duration::from_secs(1),
            wall: then.wall + Duration::from_secs(3600),
        };
        assert!(then.idle_until(&woke) > IDLE_LIMIT);
        // The wall clock set back: the steady clock still counts.
        let set_back = Used {
            at: then.at + Duration::from_secs(60),
            wall: then.wall - Duration::from_secs(600),
        };
        assert_eq!(then.idle_until(&set_back), Duration::from_secs(60));
    }

    #[test]
    fn a_pool_is_made_again_after_a_quiet_spell_and_kept_while_busy() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static MADE: AtomicUsize = AtomicUsize::new(0);
        fn make() -> ureq::Agent {
            MADE.fetch_add(1, Ordering::SeqCst);
            builder().build()
        }
        let pool = Pool::new(make);
        pool.get();
        pool.get();
        assert_eq!(MADE.load(Ordering::SeqCst), 1);
        pool.current.lock().unwrap().1.at -= IDLE_LIMIT + Duration::from_secs(1);
        pool.get();
        assert_eq!(MADE.load(Ordering::SeqCst), 2);
        pool.get();
        assert_eq!(MADE.load(Ordering::SeqCst), 2);
    }
}
