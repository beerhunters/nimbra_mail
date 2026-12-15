//! Settings › Diagnostics: a report of how Nimbra is doing, for someone helping with a
//! problem (syncing an account just added, most often). It is made on this computer and
//! goes nowhere by itself: the user sees all of it, then copies it or sends it to support
//! from their own account, as an attachment of a message they can still change.
//!
//! What it holds: the versions, each account by kind (never its address), how far each
//! account's mail has come down, and the last lines of the debug log (`logging`). Before
//! it is shown, anything in it that looks like an address, a token or a password is hidden
//! (`redact`), and the home folder is written `~`.

use super::*;
use nimbra_core::accounts::Kind;

/// Where a report is sent.
pub(super) const SUPPORT: &str = "info@nimbra.me";
/// The report's file name, attached to the message.
const FILE_NAME: &str = "nimbra-diagnostics.txt";
/// How many of the log's last lines go in.
const LOG_LINES: usize = 400;

impl Nimbra {
    /// The report's first part: what the app knows now. The log is read apart
    /// (`log_tail`), off the main thread.
    pub(super) fn diagnostics_summary(&self) -> String {
        let mut out = format!(
            "Nimbra {} · {} {}\n",
            env!("CARGO_PKG_VERSION"),
            crate::usage::system_name(),
            crate::usage::system_version()
        );
        let shown = match &self.status {
            Status::Demo => "sample mail".to_string(),
            Status::SignedOut => "signed out".into(),
            Status::SigningIn => "signing in".into(),
            Status::Loading => "loading".into(),
            Status::Ready => "loaded".into(),
            Status::Failed(why) => format!("failed ({why})"),
        };
        // Which mailbox, never a label's name (only its place in the list).
        let whose = if self.mailbox.is_every() {
            ", every account's"
        } else {
            ""
        };
        out.push_str(&format!(
            "Made at {} (the log's times are this computer's too)\n",
            chrono::Local::now().format("%H:%M:%S")
        ));
        out.push_str(&format!(
            "Mailbox shown: {:?}{whose}, {shown}",
            self.mailbox.base()
        ));
        if let Some((since, last)) = self.busy_since {
            out.push_str(&format!(
                "; waited on the server {} times, first {} s ago, last {} s ago",
                self.busy_tries,
                since.elapsed().as_secs(),
                last.elapsed().as_secs()
            ));
        }
        out.push_str("\n\nAccounts\n");
        if self.settings.accounts.is_empty() {
            out.push_str("  none\n");
        }
        for (i, account) in self.settings.accounts.iter().enumerate() {
            let shown = if account.id == self.settings.active {
                ", shown"
            } else {
                ""
            };
            out.push_str(&format!("  {}. {}{shown}\n", i + 1, kind_of(account)));
            let fill = match self.fills.get(&account.id).map(|fill| fill.progress()) {
                None => "not started yet".to_string(),
                Some(p) => {
                    let state = if p.done {
                        "all kept"
                    } else if p.paused {
                        "paused"
                    } else if p.running {
                        "downloading"
                    } else {
                        "stopped"
                    };
                    let back = p
                        .oldest_ms
                        .and_then(chrono::DateTime::from_timestamp_millis)
                        .map(|oldest| format!(", back to {}", oldest.format("%Y-%m")))
                        .unwrap_or_default();
                    let error = p
                        .error
                        .map(|error| format!(", last error: {error}"))
                        .unwrap_or_default();
                    format!("{state}, {} threads{back}{error}", p.threads)
                }
            };
            out.push_str(&format!("     Mail on this computer: {fill}\n"));
            out.push_str(&self.waiting_line(&account.id));
        }
        out
    }

    /// What waits to go out for an account and why it has not, when anything does: a
    /// stuck catch-up shows "offline" while the server answers.
    fn waiting_line(&self, account: &str) -> String {
        let mut parts = Vec::new();
        if account == self.account_id {
            let changes = self.outbox.changes.len();
            let messages = self.waiting_mail().count();
            if changes > 0 || messages > 0 {
                parts.push(format!("{changes} changes and {messages} messages"));
            }
            if self.offline {
                parts.push("shown as offline".into());
            }
        } else if self.away_waiting.contains(account) {
            parts.push("changes".into());
        }
        if let Some(stuck) = self.stuck.get(account).filter(|stuck| stuck.tries() > 0) {
            parts.push(format!("stopped {} times in a row", stuck.tries()));
        }
        if let Some(said) = self.catch_up_said.get(account) {
            parts.push(format!("last try: {said}"));
        }
        if parts.is_empty() {
            return String::new();
        }
        format!("     Waiting to go out: {}\n", parts.join("; "))
    }

