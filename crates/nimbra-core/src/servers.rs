//! Where an account that is not Gmail gets its mail: the IMAP and SMTP servers it uses, and
//! its password, which is kept in the system keychain (never in the settings file). A
//! Microsoft account has no password here: its sign-in is in `microsoft.rs`.
//!
//! Security notes:
//! - Both servers are only ever reached over TLS: from the first byte (`Tls`), or after
//!   STARTTLS (`StartTls`), which is required: a server that does not offer it is refused,
//!   never spoken to in plain text.
//! - Host names are checked before use, so a typed or discovered one cannot carry anything
//!   else into a connection or a command.

use anyhow::{Context as _, Result, bail};
use serde::{Deserialize, Serialize};

use crate::mail::{AppPasswordProvider, is_account_id};

const KEYCHAIN_SERVICE: &str = "nimbra";
const KEYCHAIN_USER: &str = "mail-password";

/// How a connection is made secure.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Security {
    /// TLS from the start (IMAP 993, SMTP 465).
    Tls,
    /// A plain connection made secure with STARTTLS before anything else is said (IMAP
    /// 143, SMTP 587).
    StartTls,
}

/// One server: host, port and how it is secured.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Server {
    pub host: String,
    pub port: u16,
    pub security: Security,
    /// The SHA-256 fingerprint (hex) of a certificate the user trusted for a server on this
    /// computer, such as Proton Mail Bridge's (`tls::CertificateProblem::Local`). Used only
    /// while `host` is on this computer (`tls::is_local`); any other host's certificate is
    /// always checked against the authorities.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub certificate: Option<String>,
}

impl Server {
    pub fn new(host: &str, port: u16, security: Security) -> Self {
        Server {
            host: host.trim().trim_end_matches('.').to_ascii_lowercase(),
            port,
            security,
            certificate: None,
        }
    }

    /// This server, trusting the certificate with this fingerprint (`certificate`).
    pub fn trusting(mut self, fingerprint: &str) -> Self {
        self.certificate = Some(fingerprint.trim().to_ascii_lowercase());
        self
    }

    pub(crate) fn is_gmail_smtp(&self) -> bool {
        matches!(self.host.as_str(), "smtp.gmail.com" | "smtp.googlemail.com")
    }

    /// Yahoo's, AOL's and iCloud's own servers (any host under yahoo.com, aol.com or me.com,
    /// such as imap.mail.yahoo.com, smtp.aol.com or imap.mail.me.com), which take only an app
    /// password and refuse the account's own with nothing but "invalid credentials" (iCloud:
    /// "Authentication Failed").
    /// Zoho Mail's servers, in any of its data centres (imap.zoho.eu, imappro.zoho.com…).
    /// Zoho keeps each message in one folder: its IMAP COPY moves the message.
    pub(crate) fn is_zoho(&self) -> bool {
        [
            "zoho.com",
            "zoho.eu",
            "zoho.in",
            "zoho.com.au",
            "zoho.jp",
            "zoho.sa",
            "zoho.uk",
            "zohocloud.ca",
        ]
        .iter()
        .any(|domain| {
            self.host
                .strip_suffix(domain)
                .is_some_and(|rest| rest.ends_with('.'))
        })
    }

    pub(crate) fn app_password_provider(&self) -> Option<AppPasswordProvider> {
        let under = |domain: &str| {
            self.host == domain
                || self
                    .host
                    .strip_suffix(domain)
                    .is_some_and(|rest| rest.ends_with('.'))
        };
        if under("yahoo.com") {
            Some(AppPasswordProvider::Yahoo)
        } else if under("aol.com") {
            Some(AppPasswordProvider::Aol)
        } else if under("me.com") {
            Some(AppPasswordProvider::Apple)
        } else {
            None
        }
    }

    /// Refuses a host that is not a plain DNS name (or IP address) and port 0.
    pub fn check(&self) -> Result<()> {
        if self.port == 0 {
            bail!("“{}” needs a port.", self.host);
        }
        if !is_host(&self.host) {
            bail!(
                "“{}” is not a server name.",
                crate::mail::sanitize(&self.host)
            );
        }
        Ok(())
    }
}

/// An account's servers and the name it signs in with (usually its address).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Servers {
    pub username: String,
    pub imap: Server,
    pub smtp: Server,
}

impl Servers {
    /// Gmail's own servers, both of them, which take an app password.
    pub fn is_gmail(&self) -> bool {
        matches!(
            self.imap.host.as_str(),
            "imap.gmail.com" | "imap.googlemail.com"
        ) && self.smtp.is_gmail_smtp()
    }

