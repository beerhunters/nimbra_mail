//! How the engine's own requests for sender pictures leave the device (`fetching::get`,
//! `dns::txt`), as the user set them (`Settings::picture_route`):
//!
//! - With names looked up at 1.1.1.1 over HTTPS (`Route::secure_dns`), so the network's
//!   resolver and the sender's DNS server see Cloudflare rather than the user. On unless
//!   turned off.
//! - Otherwise directly, through the system's resolver.

use std::net::{IpAddr, SocketAddr};
use std::sync::{PoisonError, RwLock};
use std::time::Duration;

use anyhow::{Context as _, Result, anyhow, bail};

/// What 1.1.1.1 may take to answer.
const TIMEOUT: Duration = Duration::from_secs(15);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
/// Cloudflare's resolver, asked by address so no other resolver is needed to find it.
const ONE_ONE: &str = "https://1.1.1.1/dns-query";

/// Where picture requests go.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Route {
    /// Names are looked up at 1.1.1.1 over HTTPS.
    pub secure_dns: bool,
}

static ROUTE: RwLock<Option<Route>> = RwLock::new(None);

/// From now on, picture requests take `route`. The apps call it at launch and whenever the
/// settings behind it change.
pub fn set_route(route: Route) {
    *ROUTE.write().unwrap_or_else(PoisonError::into_inner) = Some(route);
}

/// The route set, or direct through the system's resolver before any was.
pub(crate) fn route() -> Route {
    ROUTE
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .unwrap_or_default()
}

/// An agent for the engine's own requests to 1.1.1.1.
fn agent() -> ureq::Agent {
    crate::tls::https_agent()
        .redirects(0)
        .https_only(true)
        .timeout_connect(CONNECT_TIMEOUT)
        .timeout(TIMEOUT)
        .user_agent("Nimbra")
        .build()
}

// ---------------------------------------------------------------- DNS over HTTPS

/// The TXT records of `name` at 1.1.1.1, each one's strings joined.
pub(crate) fn doh_txt(name: &str) -> Result<Vec<String>> {
    Ok(doh(name, 16)?
        .into_iter()
        .map(|data| txt_strings(&data))
        .collect())
}

/// The addresses of `netloc` ("host:port") from 1.1.1.1 (A and AAAA), as a resolver for a
/// download: refused unless every one is public (`rich::is_public`).
pub(crate) fn doh_addresses(netloc: &str) -> std::io::Result<Vec<SocketAddr>> {
    let refused =
        |why: &str| std::io::Error::new(std::io::ErrorKind::PermissionDenied, why.to_string());
    let (host, port) = netloc
        .rsplit_once(':')
        .and_then(|(host, port)| Some((host, port.parse::<u16>().ok()?)))
        .ok_or_else(|| refused("not a host and port"))?;
    let host = host.trim_start_matches('[').trim_end_matches(']');
    if let Ok(ip) = host.parse::<IpAddr>() {
        return crate::rich::is_public(ip)
            .then(|| vec![SocketAddr::new(ip, port)])
            .ok_or_else(|| refused("local addresses are not loaded"));
    }
    let lookup = |kind| doh(host, kind).map_err(|e| std::io::Error::other(format!("{e:#}")));
    let mut addresses: Vec<SocketAddr> = lookup(1)?
        .into_iter()
        .chain(lookup(28)?)
        .filter_map(|data| data.parse::<IpAddr>().ok())
        .map(|ip| SocketAddr::new(ip, port))
        .collect();
    addresses.dedup();
    if addresses.is_empty() || addresses.iter().any(|a| !crate::rich::is_public(a.ip())) {
        return Err(refused("local addresses are not loaded"));
    }
    Ok(addresses)
}

/// The `data` of each answer of `kind` (1 A, 16 TXT, 28 AAAA) for `name`, from 1.1.1.1's
/// JSON API. None for a name that does not exist.
fn doh(name: &str, kind: u16) -> Result<Vec<String>> {
    doh_with(&agent(), name, kind)
}

