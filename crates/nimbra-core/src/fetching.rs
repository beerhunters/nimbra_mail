//! One hardened GET for what the engine downloads on its own (sender pictures, brand logos):
//! https on a public host name only, checked again at every redirect and connected to only
//! at addresses that are all public (`rich::public_addresses`), so mail cannot make the app
//! probe the local network. With a timeout, at most a few redirects and a cap on the bytes.
//!
//! What came of it is told apart so callers can cache it: `Fetched::Missing` is an answer
//! (not found, refused, too large) worth remembering for a while; an error is transient
//! (offline, a timeout, a server error or rate limit) and worth asking again soon.
//!
//! `get_signed_in` is the same GET with an OAuth access token (the account's own photo in
//! Microsoft Graph), sent to the origin asked only and never logged.

use std::io::Read as _;
use std::time::Duration;

use anyhow::{Result, anyhow};

const MAX_REDIRECTS: usize = 3;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const TIMEOUT: Duration = Duration::from_secs(10);

/// What a server answered.
#[derive(Debug)]
pub enum Fetched {
    Body {
        bytes: Vec<u8>,
        /// Where it came from in the end, after redirects (for resolving links in it).
        url: url::Url,
    },
    /// Not there, or not something to keep: a client error status, a target that is not a
    /// public https host, too many redirects, or more than the cap.
    Missing,
}

/// What to do with a body over the cap.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Oversize {
    /// It is `Missing`: a picture cut short is not a picture.
    Refuse,
    /// Keep its first bytes: enough of a web page to read its head.
    Truncate,
}

/// Downloads `url` (blocking: network), sending `accept` as the Accept header.
pub fn get(url: &str, accept: &str, max_bytes: usize, oversize: Oversize) -> Result<Fetched> {
    match fetch(url, accept, None, max_bytes, oversize)? {
        Answer::Body { bytes, url } => Ok(Fetched::Body { bytes, url }),
        Answer::Status(status) => answer_to(status),
        Answer::Missing => Ok(Fetched::Missing),
    }
}

/// What a server answered a request that signs in (`get_signed_in`).
#[derive(Debug, PartialEq, Eq)]
pub enum SignedIn {
    Body(Vec<u8>),
    /// The sign-in was refused (401 or 403): not allowed, or a token to renew.
    Refused,
    /// Not there, or not something to keep, as `Fetched::Missing`.
    Missing,
}

/// As `get` with an over-cap body refused, signing in with `bearer` (an OAuth access
/// token). The token is sent to the origin of `url` only: a redirect to another origin is
/// followed without it. Never logged. Blocking (network).
pub fn get_signed_in(url: &str, accept: &str, bearer: &str, max_bytes: usize) -> Result<SignedIn> {
    match fetch(url, accept, Some(bearer), max_bytes, Oversize::Refuse)? {
        Answer::Body { bytes, .. } => Ok(SignedIn::Body(bytes)),
        Answer::Status(401 | 403) => Ok(SignedIn::Refused),
        Answer::Status(status) => answer_to(status).map(|_| SignedIn::Missing),
        Answer::Missing => Ok(SignedIn::Missing),
    }
}

/// What one fetch came to, before it is told apart for the caller.
enum Answer {
    Body {
        bytes: Vec<u8>,
        url: url::Url,
    },
    /// A status that is neither a success nor a redirect.
    Status(u16),
    Missing,
}

fn fetch(
    url: &str,
    accept: &str,
    bearer: Option<&str>,
    max_bytes: usize,
    oversize: Oversize,
) -> Result<Answer> {
    let Some(mut url) = target(url) else {
        return Ok(Answer::Missing);
    };
    let origin = url.origin();
    let agent = agent()?;
    for _ in 0..=MAX_REDIRECTS {
        let mut request = agent.get(routed(&url).as_str()).set("Accept", accept);
        if let Some(token) = bearer.filter(|_| url.origin() == origin) {
            request = request.set("Authorization", &format!("Bearer {token}"));
        }
        let response = match request.call() {
            Ok(response) => response,
            Err(ureq::Error::Status(status, _)) => return Ok(Answer::Status(status)),
            Err(ureq::Error::Transport(transport)) if refused(&transport) => {
                return Ok(Answer::Missing);
            }
            Err(ureq::Error::Transport(_)) => return Err(anyhow!("could not be reached")),
        };
        let status = response.status();
        if (300..400).contains(&status) {
            let next = response
                .header("location")
                .and_then(|location| url.join(location).ok())
                .and_then(|next| target(next.as_str()));
            match next {
                Some(next) => {
                    url = next;
                    continue;
                }
                None => return Ok(Answer::Missing),
            }
        }
        if !(200..300).contains(&status) {
            return Ok(Answer::Missing);
        }
        let declared = response
            .header("content-length")
            .and_then(|length| length.trim().parse::<u64>().ok());
        if oversize == Oversize::Refuse && declared.is_some_and(|length| length > max_bytes as u64)
        {
            return Ok(Answer::Missing);
        }
        let mut bytes =
            Vec::with_capacity(declared.map_or(8192, |l| l.min(max_bytes as u64)) as usize);
        response
            .into_reader()
            .take(max_bytes as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| anyhow!("could not be read"))?;
        if bytes.len() > max_bytes {
            match oversize {
                Oversize::Refuse => return Ok(Answer::Missing),
                Oversize::Truncate => bytes.truncate(max_bytes),
            }
        }
        return Ok(Answer::Body { bytes, url });
    }
    Ok(Answer::Missing)
}