    /// The password to sign in with, from what was typed or pasted: without control
    /// characters (line breaks, tabs) around it, and for Gmail, a Google app password
    /// without the spaces Google shows it with. Any other provider's password may hold
    /// spaces, so they stay.
    pub fn normalize_password(&self, typed: &str) -> String {
        let typed = typed.trim_matches(|c: char| c.is_control());
        if !self.is_gmail() {
            return typed.to_string();
        }
        let joined: String = typed.chars().filter(|c| !c.is_whitespace()).collect();
        if joined.len() == 16 && joined.chars().all(|c| c.is_ascii_alphabetic()) {
            joined
        } else {
            typed.trim().to_string()
        }
    }

    pub fn check(&self) -> Result<()> {
        if self.username.trim().is_empty() || self.username.chars().any(char::is_control) {
            bail!("The user name is empty or not valid.");
        }
        self.imap.check()?;
        self.smtp.check()
    }
}

/// Gmail's IMAP and SMTP servers for a Google account (gmail.com or Google Workspace),
/// signed in to with the full address. From
/// <https://developers.google.com/workspace/gmail/imap/imap-smtp>.
pub fn gmail(email: &str) -> Servers {
    Servers {
        username: email.trim().to_string(),
        imap: Server::new("imap.gmail.com", 993, Security::Tls),
        smtp: Server::new("smtp.gmail.com", 465, Security::Tls),
    }
}

/// What one sign-in to a server sends: a password, or an OAuth access token (XOAUTH2).
#[derive(Clone)]
pub enum Secret {
    Password(String),
    Bearer(String),
}

/// The XOAUTH2 sign-in string (before base64): `user=…^Aauth=Bearer …^A^A`. Neither part
/// may hold a control character or a space, so neither can end the string early.
pub fn xoauth2(user: &str, token: &str) -> Result<String> {
    let plain = |s: &str| !s.is_empty() && !s.chars().any(|c| c.is_control() || c == ' ');
    if !plain(user) || !plain(token) {
        bail!("The user name or sign-in is not valid.");
    }
    Ok(format!("user={user}\x01auth=Bearer {token}\x01\x01"))
}

/// Letters, digits, hyphens and dots, as a DNS name is; or an IP address.
pub fn is_host(host: &str) -> bool {
    if host.parse::<std::net::IpAddr>().is_ok() {
        return true;
    }
    !host.is_empty()
        && host.len() <= 253
        && host.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
        })
}

fn keychain(account: &str) -> Result<keyring::Entry> {
    if account.is_empty() || !is_account_id(account) {
        bail!("unexpected account id");
    }
    crate::secret_store::prepare();
    keyring::Entry::new(KEYCHAIN_SERVICE, &format!("{KEYCHAIN_USER}-{account}"))
        .context("opening the system keychain")
}

/// The account's saved password: `None` when there is none. A keychain that cannot be read
/// (denied, locked) is an error, which is not the same as having none.
pub fn stored_password(account: &str) -> Result<Option<String>> {
    match keychain(account)?.get_password() {
        Ok(password) => Ok(Some(password)),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(error) => Err(error).context("reading the password from the system keychain"),
    }
}

pub fn store_password(account: &str, password: &str) -> Result<()> {
    keychain(account)?
        .set_password(password)
        .context("saving the password to the system keychain")
}

