//! A check against a real JMAP account, run by hand (`--ignored`; an integration test, as
//! the crate's own test build reaches no network), with its API token in
//! `NIMBRA_JMAP_TOKEN`, or its password in `NIMBRA_JMAP_PASSWORD` (never in a file), and its
//! address in `NIMBRA_JMAP_EMAIL`. It sends one
//! message, to the account itself, with a subject of its own, and changes only that
//! message and a label it makes for it, then deletes both.

use std::time::{Duration, Instant};

use nimbra_core::jmap::{Client, Server, check_login, check_password_or_token, discover};
use nimbra_core::mail::{Change, Outgoing, Provider, View};

const FASTMAIL_SESSION: &str = "https://api.fastmail.com/jmap/session";

const DEFAULT_EMAIL: &str = "team@doccupine.com";

fn step(what: &str) {
    eprintln!("live: {what}");
}

/// The account's secret from the environment: its password (`NIMBRA_JMAP_PASSWORD`, signed
/// in with the address, or an API key the server takes in its place) or its API token. `None` when neither is set.
fn secret() -> Option<(String, bool)> {
    if let Ok(password) = std::env::var("NIMBRA_JMAP_PASSWORD") {
        return Some((password, true));
    }
    std::env::var("NIMBRA_JMAP_TOKEN")
        .ok()
        .map(|token| (token, false))
}

/// Signs in at `session_url` with the secret.
fn sign_in(email: &str, session_url: &str, secret: &str, password: bool) -> Server {
    if password {
        check_password_or_token(email, session_url, secret).unwrap()
    } else {
        check_login(email, session_url, secret).unwrap()
    }
}

#[test]
#[ignore = "needs a real account: NIMBRA_JMAP_TOKEN or NIMBRA_JMAP_PASSWORD"]
fn a_real_account_reads_sends_and_changes_its_own_message() {
    let Some((token, password)) = secret() else {
        eprintln!("live: NIMBRA_JMAP_TOKEN or NIMBRA_JMAP_PASSWORD is not set; skipped");
        return;
    };
    let email = std::env::var("NIMBRA_JMAP_EMAIL").unwrap_or_else(|_| DEFAULT_EMAIL.into());

    let found = discover(&email).unwrap().expect("a session");
    step(&format!(
        "discovered {} (fastmail: {})",
        found.session_url, found.fastmail
    ));
    if found.fastmail {
        assert_eq!(found.session_url, FASTMAIL_SESSION);
    }
    let server: Server = sign_in(&email, &found.session_url, &token, password);
    step(&format!("login checked (password: {password})"));

    let client = Client::new("live".into(), email.clone(), server, token);
    let (address, point) = client.profile().unwrap();
    assert!(address.eq_ignore_ascii_case(&email));
    step(&format!("session read, state {point}"));

    let (done, _) = client.threads_page(View::Done, None, 10, None).unwrap();
    step(&format!("listed Archive (Done): {} threads", done.len()));
    let (inbox, _) = client.threads_page(View::Inbox, None, 10, None).unwrap();
    step(&format!("listed Inbox: {} threads", inbox.len()));
    if let Some(row) = done.first().or(inbox.first()) {
        let messages = client.thread(&row.id).unwrap();
        assert!(!messages.is_empty());
        step(&format!("read a thread of {} messages", messages.len()));
    }
    let labels = client.labels().unwrap();
    step(&format!("{} labels", labels.len()));
    let aliases = client.send_as().unwrap();
    step(&format!("{} other identities", aliases.len()));

    // The stream, started before the message goes (and anything it says meanwhile let by).
    client.wait_for_change(Duration::from_millis(1500));

    let stamp = chrono::Utc::now().format("%Y%m%d%H%M%S%3f");
    let subject = format!("Nimbra JMAP live check {stamp}");
    client
        .send_message(&Outgoing {
            to: email.clone(),
            subject: subject.clone(),
            body: "A check of Nimbra's JMAP support. It deletes itself.".into(),
            ..Outgoing::default()
        })
        .unwrap();
    step(&format!("sent “{subject}”"));

    let woke = client.wait_for_change(Duration::from_secs(60));
    step(&format!("event stream woke: {woke}"));

    // Arrived: the change feed names it as new unread mail in the inbox.
    let started = Instant::now();
    let mut thread = None;
    let mut from = point.clone();
    while thread.is_none() && started.elapsed() < Duration::from_secs(120) {
        let changes = client.history(&from).unwrap();
        from = changes.latest.clone();
        for id in &changes.new_unread_inbox {
            if client
                .summary(id, false)
                .is_ok_and(|row| row.subject == subject)
            {
                thread = Some(id.clone());
            }
        }
        if thread.is_none() {
            std::thread::sleep(Duration::from_secs(3));
        }
    }
    let thread = thread.expect("the message arrived in the inbox");
    step(&format!(
        "arrived as new unread inbox mail, thread {thread}"
    ));
    let row = client.summary(&thread, false).unwrap();
    assert!(row.unread && row.labels.contains(&"INBOX".to_string()));
    // Sent to itself: its copies in Sent and the Inbox are one message.
    assert!(row.labels.contains(&"SENT".to_string()), "{:?}", row.labels);
    assert_eq!(row.message_count, 1);
    let messages = client.thread(&thread).unwrap();
    assert_eq!(messages.len(), 1);
    assert!(!messages[0].blocks.is_empty() && messages[0].own_copy);
    step("read as one message, with the labels of both copies");

    client.change(&thread, Change::Star).unwrap();
    assert!(client.summary(&thread, false).unwrap().starred);
    step("starred");

    let label = client
        .create_label(&format!("Nimbra live check {stamp}"))
        .unwrap();
    client.add_label(&thread, &label.id).unwrap();
    assert!(
        client
            .summary(&thread, false)
            .unwrap()
            .labels
            .contains(&label.id)
    );
    client.remove_label(&thread, &label.id).unwrap();
    client.delete_label(&label.id).unwrap();
    assert!(!client.labels().unwrap().iter().any(|l| l.id == label.id));
    step("labelled (a label made, added, removed and deleted)");

    client.change(&thread, Change::Archive).unwrap();
    let row = client.summary(&thread, false).unwrap();
    assert!(!row.labels.contains(&"INBOX".to_string()));
    step(&format!("archived: {:?}", row.labels));

    client.change(&thread, Change::Trash).unwrap();
    let row = client.summary(&thread, false).unwrap();
    assert!(row.labels.contains(&"TRASH".to_string()));
    step("trashed");

    client.delete_thread(&thread).unwrap();
    assert!(client.summary(&thread, false).is_err());
    step("deleted for good");
}