/// An https URL on a public host name (`rich::image_url`), on the https port: mail cannot
/// point the app at another service of a public host.
fn target(url: &str) -> Option<url::Url> {
    crate::rich::image_url(url)
        .ok()
        .filter(|url| url.port().is_none_or(|port| port == 443))
}

/// A status that is not a success, as cached: a timeout, rate limit or server error is
/// transient; any other client error is the answer.
fn answer_to(status: u16) -> Result<Fetched> {
    if matches!(status, 408 | 425 | 429) || status >= 500 {
        Err(anyhow!("the server could not answer now ({status})"))
    } else {
        Ok(Fetched::Missing)
    }
}

/// Whether the request was refused here, because the host's addresses are not public.
fn refused(transport: &ureq::Transport) -> bool {
    let mut source = std::error::Error::source(transport);
    while let Some(error) = source {
        if let Some(io) = error.downcast_ref::<std::io::Error>()
            && io.kind() == std::io::ErrorKind::PermissionDenied
        {
            return true;
        }
        source = error.source();
    }
    false
}

/// With names looked up at 1.1.1.1 or the system's resolver, as set (`private_net::Route`),
/// and only public addresses connected to.
#[cfg(not(test))]
fn agent() -> Result<ureq::Agent> {
    let route = crate::private_net::route();
    let builder = crate::tls::https_agent()
        .redirects(0)
        .https_only(true)
        .timeout_connect(CONNECT_TIMEOUT)
        .timeout(TIMEOUT)
        .user_agent("Nimbra");
    let builder = if route.secure_dns {
        builder.resolver(crate::private_net::doh_addresses)
    } else {
        builder.resolver(crate::rich::public_addresses)
    };
    Ok(builder.build())
}

#[cfg(not(test))]
fn routed(url: &url::Url) -> std::borrow::Cow<'_, url::Url> {
    std::borrow::Cow::Borrowed(url)
}

// Tests answer named hosts from local servers: an https URL on a routed host goes over plain
// http to 127.0.0.1, and every other host is unreachable, so no test touches the internet.
// Only in this crate's own test build: nothing can turn it on in a library build.
#[cfg(test)]
thread_local! {
    static ROUTES: std::cell::RefCell<std::collections::HashMap<String, u16>> =
        Default::default();
}

/// From now on, on this thread, `host` is answered by the local server at `port`.
#[cfg(test)]
pub(crate) fn route(host: &str, port: u16) {
    ROUTES.with(|routes| routes.borrow_mut().insert(host.to_string(), port));
}

/// Every route of this thread, to give a thread it starts the same (`set_routes`).
#[cfg(test)]
pub(crate) fn routes() -> std::collections::HashMap<String, u16> {
    ROUTES.with(|routes| routes.borrow().clone())
}

/// From now on, on this thread, the routes another thread had (`routes`).
#[cfg(test)]
pub(crate) fn set_routes(routes: std::collections::HashMap<String, u16>) {
    ROUTES.with(|kept| kept.borrow_mut().extend(routes));
}

#[cfg(test)]
pub(crate) fn port_of(host: &str) -> Option<u16> {
    ROUTES.with(|routes| routes.borrow().get(host).copied())
}

#[cfg(test)]
fn agent() -> Result<ureq::Agent> {
    Ok(ureq::AgentBuilder::new()
        .redirects(0)
        .resolver(|netloc: &str| {
            let host = netloc.rsplit_once(':').map_or(netloc, |(host, _)| host);
            match port_of(host) {
                Some(port) => Ok(vec![std::net::SocketAddr::from(([127, 0, 0, 1], port))]),
                None => Err(std::io::Error::new(
                    std::io::ErrorKind::NotConnected,
                    "no route in tests",
                )),
            }
        })
        .timeout_connect(CONNECT_TIMEOUT)
        .timeout(TIMEOUT)
        .build())
}

