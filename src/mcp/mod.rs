//! Nimbra's MCP server: how assistants (Claude, Cursor, VS Code…) read the user's mail and,
//! where the user allows it, write drafts and send them.
//!
//! The app is the server, so the engine keeps one owner: its sign-ins, stores and
//! connections are the app's, never a second process's. An assistant starts the
//! `nimbra-mcp` helper (`src/bin`), which passes MCP's bytes to this app over a socket
//! only the user can open (a named pipe on Windows). Here a tokio runtime on its own thread
//! accepts each connection, checks who is on the other end, asks the user the first time an
//! assistant connects, and serves the tools (`tools`) with the official SDK (`rmcp`).
//!
//! Off unless the user turns it on, and then each account allows nothing until the user
//! gives it a level (`access`). Anything that needs the user goes to the main thread as an
//! `integration::Event`, and the server waits for the answer; the main thread never waits
//! for the server.

pub mod access;
pub mod connect;
mod drafts;
mod peer;
pub mod place;
pub mod relay;
#[cfg(test)]
mod tests;
mod text;
mod tools;
mod write;

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use futures::channel::oneshot;
use nimbra_core::mail;
use nimbra_core::settings::{AccountRef, Settings};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::integration::{self, Event};

/// A signed-in account, as the tools need it.
pub struct Linked {
    pub id: String,
    pub email: String,
    /// gmail, microsoft, imap or jmap.
    pub kind: &'static str,
    pub client: Arc<mail::Client>,
    /// The account as Settings has it (its aliases, names), and Settings (signatures,
    /// whether replies quote), for writing drafts as the composer would.
    pub account: AccountRef,
    pub settings: Arc<Settings>,
}

/// An assistant's draft it wants sent, for the user to look at in Nimbra. The answer is
/// what the assistant is told: queued (with how long it can still be undone), or why not.
/// Dropped unanswered: the user said no.
pub struct SendAsked {
    pub client: String,
    pub account: String,
    pub email: String,
    pub draft: mail::Draft,
    pub answer: oneshot::Sender<Result<String, String>>,
}

/// How long to wait for the main thread to name the accounts.
#[cfg(not(test))]
const ACCOUNTS_WAIT: Duration = Duration::from_secs(10);
/// How long the user has to look at a message an assistant wants to send.
pub const SEND_WAIT: Duration = Duration::from_secs(300);
/// How long the user has to answer whether an assistant may connect.
const PAIRING_WAIT: Duration = Duration::from_secs(120);
/// How long a new connection has to say hello.
const GREETING_WAIT: Duration = Duration::from_secs(5);

/// The signed-in accounts, from the app (which holds their connections).
#[cfg(not(test))]
pub async fn accounts() -> Result<Vec<Linked>, String> {
    let (answer, answered) = oneshot::channel();
    integration::post(Event::McpAccounts(answer));
    match tokio::time::timeout(ACCOUNTS_WAIT, answered).await {
        Ok(Ok(accounts)) => Ok(accounts),
        _ => Err("Nimbra is busy: try again in a moment".into()),
    }
}

/// Tests' accounts: (id, email, connection).
#[cfg(test)]
pub static TEST_ACCOUNTS: Mutex<Vec<(String, String, Arc<mail::Client>)>> = Mutex::new(Vec::new());

/// The end-to-end tests share the accounts and levels: one at a time.
#[cfg(test)]
pub async fn tests_serial() -> tokio::sync::MutexGuard<'static, ()> {
    static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    SERIAL.lock().await
}

#[cfg(test)]
pub async fn accounts() -> Result<Vec<Linked>, String> {
    Ok(TEST_ACCOUNTS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
        .map(|(id, email, client)| Linked {
            id: id.clone(),
            email: email.clone(),
            kind: "imap",
            client: client.clone(),
            account: serde_json::from_value(serde_json::json!({"id": id, "email": email}))
                .expect("an account"),
            settings: Arc::new(Settings::default()),
        })
        .collect())
}