/// What the app does with a message it writes to itself, through its store: a draft saved,
/// saved over, then sent. No row of either draft stays, and the message, in Sent and in the
/// Inbox, is one row and one message with its body. Needs `--features test-support` (a
/// store in a temporary folder). It deletes the message at the end.
#[cfg(feature = "test-support")]
#[test]
#[ignore = "needs a real account: NIMBRA_JMAP_TOKEN or NIMBRA_JMAP_PASSWORD"]
fn a_draft_sent_to_itself_leaves_no_row_and_reads_as_one_message() {
    use nimbra_core::mailstore::{self, MailStore};

    let Some((token, password)) = secret() else {
        eprintln!("live: NIMBRA_JMAP_TOKEN or NIMBRA_JMAP_PASSWORD is not set; skipped");
        return;
    };
    let email = std::env::var("NIMBRA_JMAP_EMAIL").unwrap_or_else(|_| DEFAULT_EMAIL.into());
    let found = discover(&email).unwrap().expect("a session");
    let server: Server = sign_in(&email, &found.session_url, &token, password);
    let client = Client::new("live".into(), email.clone(), server, token);
    client.profile().unwrap();
    let db = MailStore::temp();
    let stamp = chrono::Utc::now().format("%Y%m%d%H%M%S%3f");
    let subject = format!("Nimbra JMAP draft check {stamp}");
    let ours = |db: &MailStore| -> Vec<(String, Vec<String>)> {
        mailstore::page(&client, db, View::AllMail, None, None, 50)
            .unwrap()
            .rows
            .into_iter()
            .filter(|row| row.subject == subject)
            .map(|row| (row.id.unwrap_or_default(), row.labels))
            .collect()
    };
    assert!(ours(&db).is_empty());
    let message = Outgoing {
        to: email.clone(),
        subject: subject.clone(),
        body: "A check of Nimbra's JMAP drafts. It deletes itself.".into(),
        ..Outgoing::default()
    };
    let first = client.save_draft(None, &message).unwrap();
    mailstore::sync(&client, &db, &[]).unwrap();
    step(&format!("draft saved: {:?}", ours(&db)));
    let second = client.save_draft(Some(&first.id), &message).unwrap();
    step(&format!(
        "saved over: thread {} then {}",
        first.thread_id, second.thread_id
    ));
    mailstore::sync(&client, &db, &[]).unwrap();
    let rows = ours(&db);
    step(&format!("after the second save: {rows:?}"));
    assert_eq!(rows.len(), 1, "one draft row: {rows:?}");
    client.send_draft(&second.id, &message).unwrap();
    step("sent");
    // Until it is back in the Inbox.
    let started = Instant::now();
    let mut rows = Vec::new();
    while started.elapsed() < Duration::from_secs(120) {
        mailstore::sync(&client, &db, &[]).unwrap();
        rows = ours(&db);
        if rows
            .iter()
            .any(|(_, labels)| labels.iter().any(|l| l == "INBOX"))
        {
            break;
        }
        std::thread::sleep(Duration::from_secs(3));
    }
    step(&format!("after sending: {rows:?}"));
    assert_eq!(rows.len(), 1, "no draft row left: {rows:?}");
    let (thread, labels) = rows.remove(0);
    for label in ["INBOX", "SENT"] {
        assert!(labels.iter().any(|l| l == label), "{labels:?}");
    }
    assert!(!labels.iter().any(|l| l == "DRAFT"), "{labels:?}");
    let messages = client.thread(&thread).unwrap();
    assert_eq!(messages.len(), 1);
    assert!(!messages[0].blocks.is_empty());
    step("one row, one message with its body");
    client.delete_thread(&thread).unwrap();
    mailstore::sync(&client, &db, &[]).unwrap();
    assert!(ours(&db).is_empty());
    step("deleted for good");
    db.close();
    if let Some(dir) = db.path().parent() {
        let _ = std::fs::remove_dir_all(dir);
    }
}