    /// Settings › Diagnostics › Email to support: a new message to `SUPPORT` with `report`
    /// attached, in the main window, for the user to add to and send. Never sent by itself.
    /// The reason when it cannot be written now. The caller brings the main window forward
    /// after (`show_main`): its window cannot be reached while this updates the app.
    pub(super) fn email_diagnostics(
        &mut self,
        report: String,
        cx: &mut Context<Self>,
    ) -> Result<(), SharedString> {
        if self.settings.accounts.is_empty() {
            return Err(t!("app-diagnostics-no-account"));
        }
        if self.compose.is_some() {
            return Err(t!("app-diagnostics-composing"));
        }
        // The subject stays in English, for support to find the messages by.
        let link = format!(
            "mailto:{SUPPORT}?subject={}&body={}",
            percent("Nimbra diagnostics"),
            percent(&t!("app-diagnostics-body"))
        );
        self.open_mailto(&link, None, None, cx);
        let Some(composer) = &mut self.compose else {
            return Err(t!("app-diagnostics-not-opened"));
        };
        composer.files.push(mail::OutgoingFile {
            name: FILE_NAME.into(),
            mime: "text/plain".into(),
            bytes: report.into_bytes(),
        });
        cx.notify();
        Ok(())
    }
}

/// Brings the main window forward, the composer in it. Not while the app is updating.
pub(super) fn show_main(cx: &mut App) {
    crate::show_main_window(cx);
    if let Some(main) = crate::main_window(cx) {
        main.update(cx, |_, window, _| window.activate_window())
            .ok();
    }
}

/// An account as the report names it: its kind, never its address.
pub(super) fn kind_of(account: &nimbra_core::settings::AccountRef) -> &'static str {
    match account.kind() {
        Kind::Gmail => "Gmail",
        Kind::Microsoft => "Microsoft",
        Kind::Jmap => "JMAP",
        Kind::Ews => "Exchange (EWS)",
        Kind::Imap if account.servers.as_ref().is_some_and(|s| s.is_gmail()) => {
            "Gmail over IMAP (app password)"
        }
        Kind::Imap => "IMAP",
    }
}

/// The whole report: `summary`, then the log's last lines, all of it `redact`ed. Blocking
/// (reads the log): off the main thread.
pub(super) fn report(summary: &str) -> String {
    let log = log_tail();
    let home = std::env::var("HOME")
        .or_else(|_| std::env::var("USERPROFILE"))
        .unwrap_or_default();
    redact(&format!("{summary}\nLog\n{log}"), &home)
}

/// The debug log's last `LOG_LINES` lines, with the file before it when the current one is
/// short; or why there is none.
fn log_tail() -> String {
    let Some(path) = crate::logging::file() else {
        return "  no log on this system\n".into();
    };
    let read = |path: &std::path::Path| std::fs::read_to_string(path).unwrap_or_default();
    let mut text = read(&path);
    if text.lines().count() < LOG_LINES {
        text = read(&path.with_extension("old.log")) + &text;
    }
    if text.trim().is_empty() {
        return "  empty\n".into();
    }
    let lines: Vec<&str> = text.lines().collect();
    let mut out = String::new();
    for line in &lines[lines.len().saturating_sub(LOG_LINES)..] {
        out.push_str("  ");
        out.push_str(line);
        out.push('\n');
    }
    out
}

/// `text` with what must not leave the computer hidden: addresses (`[address]`), what
/// follows a word such as password or token (`[hidden]`), long runs of letters and digits
/// such as a token (`[hidden]`), and the home folder (`~`).
pub(super) fn redact(text: &str, home: &str) -> String {
    let text = if home.len() > 1 {
        text.replace(home, "~")
    } else {
        text.to_string()
    };
    let mut out = String::with_capacity(text.len());
    let mut hide_next = false;
    for piece in text.split_inclusive(|c: char| c.is_whitespace()) {
        let word = piece.trim_end();
        let space = &piece[word.len()..];
        if hide_next && !word.is_empty() {
            // "Authorization: Bearer abc" hides both.
            hide_next = hide_after_secret_word(word).1;
            out.push_str("[hidden]");
            out.push_str(space);
            continue;
        }
        let (named, said) = hide_after_secret_word(word);
        if said {
            out.push_str(&named);
            // "token: abc" hides "abc"; "token=abc" was hidden in place.
            hide_next = named.ends_with(':') || named.ends_with('=') || !named.contains(['=', ':']);
            out.push_str(space);
            continue;
        }
        out.push_str(&hide_in_word(word));
        out.push_str(space);
    }
    out
}

/// Words whose next value is a secret.
const SECRET_WORDS: [&str; 7] = [
    "password",
    "passwd",
    "token",
    "secret",
    "bearer",
    "authorization",
    "apikey",
];