#[cfg(test)]
fn routed(url: &url::Url) -> std::borrow::Cow<'_, url::Url> {
    let Some(port) = url.host_str().and_then(port_of) else {
        return std::borrow::Cow::Borrowed(url);
    };
    let mut local = url.clone();
    let _ = local.set_scheme("http");
    let _ = local.set_port(Some(port));
    std::borrow::Cow::Owned(local)
}

/// A local HTTP server for tests: answers each path from a fixed table (or a handler) and
/// keeps what was asked.
#[cfg(test)]
pub(crate) mod serve {
    use std::collections::HashMap;
    use std::io::{BufRead as _, BufReader, Read as _, Write as _};
    use std::net::TcpListener;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    pub(crate) struct Reply {
        pub status: u16,
        pub headers: Vec<(String, String)>,
        pub body: Vec<u8>,
    }

    impl Reply {
        pub fn ok(body: impl Into<Vec<u8>>) -> Self {
            Reply {
                status: 200,
                headers: Vec::new(),
                body: body.into(),
            }
        }

        pub fn json(status: u16, body: &serde_json::Value) -> Self {
            Reply {
                status,
                headers: vec![("Content-Type".into(), "application/json".into())],
                body: body.to_string().into_bytes(),
            }
        }

        pub fn status(status: u16) -> Self {
            Reply {
                status,
                headers: Vec::new(),
                body: Vec::new(),
            }
        }

        pub fn redirect(to: &str) -> Self {
            Reply {
                status: 302,
                headers: vec![("Location".into(), to.into())],
                body: Vec::new(),
            }
        }
    }

    /// One request as the server read it.
    #[derive(Clone, Debug)]
    pub(crate) struct Asked {
        pub method: String,
        pub host: String,
        /// With its query.
        pub path: String,
        pub headers: Vec<(String, String)>,
        pub body: Vec<u8>,
    }

    impl Asked {
        pub fn header(&self, name: &str) -> Option<&str> {
            self.headers
                .iter()
                .find(|(n, _)| n.eq_ignore_ascii_case(name))
                .map(|(_, v)| v.as_str())
        }

        pub fn json(&self) -> serde_json::Value {
            serde_json::from_slice(&self.body).unwrap_or(serde_json::Value::Null)
        }

        pub fn form(&self, name: &str) -> Option<String> {
            url::form_urlencoded::parse(&self.body)
                .find(|(key, _)| key == name)
                .map(|(_, value)| value.into_owned())
        }
    }

    type Handler = Box<dyn Fn(&Asked) -> Option<Reply> + Send>;

    pub(crate) struct Server {
        replies: Arc<Mutex<HashMap<String, Reply>>>,
        handler: Arc<Mutex<Option<Handler>>>,
        log: Arc<Mutex<Vec<Asked>>>,
        count: Arc<AtomicUsize>,
    }

