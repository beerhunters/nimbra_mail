//! Extracts video-conferencing join links from calendar events.
//!
//! Supports Zoom (primary), Yandex Telemost, Google Meet, Microsoft Teams and Kontur Talk.
//! Only safe URL schemes (`https`, `http`, `zoommtg`) are ever accepted.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Provider {
    Zoom,
    YandexTelemost,
    GoogleMeet,
    Teams,
    KonturTalk,
}

impl Provider {
    pub fn label(self) -> &'static str {
        match self {
            Provider::Zoom => "Zoom",
            Provider::YandexTelemost => "Яндекс Телемост",
            Provider::GoogleMeet => "Google Meet",
            Provider::Teams => "Microsoft Teams",
            Provider::KonturTalk => "Контур.Толк",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MeetingLink {
    pub url: String,
    pub provider: Provider,
}

/// Extracts the best supported meeting link from an event's URL, location and notes.
pub fn extract(
    url_field: Option<&str>,
    location: Option<&str>,
    notes: Option<&str>,
) -> Option<MeetingLink> {
    let mut fallback: Option<MeetingLink> = None;
    for field in [url_field, location, notes].into_iter().flatten() {
        for candidate in find_urls(field) {
            if let Some(link) = classify(candidate) {
                if link.provider == Provider::Zoom {
                    return Some(link);
                }
                if fallback.is_none() {
                    fallback = Some(link);
                }
            }
        }
    }
    fallback
}

/// Validates that `raw` is a safe meeting URL we are allowed to pass to `/usr/bin/open`.
pub fn is_safe_meeting_url(raw: &str) -> bool {
    classify(raw).is_some()
}

fn classify(raw: &str) -> Option<MeetingLink> {
    let cleaned = trim_url(raw);
    let parsed = url::Url::parse(cleaned).ok()?;
    let scheme = parsed.scheme();
    if scheme == "zoommtg" {
        return Some(MeetingLink {
            url: parsed.to_string(),
            provider: Provider::Zoom,
        });
    }
    if !matches!(scheme, "https" | "http") {
        return None;
    }
    let host = parsed.host_str()?.to_ascii_lowercase();
    let provider = if is_host(&host, "zoom.us")
        || is_host(&host, "zoom.com")
        || is_host(&host, "zoomgov.com")
    {
        // Require a join/meeting path so generic marketing links to zoom.us are ignored.
        let path = parsed.path();
        if path.starts_with("/j/")
            || path.starts_with("/w/")
            || path.starts_with("/s/")
            || path.starts_with("/my/")
            || path.contains("/join")
            || path.starts_with("/wc/")
        {
            Provider::Zoom
        } else {
            return None;
        }
    } else if host == "telemost.yandex.ru"
        || host == "telemost.yandex.com"
        || host == "telemost.360.yandex.ru"
    {
        Provider::YandexTelemost
    } else if host == "meet.google.com" {
        Provider::GoogleMeet
    } else if host == "teams.microsoft.com"
        || host == "teams.live.com"
        || host == "teams.microsoft.us"
    {
        Provider::Teams
    } else if is_host(&host, "ktalk.ru") || is_host(&host, "talk.kontur.ru") {
        Provider::KonturTalk
    } else {
        return None;
    };
    Some(MeetingLink {
        url: parsed.to_string(),
        provider,
    })
}

fn is_host(host: &str, domain: &str) -> bool {
    host == domain
        || host
            .strip_suffix(domain)
            .is_some_and(|prefix| prefix.ends_with('.'))
}

fn find_urls(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut rest = text;
    while !rest.is_empty() {
        let next = ["https://", "http://", "zoommtg://"]
            .into_iter()
            .filter_map(|prefix| rest.find(prefix))
            .min();
        let Some(start) = next else {
            break;
        };
        let slice = &rest[start..];
        let end = slice
            .find(|c: char| c.is_whitespace() || matches!(c, '<' | '>' | '"' | '\''))
            .unwrap_or(slice.len());
        let candidate = trim_url(&slice[..end]);
        if !candidate.is_empty() {
            out.push(candidate);
        }
        rest = &slice[end..];
    }
    out
}

fn trim_url(s: &str) -> &str {
    s.trim().trim_end_matches(|c: char| {
        matches!(c, '.' | ',' | ';' | ':' | '!' | '?' | ')' | ']' | '}')
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_zoom_from_notes_and_prefers_it() {
        let notes = "Join Zoom Meeting:\nhttps://us02web.zoom.us/j/81234567890?pwd=abc123.\nThanks!";
        let link = extract(None, None, Some(notes)).unwrap();
        assert_eq!(link.provider, Provider::Zoom);
        assert_eq!(link.url, "https://us02web.zoom.us/j/81234567890?pwd=abc123");
    }

    #[test]
    fn extracts_telemost_meet_teams_and_kontur_talk() {
        assert_eq!(
            extract(Some("https://telemost.yandex.ru/j/12345678901234"), None, None)
                .unwrap()
                .provider,
            Provider::YandexTelemost
        );
        assert_eq!(
            extract(None, Some("https://meet.google.com/abc-defg-hij"), None)
                .unwrap()
                .provider,
            Provider::GoogleMeet
        );
        assert_eq!(
            extract(
                None,
                None,
                Some("Click: <https://teams.microsoft.com/l/meetup-join/19%3ameeting>")
            )
            .unwrap()
            .provider,
            Provider::Teams
        );
        assert_eq!(
            extract(None, Some("https://company.ktalk.ru/room123"), None)
                .unwrap()
                .provider,
            Provider::KonturTalk
        );
    }

    #[test]
    fn ignores_non_meeting_or_unsafe_links() {
        assert!(extract(Some("https://zoom.us/pricing"), None, None).is_none());
        assert!(extract(Some("javascript:alert(1)"), None, None).is_none());
        assert!(extract(Some("file:///etc/passwd"), None, None).is_none());
    }
}