/// `word` is a secret's name (`token`, `password=…`, `Bearer`): with what follows `=` or
/// `:` in it hidden, and true. Otherwise the word as it is, and false.
fn hide_after_secret_word(word: &str) -> (String, bool) {
    let lower = word.to_ascii_lowercase();
    let name_end = lower.find(['=', ':']).unwrap_or(lower.len());
    // Only the word itself, perhaps quoted: "password)," in a sentence is no secret's name.
    let name = lower[..name_end].trim_matches(['"', '\'']);
    if name_end == lower.len() && word.ends_with(|c: char| !c.is_ascii_alphanumeric()) {
        return (word.to_string(), false);
    }
    let name = name.rsplit(['_', '-', '.']).next().unwrap_or(name);
    if !SECRET_WORDS.contains(&name) && name != "access_token" {
        return (word.to_string(), false);
    }
    match word[name_end..].char_indices().nth(1) {
        Some((at, _)) => (format!("{}[hidden]", &word[..name_end + at]), true),
        None => (word.to_string(), true),
    }
}

/// One word with an address or a long token in it hidden.
fn hide_in_word(word: &str) -> String {
    // An address: something@something.something, with whatever wraps it kept.
    if let Some(at) = word.find('@') {
        let local = |c: char| c.is_ascii_alphanumeric() || "._%+-'".contains(c);
        let domain = |c: char| c.is_ascii_alphanumeric() || ".-".contains(c);
        let start = word[..at]
            .char_indices()
            .rev()
            .take_while(|(_, c)| local(*c))
            .last()
            .map(|(i, _)| i);
        let end = word[at + 1..]
            .char_indices()
            .take_while(|(_, c)| domain(*c))
            .last()
            .map(|(i, c)| at + 1 + i + c.len_utf8());
        if let (Some(start), Some(end)) = (start, end)
            && word[at + 1..end].trim_end_matches('.').contains('.')
        {
            let end = at + 1 + word[at + 1..end].trim_end_matches('.').len();
            return format!("{}[address]{}", &word[..start], hide_in_word(&word[end..]));
        }
    }
    // A token: 32 or more letters, digits and `-_+=/` in a row, with letters and digits.
    let tokenish = |c: char| c.is_ascii_alphanumeric() || "-_+=/".contains(c);
    let mut out = String::with_capacity(word.len());
    let mut run = String::new();
    let flush = |run: &mut String, out: &mut String| {
        let long = run.len() >= 32
            && run.chars().any(|c| c.is_ascii_digit())
            && run.chars().any(|c| c.is_ascii_alphabetic())
            && !run.contains("//");
        if long && run.matches('/').count() < 2 {
            out.push_str("[hidden]");
        } else {
            out.push_str(run);
        }
        run.clear();
    };
    for c in word.chars() {
        if tokenish(c) {
            run.push(c);
        } else {
            flush(&mut run, &mut out);
            out.push(c);
        }
    }
    flush(&mut run, &mut out);
    out
}

/// `text` written for a `mailto:` link.
fn percent(text: &str) -> String {
    url::form_urlencoded::byte_serialize(text.as_bytes())
        .collect::<String>()
        .replace('+', "%20")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_are_hidden_with_what_wraps_them_kept() {
        assert_eq!(
            redact("signed in as john.smith+x@mail.example.com.", ""),
            "signed in as [address]."
        );
        assert_eq!(
            redact("to <ann@x.org>, bob@y.co", ""),
            "to <[address]>, [address]"
        );
        // Not an address: no dot after the @.
        assert_eq!(redact("@here and a@b", ""), "@here and a@b");
    }

    #[test]
    fn secrets_and_tokens_are_hidden() {
        assert_eq!(redact("password: hunter2 ok", ""), "password: [hidden] ok");
        assert_eq!(redact("access_token=abc123&x", ""), "access_token=[hidden]");
        assert_eq!(
            redact("Authorization: Bearer abc", ""),
            "Authorization: [hidden] [hidden]"
        );
        assert_eq!(
            redact("id ya29a0AfB_byC8xRk2v1Qn7mZ3pLs9TtWw4Ee5Yy6Uu", ""),
            "id [hidden]"
        );
        // The word in a sentence is no secret's name.
        assert_eq!(
            redact("Gmail over IMAP (app password), shown", ""),
            "Gmail over IMAP (app password), shown"
        );
        // Words, versions and paths stay.
        assert_eq!(
            redact("indexed Inbox (300 of 412 messages) in 840 ms", ""),
            "indexed Inbox (300 of 412 messages) in 840 ms"
        );
        assert_eq!(
            redact("https://nimbra.me/releases/latest.json", ""),
            "https://nimbra.me/releases/latest.json"
        );
    }

    #[test]
    fn the_home_folder_is_written_as_a_tilde() {
        assert_eq!(
            redact("could not save /Users/ann/Library/x", "/Users/ann"),
            "could not save ~/Library/x"
        );
    }

    #[test]
    fn the_mailto_text_is_encoded() {
        assert_eq!(percent("a b\n&c"), "a%20b%0A%26c");
    }
}