    impl Server {
        /// A server on a free port, routed from each of `hosts` on this thread.
        pub fn start(hosts: &[&str]) -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let port = listener.local_addr().unwrap().port();
            let replies: Arc<Mutex<HashMap<String, Reply>>> = Default::default();
            let handler: Arc<Mutex<Option<Handler>>> = Default::default();
            let log: Arc<Mutex<Vec<Asked>>> = Default::default();
            let count = Arc::new(AtomicUsize::new(0));
            let (r, h, l, c) = (replies.clone(), handler.clone(), log.clone(), count.clone());
            std::thread::spawn(move || {
                for stream in listener.incoming() {
                    let Ok(mut stream) = stream else { continue };
                    let mut reader = BufReader::new(stream.try_clone().unwrap());
                    let mut line = String::new();
                    if reader.read_line(&mut line).is_err() {
                        continue;
                    }
                    let mut headers = Vec::new();
                    loop {
                        let mut header = String::new();
                        if reader.read_line(&mut header).is_err() || header.trim().is_empty() {
                            break;
                        }
                        if let Some((name, value)) = header.split_once(':') {
                            headers.push((name.trim().to_string(), value.trim().to_string()));
                        }
                    }
                    let find = |name: &str| {
                        headers
                            .iter()
                            .find(|(n, _): &&(String, String)| n.eq_ignore_ascii_case(name))
                            .map(|(_, v)| v.clone())
                    };
                    let host = find("host")
                        .map(|h| h.split(':').next().unwrap_or("").to_string())
                        .unwrap_or_default();
                    let length = find("content-length")
                        .and_then(|l| l.parse::<usize>().ok())
                        .unwrap_or(0);
                    let mut body = vec![0u8; length];
                    if reader.read_exact(&mut body).is_err() {
                        continue;
                    }
                    let mut parts = line.split_whitespace();
                    let method = parts.next().unwrap_or("GET").to_string();
                    let path = parts.next().unwrap_or("/").to_string();
                    let asked = Asked {
                        method,
                        host: host.clone(),
                        path: path.clone(),
                        headers,
                        body,
                    };
                    c.fetch_add(1, Ordering::SeqCst);
                    l.lock().unwrap().push(asked.clone());
                    let handled = h.lock().unwrap().as_ref().and_then(|handle| handle(&asked));
                    let replies = r.lock().unwrap();
                    let fallback = Reply::status(404);
                    let key = format!("{host}{path}");
                    let reply = handled.as_ref().unwrap_or_else(|| {
                        replies
                            .get(&key)
                            .or_else(|| replies.get(&path))
                            .unwrap_or(&fallback)
                    });
                    let mut head = format!(
                        "HTTP/1.1 {} X\r\nContent-Length: {}\r\nConnection: close\r\n",
                        reply.status,
                        reply.body.len()
                    );
                    for (name, value) in &reply.headers {
                        head.push_str(&format!("{name}: {value}\r\n"));
                    }
                    head.push_str("\r\n");
                    let _ = stream.write_all(head.as_bytes());
                    let _ = stream.write_all(&reply.body);
                }
            });
            for host in hosts {
                super::route(host, port);
            }
            Server {
                replies,
                handler,
                log,
                count,
            }
        }

        /// Answers `path` (or `host/path`, for a server that stands for several hosts).
        pub fn reply(&self, path: &str, reply: Reply) {
            self.replies.lock().unwrap().insert(path.to_string(), reply);
        }

        /// Answers every request `handle` gives a reply for, before the table.
        pub fn handle(&self, handle: impl Fn(&Asked) -> Option<Reply> + Send + 'static) {
            *self.handler.lock().unwrap() = Some(Box::new(handle));
        }

        pub fn requests(&self) -> usize {
            self.count.load(Ordering::SeqCst)
        }

        /// What was asked for, as `host/path?query`, in order.
        pub fn asked(&self) -> Vec<String> {
            self.log
                .lock()
                .unwrap()
                .iter()
                .map(|a| format!("{}{}", a.host, a.path))
                .collect()
        }

        /// Every request, in order.
        pub fn log(&self) -> Vec<Asked> {
            self.log.lock().unwrap().clone()
        }