/// The running server, to stop it.
struct Running {
    stop: tokio::sync::watch::Sender<bool>,
}

fn running() -> &'static Mutex<Option<Running>> {
    static RUNNING: Mutex<Option<Running>> = Mutex::new(None);
    &RUNNING
}

/// Starts the server if assistants are turned on and it isn't running. From any thread;
/// returns at once.
pub fn start_if_on() {
    if access::turned_on() {
        start();
    }
}

/// Whether this Nimbra shows sample mail (`NIMBRA_DEMO`, `NIMBRA_SCREEN`): it has no
/// accounts to offer and must not take the socket from the Nimbra the user runs.
fn sample_mail() -> bool {
    std::env::var_os("NIMBRA_DEMO").is_some()
        || std::env::var_os("NIMBRA_SCREEN").is_some_and(|screen| !screen.is_empty())
}

/// Starts the server if it isn't running. Never with sample mail (`sample_mail`).
pub fn start() {
    if sample_mail() {
        return;
    }
    let mut running = running().lock().unwrap_or_else(PoisonError::into_inner);
    if running.is_some() {
        return;
    }
    let (stop, stopped) = tokio::sync::watch::channel(false);
    let spawned = std::thread::Builder::new()
        .name("nimbra-mcp".into())
        .spawn(move || {
            let runtime = match tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .max_blocking_threads(8)
                .thread_name("nimbra-mcp-worker")
                .enable_all()
                .build()
            {
                Ok(runtime) => runtime,
                Err(error) => return eprintln!("nimbra: assistants: {error}"),
            };
            runtime.block_on(serve(stopped));
            // Calls still running end with the runtime.
            runtime.shutdown_timeout(Duration::from_secs(2));
        });
    if spawned.is_ok() {
        *running = Some(Running { stop });
    }
}

/// Stops the server and ends every assistant's connection.
pub fn stop() {
    if let Some(running) = running()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take()
    {
        running.stop.send_replace(true);
    }
}

async fn serve(mut stopped: tokio::sync::watch::Receiver<bool>) {
    // The levels, before any connection needs them (opens the store: may block).
    match tokio::task::spawn_blocking(access::load).await {
        Ok(Ok(_)) => {}
        Ok(Err(error)) => return eprintln!("nimbra: assistants: {error:#}"),
        Err(_) => return,
    }
    let listener = match peer::Listener::bind() {
        Ok(listener) => listener,
        Err(error) => return eprintln!("nimbra: assistants: {error:#}"),
    };
    loop {
        tokio::select! {
            accepted = listener.accept() => match accepted {
                Ok(connection) => {
                    let stopped = stopped.clone();
                    tokio::spawn(connected(connection, stopped));
                }
                Err(error) => {
                    eprintln!("nimbra: assistants: {error}");
                    tokio::time::sleep(Duration::from_millis(200)).await;
                }
            },
            _ = stopped.changed() => break,
        }
    }
    listener.close();
}

/// One assistant's connection, from hello to hang-up.
async fn connected(
    mut connection: peer::Connection,
    mut stopped: tokio::sync::watch::Receiver<bool>,
) {
    let mut hello = [0u8; 5];
    let said = tokio::time::timeout(GREETING_WAIT, connection.stream.read_exact(&mut hello)).await;
    if !matches!(said, Ok(Ok(_))) || &hello[..4] != place::GREETING {
        return;
    }
    let refusal = if hello[4] != place::VERSION {
        Some(place::UNKNOWN_VERSION)
    } else if !connection.trusted {
        Some(place::NOT_TRUSTED)
    } else if !access::turned_on() {
        Some(place::TURNED_OFF)
    } else if !allowed(&connection.client).await {
        Some(place::NOT_ALLOWED)
    } else {
        None
    };
    let client = connection.client.clone();
    let answer = refusal.unwrap_or(place::ACCEPTED);
    if connection.stream.write_all(&[answer]).await.is_err() || refusal.is_some() {
        let _ = connection.stream.shutdown().await;
        return;
    }
    let seen = client.clone();
    tokio::task::spawn_blocking(move || {
        let now = access::now_ms();
        let _ = access::change(|access| {
            if let Some(c) = access.clients.iter_mut().find(|c| c.name == seen) {
                c.seen_ms = now;
            }
        });
    });
    integration::post(Event::McpConnected {
        client: client.clone(),
        on: true,
    });
    use rmcp::ServiceExt;
    match tools::Tools::new(&client).serve(connection.stream).await {
        Ok(service) => {
            tokio::select! {
                _ = service.waiting() => {}
                _ = stopped.changed() => {}
            }
        }
        Err(error) => eprintln!("nimbra: assistants: {client}: {error}"),
    }
    integration::post(Event::McpConnected { client, on: false });
}