pub fn forget_password(account: &str) {
    if let Ok(entry) = keychain(account) {
        let _ = entry.delete_credential();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_plain_host_names_are_servers() {
        for host in [
            "imap.zoho.eu",
            "mail.example.co.uk",
            "127.0.0.1",
            "::1",
            "a-b.c",
        ] {
            assert!(is_host(host), "{host}");
        }
        for host in [
            "",
            "imap.zoho.eu\r\nA1 LOGOUT",
            "mail example.com",
            "-bad.com",
            "bad-.com",
            "a..b",
            "ex ample",
            "host:993",
            "user@host",
        ] {
            assert!(!is_host(host), "{host:?}");
        }
    }

    #[test]
    fn zoho_is_known_in_every_data_centre_and_nowhere_else() {
        for host in [
            "imap.zoho.com",
            "imap.zoho.eu",
            "imappro.zoho.eu",
            "IMAP.Zoho.in.",
            "imap.zoho.com.au",
            "imap.zohocloud.ca",
        ] {
            assert!(Server::new(host, 993, Security::Tls).is_zoho(), "{host}");
        }
        for host in [
            "zoho.eu",
            "imap.notzoho.eu",
            "imap.zoho.eu.example.com",
            "imap.fastmail.com",
            "outlook.office365.com",
        ] {
            assert!(!Server::new(host, 993, Security::Tls).is_zoho(), "{host}");
        }
    }

    #[test]
    fn the_xoauth2_string_is_exact_and_refuses_odd_parts() {
        assert_eq!(
            xoauth2("ana@outlook.com", "EwB.abc-_+/=").unwrap(),
            "user=ana@outlook.com\x01auth=Bearer EwB.abc-_+/=\x01\x01"
        );
        for (user, token) in [
            ("", "t"),
            ("a@b.c", ""),
            ("a@b.c\x01auth=Bearer x", "t"),
            ("a@b.c", "t\x01\x01"),
            ("a@b.c", "t\r\nA1 LOGOUT"),
            ("a b@c.d", "t"),
        ] {
            assert!(xoauth2(user, token).is_err(), "{user:?} {token:?}");
        }
    }

    fn on(host: &str) -> Servers {
        Servers {
            username: "jo@example.com".into(),
            imap: Server::new(host, 993, Security::Tls),
            smtp: Server::new("smtp.example.com", 465, Security::Tls),
        }
    }

    #[test]
    fn a_google_app_password_loses_the_spaces_it_is_shown_with() {
        let gmail = gmail("jo@example.com");
        for typed in [
            "abcd efgh ijkl mnop",
            "abcdefghijklmnop",
            " abcd efgh ijkl mnop\n",
            "\tabcd\u{a0}efgh ijkl  mnop\r\n",
        ] {
            assert_eq!(
                gmail.normalize_password(typed),
                "abcdefghijklmnop",
                "{typed:?}"
            );
        }
        assert_eq!(
            gmail.normalize_password("ABCD EFGH IJKL MNOP"),
            "ABCDEFGHIJKLMNOP"
        );
    }

    #[test]
    fn a_google_password_that_is_not_an_app_password_keeps_its_inner_spaces() {
        let gmail = gmail("jo@example.com");
        assert_eq!(gmail.normalize_password(" my old pass \n"), "my old pass");
        assert_eq!(
            gmail.normalize_password("abcd efgh ijkl mno1"),
            "abcd efgh ijkl mno1"
        );
    }

    #[test]
    fn another_providers_password_keeps_its_spaces_and_loses_a_pasted_line_break() {
        let other = on("imap.example.com");
        assert_eq!(
            other.normalize_password("abcd efgh ijkl mnop"),
            "abcd efgh ijkl mnop"
        );
        assert_eq!(other.normalize_password(" pass word \r\n"), " pass word ");
    }

    #[test]
    fn a_password_of_only_whitespace_is_empty() {
        assert_eq!(gmail("jo@example.com").normalize_password(" \n"), "");
        assert_eq!(on("imap.example.com").normalize_password("\r\n"), "");
    }

    #[test]
    fn only_gmails_own_hosts_are_gmail() {
        assert!(gmail("jo@example.com").is_gmail());
        let older = Servers {
            imap: Server::new("imap.googlemail.com", 993, Security::Tls),
            smtp: Server::new("smtp.googlemail.com", 587, Security::StartTls),
            ..gmail("jo@example.com")
        };
        assert!(older.is_gmail());
        for host in ["imap.gmail.com", "imap.gmail.com.evil.net", "gmail.com"] {
            assert!(!on(host).is_gmail(), "{host}");
        }
    }

    #[test]
    fn only_yahoos_aols_and_iclouds_own_hosts_want_an_app_password() {
        let provider = |host: &str| Server::new(host, 993, Security::Tls).app_password_provider();
        for host in [
            "imap.mail.yahoo.com",
            "smtp.mail.yahoo.com",
            "IMAP.Mail.Yahoo.com.",
        ] {
            assert_eq!(provider(host), Some(AppPasswordProvider::Yahoo), "{host}");
        }
        for host in ["imap.aol.com", "smtp.aol.com"] {
            assert_eq!(provider(host), Some(AppPasswordProvider::Aol), "{host}");
        }
        for host in ["imap.mail.me.com", "smtp.mail.me.com"] {
            assert_eq!(provider(host), Some(AppPasswordProvider::Apple), "{host}");
        }
        for host in [
            "imap.fastmail.com",
            "imap.me.com.evil.net",
            "notme.com",
            "imap.gmail.com",
            "imap.example.com",
            "notyahoo.com",
            "imap.yahoo.com.evil.net",
            "imap.myaol.com",
        ] {
            assert_eq!(provider(host), None, "{host}");
        }
    }

    #[test]
    fn a_server_is_kept_as_its_plain_lowercase_name() {
        let server = Server::new(" IMAP.Zoho.com. ", 993, Security::Tls);
        assert_eq!(server.host, "imap.zoho.com");
        assert!(server.check().is_ok());
        assert!(
            Server::new("imap.zoho.com", 0, Security::Tls)
                .check()
                .is_err()
        );
    }
}
