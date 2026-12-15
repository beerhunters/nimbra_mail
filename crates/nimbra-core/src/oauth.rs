//! What a sign-in brings back when the app runs the browser itself (iOS:
//! `ASWebAuthenticationSession`) and there is no loopback listener: the address it was sent
//! back to, which has to be the redirect that was asked for, with the `state` that was sent.
//!
//! The authorize URL and the code exchange are each provider's (`gmail::Authorization`,
//! `microsoft::Authorization`); this only reads the redirect. The code and the callback
//! address are never logged or put into error messages.
//!
//! `renew` is how a refresh token refused with `invalid_grant` is told from one that was
//! only replaced meanwhile (by another process with the same Keychain: the iOS app and its
//! notification extension), for every provider.

use anyhow::{Result, anyhow, bail};

use crate::mail::{Offline, SignedOut, sanitize};

/// Renews with the refresh token `used` (`request`, which fails with `SignedOut` when the
/// provider answers `invalid_grant`). A refusal may only mean that another process renewed
/// and saved a new refresh token meanwhile, so the saved one is read again (`stored`): when
/// it is another, the renewal is made once more with it, and that token is returned with
/// the answer, for the caller to use from now on. The saved sign-in is forgotten (`forget`)
/// only when the refused token is still the one saved; a Keychain that cannot be read
/// forgets nothing. When the saved token keeps changing under it, it is not signed out: it
/// fails as `Offline`, to be tried again. Blocking (network, Keychain).
pub(crate) fn renew<T>(
    used: &str,
    stored: impl Fn() -> Result<Option<String>>,
    forget: impl Fn(),
    request: impl Fn(&str) -> Result<T>,
) -> Result<(T, Option<String>)> {
    // Another process is renewing too: what it saved is its to use, and this one stays
    // signed in. Tried again later, it reads that token.
    let changing = || anyhow!(Offline).context("the sign-in changed meanwhile");
    let mut token = used.to_string();
    let mut changed = false;
    loop {
        let error = match request(&token) {
            Ok(answer) => return Ok((answer, changed.then_some(token))),
            Err(error) if error.is::<SignedOut>() => error,
            Err(error) => return Err(error),
        };
        match stored() {
            Ok(Some(saved)) if saved != token => {
                if changed {
                    // Changed again meanwhile: the newest is the next try's.
                    return Err(changing());
                }
                token = saved;
                changed = true;
            }
            Ok(Some(_)) => {
                forget();
                // The Keychain has no compare-and-delete: another process may have saved a
                // new token between the read above and the forget. One saved after the
                // forget is still there, so it is read again: a different token is kept
                // (not forgotten, not signed out) and tried, as above. One saved before
                // the forget and deleted by it cannot be told from here; that process
                // still holds it in memory and saves its next renewal.
                match stored() {
                    Ok(Some(saved)) if saved != token && !changed => {
                        token = saved;
                        changed = true;
                    }
                    Ok(Some(saved)) if saved != token => return Err(changing()),
                    _ => return Err(error),
                }
            }
            Ok(None) | Err(_) => return Err(error),
        }
    }
}

/// The authorization code from `callback`, the address the browser came back to. It has to
/// be `redirect_uri` itself (scheme, host, port and path) and carry `state`. `provider`
/// names who sent the user back, in an error ("Google", "Microsoft").
pub fn code(redirect_uri: &str, callback: &str, state: &str, provider: &str) -> Result<String> {
    let expected =
        url::Url::parse(redirect_uri).map_err(|_| anyhow!("The sign-in redirect is not valid."))?;
    let url = url::Url::parse(callback.trim())
        .map_err(|_| anyhow!("The sign-in came back in a form Nimbra does not know."))?;
    let same_place = url.scheme() == expected.scheme()
        && url.host_str() == expected.host_str()
        && url.port_or_known_default() == expected.port_or_known_default()
        && url.path().trim_end_matches('/') == expected.path().trim_end_matches('/');
    if !same_place {
        bail!("The sign-in came back somewhere else, so it was not used. Please try again.");
    }
    let param = |name: &str| {
        url.query_pairs()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.into_owned())
    };
    if param("state").as_deref() != Some(state) {
        bail!("The sign-in did not come back from the request Nimbra made. Please try again.");
    }
    if let Some(error) = param("error") {
        if error == "access_denied" {
            bail!("Sign-in was cancelled.");
        }
        bail!("{provider} reported: {}", sanitize(&error));
    }
    param("code")
        .filter(|code| !code.is_empty())
        .ok_or_else(|| anyhow!("{provider} did not send a sign-in code back. Please try again."))
}