/// Whether the user allows this assistant, asking them the first time it connects. One
/// question per assistant: its other connections meanwhile (an assistant may connect more
/// than once as it starts) wait for the same answer.
async fn allowed(client: &str) -> bool {
    if let Some(answer) = access::loaded().and_then(|a| a.allowed(client)) {
        return answer;
    }
    type Asking = HashMap<String, tokio::sync::watch::Receiver<Option<bool>>>;
    static ASKING: Mutex<Option<Asking>> = Mutex::new(None);
    let mut waiting = {
        let mut asking = ASKING.lock().unwrap_or_else(PoisonError::into_inner);
        let asking = asking.get_or_insert_with(HashMap::new);
        match asking.get(client) {
            Some(waiting) => waiting.clone(),
            None => {
                let (tell, waiting) = tokio::sync::watch::channel(None);
                asking.insert(client.to_string(), waiting.clone());
                tokio::spawn(ask(client.to_string(), tell));
                waiting
            }
        }
    };
    return match tokio::time::timeout(PAIRING_WAIT, waiting.wait_for(Option::is_some)).await {
        Ok(Ok(answer)) => (*answer).unwrap_or(false),
        // Nobody answered: no, and asked again next time.
        _ => false,
    };

    /// Asks the user, records the answer, and tells everyone waiting for it.
    async fn ask(client: String, tell: tokio::sync::watch::Sender<Option<bool>>) {
        let (answer, answered) = oneshot::channel();
        integration::post(Event::McpPair {
            client: client.clone(),
            answer,
        });
        let allowed = match tokio::time::timeout(PAIRING_WAIT, answered).await {
            Ok(Ok(allowed)) => Some(allowed),
            _ => None,
        };
        if let Some(allowed) = allowed {
            let name = client.clone();
            let _ = tokio::task::spawn_blocking(move || {
                let now = access::now_ms();
                access::change(|access| {
                    access.clients.retain(|c| c.name != name);
                    access.clients.push(access::Client {
                        name,
                        allowed,
                        answered_ms: now,
                        seen_ms: 0,
                    });
                })
            })
            .await;
        }
        ASKING
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get_or_insert_with(HashMap::new)
            .remove(&client);
        // No answer (the sheet was closed): a no for now.
        tell.send_replace(Some(allowed.unwrap_or(false)));
    }
}

/// The signed-in accounts as the tools need them: answered on the main thread, which holds
/// the connections.
pub fn linked(
    settings: &Settings,
    client_for: impl Fn(&str) -> Option<Arc<mail::Client>>,
) -> Vec<Linked> {
    use nimbra_core::accounts::Kind;
    let shared = Arc::new(settings.clone());
    settings
        .accounts
        .iter()
        .filter_map(|account| {
            let kind = match account.kind() {
                Kind::Gmail => "gmail",
                Kind::Microsoft => "microsoft",
                Kind::Imap => "imap",
                Kind::Jmap => "jmap",
                Kind::Ews => "ews",
            };
            Some(Linked {
                id: account.id.clone(),
                email: account.email.clone(),
                kind,
                client: client_for(&account.id)?,
                account: account.clone(),
                settings: shared.clone(),
            })
        })
        .collect()
}