        /// The Authorization header of each request, in order (`None` when it had none).
        pub fn signed_in(&self) -> Vec<Option<String>> {
            self.log
                .lock()
                .unwrap()
                .iter()
                .map(|a| a.header("authorization").map(String::from))
                .collect()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::serve::{Reply, Server};
    use super::*;

    fn body(fetched: Fetched) -> Vec<u8> {
        match fetched {
            Fetched::Body { bytes, .. } => bytes,
            Fetched::Missing => panic!("expected a body"),
        }
    }

    #[test]
    fn a_signed_in_request_sends_its_token_to_the_origin_asked_only() {
        let server = Server::start(&["api.example.com", "cdn.example.com"]);
        server.reply("api.example.com/a", Reply::redirect("/b"));
        server.reply(
            "api.example.com/b",
            Reply::redirect("https://cdn.example.com/c"),
        );
        server.reply("cdn.example.com/c", Reply::ok("photo"));
        assert_eq!(
            get_signed_in("https://api.example.com/a", "image/*", "t0k", 100).unwrap(),
            SignedIn::Body(b"photo".to_vec())
        );
        assert_eq!(
            server.signed_in(),
            [Some("Bearer t0k".into()), Some("Bearer t0k".into()), None]
        );
    }

    #[test]
    fn a_signed_in_request_tells_a_refusal_from_a_miss_and_caps_the_body() {
        let server = Server::start(&["api.example.com"]);
        for (status, answer) in [(401, SignedIn::Refused), (403, SignedIn::Refused)] {
            server.reply("/x", Reply::status(status));
            assert_eq!(
                get_signed_in("https://api.example.com/x", "*/*", "t", 100).unwrap(),
                answer
            );
        }
        server.reply("/x", Reply::status(404));
        assert_eq!(
            get_signed_in("https://api.example.com/x", "*/*", "t", 100).unwrap(),
            SignedIn::Missing
        );
        server.reply("/x", Reply::status(503));
        assert!(get_signed_in("https://api.example.com/x", "*/*", "t", 100).is_err());
        server.reply("/x", Reply::ok(vec![0u8; 101]));
        assert_eq!(
            get_signed_in("https://api.example.com/x", "*/*", "t", 100).unwrap(),
            SignedIn::Missing
        );
        assert_eq!(
            get_signed_in("http://api.example.com/x", "*/*", "t", 100).unwrap(),
            SignedIn::Missing
        );
    }

    #[test]
    fn a_body_is_read_and_redirects_are_followed_to_their_end() {
        let server = Server::start(&["one.example.com", "two.example.com"]);
        server.reply(
            "one.example.com/a",
            Reply::redirect("https://two.example.com/b"),
        );
        server.reply("two.example.com/b", Reply::ok("hello"));
        let fetched = get("https://one.example.com/a", "*/*", 100, Oversize::Refuse).unwrap();
        let Fetched::Body { bytes, url } = fetched else {
            panic!("expected a body");
        };
        assert_eq!(bytes, b"hello");
        assert_eq!(url.as_str(), "https://two.example.com/b");
        assert_eq!(server.asked(), ["one.example.com/a", "two.example.com/b"]);
    }

    #[test]
    fn a_redirect_to_plain_http_or_a_local_name_is_missing() {
        let server = Server::start(&["one.example.com"]);
        for (path, to) in [
            ("/http", "http://one.example.com/x"),
            ("/local", "https://printer.local/x"),
            ("/ip", "https://127.0.0.1/x"),
            ("/none", ""),
        ] {
            server.reply(path, Reply::redirect(to));
            let url = format!("https://one.example.com{path}");
            assert!(
                matches!(
                    get(&url, "*/*", 100, Oversize::Refuse).unwrap(),
                    Fetched::Missing
                ),
                "{to}"
            );
        }
    }

    #[test]
    fn more_than_three_redirects_is_missing() {
        let server = Server::start(&["loop.example.com"]);
        server.reply("/", Reply::redirect("/"));
        assert!(matches!(
            get("https://loop.example.com/", "*/*", 100, Oversize::Refuse).unwrap(),
            Fetched::Missing
        ));
        assert_eq!(server.requests(), MAX_REDIRECTS + 1);
    }

    #[test]
    fn server_errors_timeouts_and_rate_limits_are_transient_and_other_errors_missing() {
        let server = Server::start(&["s.example.com"]);
        for status in [500, 503, 429, 408] {
            server.reply("/x", Reply::status(status));
            assert!(
                get("https://s.example.com/x", "*/*", 100, Oversize::Refuse).is_err(),
                "{status}"
            );
        }
        for status in [404, 410, 403, 400] {
            server.reply("/x", Reply::status(status));
            assert!(
                matches!(
                    get("https://s.example.com/x", "*/*", 100, Oversize::Refuse).unwrap(),
                    Fetched::Missing
                ),
                "{status}"
            );
        }
    }

    #[test]
    fn an_unreachable_host_is_transient() {
        assert!(
            get(
                "https://nowhere.example.com/x",
                "*/*",
                100,
                Oversize::Refuse
            )
            .is_err()
        );
    }

    #[test]
    fn non_https_and_local_targets_are_missing_without_a_request() {
        for url in [
            "http://example.com/a.png",
            "https://localhost/a.png",
            "https://10.0.0.1/a.png",
            "https://example.com:6379/a.png",
            "file:///etc/passwd",
            "not a url",
        ] {
            assert!(
                matches!(
                    get(url, "*/*", 100, Oversize::Refuse).unwrap(),
                    Fetched::Missing
                ),
                "{url}"
            );
        }
    }

    #[test]
    fn a_body_over_the_cap_is_refused_or_cut() {
        let server = Server::start(&["big.example.com"]);
        server.reply("/x", Reply::ok(vec![b'a'; 101]));
        assert!(matches!(
            get("https://big.example.com/x", "*/*", 100, Oversize::Refuse).unwrap(),
            Fetched::Missing
        ));
        let cut = body(get("https://big.example.com/x", "*/*", 100, Oversize::Truncate).unwrap());
        assert_eq!(cut.len(), 100);
        server.reply("/y", Reply::ok(vec![b'a'; 100]));
        assert_eq!(
            body(get("https://big.example.com/y", "*/*", 100, Oversize::Refuse).unwrap()).len(),
            100
        );
    }
}