/// A Keychain in memory for this crate's tests: every `keyring::Entry` goes to it once
/// `install` has run (process-wide), so no test reaches the real Keychain.
#[cfg(test)]
pub(crate) mod memory_keychain {
    use std::any::Any;
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex, OnceLock};

    type Items = Arc<Mutex<HashMap<(String, String), Vec<u8>>>>;

    struct Builder(Items);
    struct Item(Items, (String, String));

    impl keyring::credential::CredentialBuilderApi for Builder {
        fn build(
            &self,
            _: Option<&str>,
            service: &str,
            user: &str,
        ) -> keyring::Result<Box<keyring::credential::Credential>> {
            Ok(Box::new(Item(
                self.0.clone(),
                (service.to_string(), user.to_string()),
            )))
        }
        fn as_any(&self) -> &dyn Any {
            self
        }
    }

    impl keyring::credential::CredentialApi for Item {
        fn set_secret(&self, secret: &[u8]) -> keyring::Result<()> {
            self.0
                .lock()
                .unwrap()
                .insert(self.1.clone(), secret.to_vec());
            Ok(())
        }
        fn get_secret(&self) -> keyring::Result<Vec<u8>> {
            self.0
                .lock()
                .unwrap()
                .get(&self.1)
                .cloned()
                .ok_or(keyring::Error::NoEntry)
        }
        fn delete_credential(&self) -> keyring::Result<()> {
            self.0
                .lock()
                .unwrap()
                .remove(&self.1)
                .map(|_| ())
                .ok_or(keyring::Error::NoEntry)
        }
        fn as_any(&self) -> &dyn Any {
            self
        }
    }

    /// Routes the Keychain to memory, once per test process.
    pub(crate) fn install() {
        static ITEMS: OnceLock<Items> = OnceLock::new();
        ITEMS.get_or_init(|| {
            let items = Items::default();
            keyring::set_default_credential_builder(Box::new(Builder(items.clone())));
            items
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    fn revoked() -> anyhow::Error {
        SignedOut {
            account: String::new(),
        }
        .into()
    }

    #[test]
    fn a_token_replaced_meanwhile_is_used_and_kept() {
        let saved = Mutex::new(Some("new".to_string()));
        let tried = Mutex::new(Vec::new());
        let (answer, changed) = renew(
            "old",
            || Ok(saved.lock().unwrap().clone()),
            || *saved.lock().unwrap() = None,
            |token| {
                tried.lock().unwrap().push(token.to_string());
                if token == "new" {
                    Ok("access")
                } else {
                    Err(revoked())
                }
            },
        )
        .unwrap();
        assert_eq!((answer, changed.as_deref()), ("access", Some("new")));
        assert_eq!(*tried.lock().unwrap(), ["old", "new"]);
        assert_eq!(saved.lock().unwrap().as_deref(), Some("new"));
    }

    #[test]
    fn a_refused_token_still_saved_is_forgotten_and_nothing_else_is() {
        // Still the saved one: signed out, and forgotten.
        let saved = Mutex::new(Some("old".to_string()));
        let error = renew(
            "old",
            || Ok(saved.lock().unwrap().clone()),
            || *saved.lock().unwrap() = None,
            |_| Err::<(), _>(revoked()),
        )
        .unwrap_err();
        assert!(error.is::<SignedOut>());
        assert_eq!(*saved.lock().unwrap(), None);
        // A replacement refused too, and replaced again meanwhile: nothing is forgotten,
        // and it is not signed out (the newest is the next try's).
        let saved = Mutex::new(Some("new".to_string()));
        let reads = Mutex::new(0);
        let error = renew(
            "old",
            || {
                let mut reads = reads.lock().unwrap();
                *reads += 1;
                Ok(Some(if *reads == 1 { "new" } else { "newer" }.to_string()))
            },
            || *saved.lock().unwrap() = None,
            |_| Err::<(), _>(revoked()),
        )
        .unwrap_err();
        assert!(error.is::<crate::mail::Offline>() && !error.is::<SignedOut>());
        assert_eq!(saved.lock().unwrap().as_deref(), Some("new"));
        // A Keychain that cannot be read forgets nothing; other errors are passed on.
        let forgot = Mutex::new(false);
        assert!(
            renew(
                "old",
                || Err(anyhow!("locked")),
                || *forgot.lock().unwrap() = true,
                |_| Err::<(), _>(revoked()),
            )
            .unwrap_err()
            .is::<SignedOut>()
        );
        assert!(!*forgot.lock().unwrap());
        let offline = renew(
            "old",
            || unreachable!(),
            || unreachable!(),
            |_| Err::<(), _>(anyhow!(crate::mail::Offline)),
        )
        .unwrap_err();
        assert!(offline.is::<crate::mail::Offline>());
    }

    #[test]
    fn a_token_saved_right_after_the_forget_is_kept_and_not_signed_out() {
        // Another process saves "newer" between this one's read and its forget's end.
        let saved = Mutex::new(Some("old".to_string()));
        let (answer, changed) = renew(
            "old",
            || Ok(saved.lock().unwrap().clone()),
            || *saved.lock().unwrap() = Some("newer".into()),
            |token| {
                if token == "newer" {
                    Ok("access")
                } else {
                    Err(revoked())
                }
            },
        )
        .unwrap();
        assert_eq!((answer, changed.as_deref()), ("access", Some("newer")));
        assert_eq!(saved.lock().unwrap().as_deref(), Some("newer"), "kept");
    }

    const GOOGLE: &str = "com.googleusercontent.apps.123-abc:/oauth2redirect";
    const MICROSOFT: &str = "msauth.me.nimbra.ios://auth";

    #[test]
    fn the_code_comes_back_to_the_redirect_with_its_state() {
        let url = format!("{GOOGLE}?state=s1&code=c0de&scope=x");
        assert_eq!(code(GOOGLE, &url, "s1", "Google").unwrap(), "c0de");
        let url = format!("{MICROSOFT}?code=abc&state=s2");
        assert_eq!(code(MICROSOFT, &url, "s2", "Microsoft").unwrap(), "abc");
    }

    #[test]
    fn another_state_is_refused() {
        let url = format!("{GOOGLE}?state=other&code=c0de");
        assert!(code(GOOGLE, &url, "s1", "Google").is_err());
        let url = format!("{GOOGLE}?code=c0de");
        assert!(code(GOOGLE, &url, "s1", "Google").is_err());
    }

    #[test]
    fn another_place_is_refused() {
        for url in [
            "com.googleusercontent.apps.999-evil:/oauth2redirect?state=s1&code=c",
            "com.googleusercontent.apps.123-abc:/elsewhere?state=s1&code=c",
            "https://example.com/oauth2redirect?state=s1&code=c",
        ] {
            assert!(code(GOOGLE, url, "s1", "Google").is_err(), "{url}");
        }
        assert!(
            code(
                MICROSOFT,
                "msauth.me.nimbra.ios://evil?state=s&code=c",
                "s",
                "M"
            )
            .is_err()
        );
    }

    #[test]
    fn a_cancel_or_an_error_says_so_without_echoing_it_raw() {
        let url = format!("{GOOGLE}?state=s1&error=access_denied");
        let error = code(GOOGLE, &url, "s1", "Google").unwrap_err().to_string();
        assert_eq!(error, "Sign-in was cancelled.");
        let url = format!("{GOOGLE}?state=s1&error=%3Cscript%3E");
        let error = code(GOOGLE, &url, "s1", "Google").unwrap_err().to_string();
        assert!(!error.contains('<'), "{error}");
    }

    #[test]
    fn no_code_is_an_error() {
        let url = format!("{GOOGLE}?state=s1&code=");
        assert!(code(GOOGLE, &url, "s1", "Google").is_err());
    }
}