fn doh_with(agent: &ureq::Agent, name: &str, kind: u16) -> Result<Vec<String>> {
    if !is_dns_name(name) {
        bail!("not a domain name");
    }
    let answer: serde_json::Value = agent
        .get(ONE_ONE)
        .query("name", name)
        .query("type", &kind.to_string())
        .set("accept", "application/dns-json")
        .call()
        .map_err(|_| anyhow!("1.1.1.1 could not be reached"))?
        .into_json()
        .context("1.1.1.1's answer could not be read")?;
    doh_answers(&answer, kind)
}

/// The answers of `kind` in a JSON DNS reply: none for NXDOMAIN (3), an error for any other
/// failure (SERVFAIL and the like).
fn doh_answers(reply: &serde_json::Value, kind: u16) -> Result<Vec<String>> {
    match reply.get("Status").and_then(serde_json::Value::as_u64) {
        Some(0) => {}
        Some(3) => return Ok(Vec::new()),
        _ => bail!("1.1.1.1 could not answer now"),
    }
    Ok(reply
        .get("Answer")
        .and_then(serde_json::Value::as_array)
        .into_iter()
        .flatten()
        .filter(|answer| {
            answer.get("type").and_then(serde_json::Value::as_u64) == Some(u64::from(kind))
        })
        .filter_map(|answer| answer.get("data")?.as_str().map(str::to_string))
        .collect())
}

/// A TXT record as 1.1.1.1 writes it (`"v=BIMI1; " "l=https://..."`): its quoted strings
/// joined, escapes undone.
fn txt_strings(data: &str) -> String {
    let mut joined = String::new();
    let mut quoted = false;
    let mut chars = data.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => quoted = !quoted,
            '\\' if quoted => {
                if let Some(next) = chars.next() {
                    joined.push(next);
                }
            }
            c if quoted => joined.push(c),
            _ => {}
        }
    }
    if joined.is_empty() && !data.contains('"') {
        data.to_string()
    } else {
        joined
    }
}

/// A name the resolvers may be asked about: letters, digits, `-`, `_` and dots, at most 253.
fn is_dns_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 253
        && name.contains('.')
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_dns_answers_give_their_records_or_none() {
        let reply = serde_json::json!({
            "Status": 0,
            "Answer": [
                {"name": "default._bimi.shop.com", "type": 5, "data": "other.shop.com."},
                {"name": "default._bimi.shop.com", "type": 16, "data": "\"v=BIMI1; \" \"l=https://shop.com/l.svg\""},
                {"name": "default._bimi.shop.com", "type": 16, "data": "\"say \\\"hi\\\"\""},
            ]
        });
        let records: Vec<String> = doh_answers(&reply, 16)
            .unwrap()
            .iter()
            .map(|data| txt_strings(data))
            .collect();
        assert_eq!(records, ["v=BIMI1; l=https://shop.com/l.svg", "say \"hi\""]);
        let gone = serde_json::json!({"Status": 3});
        assert!(doh_answers(&gone, 16).unwrap().is_empty());
        let failed = serde_json::json!({"Status": 2});
        assert!(doh_answers(&failed, 16).is_err());
        assert!(doh_answers(&serde_json::json!({}), 16).is_err());
    }

    #[test]
    fn only_dns_names_are_asked_about() {
        assert!(is_dns_name("default._bimi.shop.co.uk"));
        for bad in [
            "",
            "localhost",
            "a b.com",
            "a.com/x",
            "a.com?x",
            &"a.".repeat(130),
        ] {
            assert!(!is_dns_name(bad), "{bad}");
        }
    }

    #[test]
    fn a_literal_address_is_a_download_target_only_when_public() {
        assert!(doh_addresses("127.0.0.1:443").is_err());
        assert!(doh_addresses("[::1]:443").is_err());
        assert_eq!(
            doh_addresses("93.184.215.14:443").unwrap(),
            ["93.184.215.14:443".parse::<SocketAddr>().unwrap()]
        );
        assert!(doh_addresses("no-port").is_err());
    }

    #[test]
    #[ignore = "network: asks 1.1.1.1"]
    fn live_one_one_answers_txt_and_addresses() {
        let records = doh_txt("default._bimi.apple.com").unwrap();
        assert!(
            records.iter().any(|r| r.starts_with("v=BIMI1")),
            "{records:?}"
        );
        assert!(!doh_addresses("github.com:443").unwrap().is_empty());
    }
}
