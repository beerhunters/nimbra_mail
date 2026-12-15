//! Calendar invitations (`.ics`, RFC 5545): what the card over a conversation shows of each
//! event in one (`reading::event_cards`). Only what a person takes in at a glance is read:
//! title, when, where, a phone number and a link to join, and whether it was cancelled.

use chrono::{
    DateTime, Datelike, FixedOffset, Local, NaiveDate, NaiveDateTime, TimeZone, Timelike, Utc,
};

/// One event of an invitation.
#[derive(Clone, Debug, PartialEq)]
pub struct Event {
    /// Updates to an event keep its UID: the newest message's copy stands for it.
    pub uid: String,
    pub title: Option<String>,
    pub start: When,
    /// When it ends, if after it starts; an all-day event's last day (not the day after).
    pub end: Option<When>,
    pub location: Option<String>,
    pub phone: Option<String>,
    /// Where to join it online (https only).
    pub link: Option<String>,
    /// Organizer email address (`ORGANIZER:mailto:...`), when present.
    pub organizer: Option<String>,
    /// Event `SEQUENCE` number, preserved in iTIP replies.
    pub sequence: Option<String>,
    pub cancelled: bool,
}

/// Participant RSVP status for an `.ics` invitation (RFC 5546 `METHOD:REPLY`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rsvp {
    Accepted,
    Tentative,
    Declined,
}

impl Rsvp {
    pub fn partstat(self) -> &'static str {
        match self {
            Rsvp::Accepted => "ACCEPTED",
            Rsvp::Tentative => "TENTATIVE",
            Rsvp::Declined => "DECLINED",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Rsvp::Accepted => "Принять",
            Rsvp::Tentative => "Под вопросом",
            Rsvp::Declined => "Отклонить",
        }
    }

    pub fn subject_prefix(self) -> &'static str {
        match self {
            Rsvp::Accepted => "Принято",
            Rsvp::Tentative => "Под вопросом",
            Rsvp::Declined => "Отклонено",
        }
    }
}

/// Builds a standard RFC 5546 iTIP `METHOD:REPLY` `.ics` body for responding to an organizer
/// (understood by Exchange, Outlook, Google Calendar, Apple Calendar and Yandex).
pub fn build_rsvp_ics(event: &Event, attendee_email: &str, rsvp: Rsvp) -> String {
    let dtstamp = Utc::now().format("%Y%m%dT%H%M%SZ");
    let fmt_when = |w: When, is_end: bool| -> String {
        match w {
            When::Day(d) => {
                let day = if is_end {
                    d.succ_opt().unwrap_or(d)
                } else {
                    d
                };
                format!(";VALUE=DATE:{}", day.format("%Y%m%d"))
            }
            When::At(dt) => format!(":{}", dt.with_timezone(&Utc).format("%Y%m%dT%H%M%SZ")),
        }
    };
    let mut lines = vec![
        "BEGIN:VCALENDAR".to_string(),
        "VERSION:2.0".to_string(),
        "PRODID:-//Nimbra Mail//Calendar RSVP//EN".to_string(),
        "METHOD:REPLY".to_string(),
        "BEGIN:VEVENT".to_string(),
        format!("UID:{}", event.uid),
        format!("DTSTAMP:{dtstamp}"),
        format!("DTSTART{}", fmt_when(event.start, false)),
    ];
    if let Some(end) = event.end {
        lines.push(format!("DTEND{}", fmt_when(end, true)));
    }
    if let Some(title) = &event.title {
        let escaped = title
            .replace('\\', "\\\\")
            .replace(';', "\\;")
            .replace(',', "\\,")
            .replace('\n', "\\n");
        lines.push(format!("SUMMARY:{escaped}"));
    }
    if let Some(org) = &event.organizer {
        lines.push(format!("ORGANIZER:mailto:{org}"));
    }
    if let Some(seq) = &event.sequence {
        lines.push(format!("SEQUENCE:{seq}"));
    }
    lines.push(format!(
        "ATTENDEE;PARTSTAT={}:mailto:{}",
        rsvp.partstat(),
        attendee_email.trim()
    ));
    lines.push("END:VEVENT".to_string());
    lines.push("END:VCALENDAR".to_string());
    lines.join("\r\n") + "\r\n"
}

/// An event's start or end, in this computer's time zone.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum When {
    Day(NaiveDate),
    At(DateTime<Local>),
}

impl When {
    /// The day it falls on, here.
    pub fn date(self) -> NaiveDate {
        match self {
            When::Day(day) => day,
            When::At(at) => at.date_naive(),
        }
    }
}

/// The largest `.ics` read: one is a few KB, and it comes from anyone's mail.
const MOST_BYTES: usize = 1024 * 1024;
/// The most events read from one file; the rest are left out.
const MOST_EVENTS: usize = 50;

/// The events in an `.ics` file, in its order; none when it has none, isn't one, or is
/// larger than an invitation is (`MOST_BYTES`).
pub fn events(ics: &str) -> Vec<Event> {
    if ics.len() > MOST_BYTES {
        return Vec::new();
    }
    let lines = unfold(ics);
    let cancel_all = lines
        .iter()
        .any(|l| l.name == "METHOD" && l.value.eq_ignore_ascii_case("CANCEL"));
    let zones = zones(&lines);
    let mut events: Vec<(Event, bool)> = Vec::new();
    let mut inside: Option<Vec<&Line>> = None;
    let mut depth = 0;
    for line in &lines {
        match (line.name.as_str(), line.value.to_ascii_uppercase().as_str()) {
            ("BEGIN", "VEVENT") if inside.is_none() => {
                if events.len() >= MOST_EVENTS {
                    break;
                }
                inside = Some(Vec::new());
                depth = 0;
            }
            ("BEGIN", _) if inside.is_some() => depth += 1,
            ("END", "VEVENT") if depth == 0 => {
                if let Some(props) = inside.take()
                    && let Some(event) = event(&props, &zones, cancel_all)
                {
                    let master = !props.iter().any(|p| p.name == "RECURRENCE-ID");
                    events.push((event, master));
                }
            }
            ("END", _) if inside.is_some() => depth -= 1,
            // An alarm's own properties aren't the event's.
            _ => {
                if depth == 0
                    && let Some(props) = &mut inside
                {
                    props.push(line);
                }
            }
        }
    }
    // A repeating event's changed occurrences share its UID: the event itself stands for
    // them, when it is there.
    let mut kept: Vec<Event> = Vec::new();
    for (event, master) in &events {
        let shadowed = !master && events.iter().any(|(e, m)| *m && e.uid == event.uid);
        if !shadowed && !kept.iter().any(|e| e.uid == event.uid) {
            kept.push(event.clone());
        }
    }
    kept
}

/// A content line: `NAME;PARAM=value:VALUE`.
#[derive(Debug)]
struct Line {
    name: String,
    params: Vec<(String, String)>,
    value: String,
}

impl Line {
    fn param(&self, name: &str) -> Option<&str> {
        self.params
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }
}

/// The file's lines, folded ones joined (a line starting with a space or tab goes on the one
/// before it).
fn unfold(ics: &str) -> Vec<Line> {
    let mut joined: Vec<String> = Vec::new();
    for raw in ics.split('\n') {
        let raw = raw.strip_suffix('\r').unwrap_or(raw);
        match (raw.strip_prefix([' ', '\t']), joined.last_mut()) {
            (Some(more), Some(last)) => last.push_str(more),
            _ if !raw.is_empty() => joined.push(raw.to_string()),
            _ => {}
        }
    }
    joined.iter().filter_map(|l| line(l)).collect()
}

fn line(text: &str) -> Option<Line> {
    // The value starts at the first colon outside a quoted parameter.
    let mut quoted = false;
    let colon = text.char_indices().find_map(|(i, ch)| match ch {
        '"' => {
            quoted = !quoted;
            None
        }
        ':' if !quoted => Some(i),
        _ => None,
    })?;
    let (head, value) = (&text[..colon], &text[colon + 1..]);
    let mut parts = head.split(';');
    let name = parts.next()?.trim().to_ascii_uppercase();
    let params = parts
        .filter_map(|p| p.split_once('='))
        .map(|(k, v)| {
            (
                k.trim().to_ascii_uppercase(),
                v.trim_matches('"').to_string(),
            )
        })
        .collect();
    Some(Line {
        name,
        params,
        value: value.to_string(),
    })
}

/// A TEXT value with its escapes undone.
fn text(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            out.push(ch);
            continue;
        }
        match chars.next() {
            Some('n' | 'N') => out.push('\n'),
            Some(other) => out.push(other),
            None => {}
        }
    }
    out.trim().to_string()
}

fn event(props: &[&Line], zones: &[Zone], cancel_all: bool) -> Option<Event> {
    let get = |name: &str| props.iter().find(|p| p.name == name).copied();
    let said = |name: &str| get(name).map(|p| text(&p.value)).filter(|v| !v.is_empty());
    let start = when(get("DTSTART")?, zones)?;
    let end = get("DTEND")
        .and_then(|p| when(p, zones))
        .map(|end| match (start, end) {
            // DTEND of a day is the day after the last.
            (When::Day(_), When::Day(day)) => When::Day(day.pred_opt().unwrap_or(day)),
            _ => end,
        })
        .filter(|end| match (start, *end) {
            (When::Day(s), When::Day(e)) => e > s,
            (When::At(s), When::At(e)) => e > s,
            _ => false,
        });
    let location = said("LOCATION");
    let description = said("DESCRIPTION");
    let link = [
        "X-GOOGLE-CONFERENCE",
        "X-MICROSOFT-SKYPETEAMSMEETINGURL",
        "URL",
    ]
    .into_iter()
    .filter_map(said)
    .find(|v| is_https(v))
    .or_else(|| location.clone().filter(|l| is_https(l)))
    .or_else(|| description.as_deref().and_then(meeting_link));
    let phone = [location.as_deref(), description.as_deref()]
        .into_iter()
        .flatten()
        .find_map(phone);
    let organizer = get("ORGANIZER")
        .map(|p| {
            let v = p.value.trim();
            v.strip_prefix("mailto:")
                .or_else(|| v.strip_prefix("MAILTO:"))
                .unwrap_or(v)
                .trim()
                .to_string()
        })
        .filter(|v| v.contains('@'));
    let sequence = said("SEQUENCE");
    Some(Event {
        uid: said("UID").unwrap_or_default(),
        title: said("SUMMARY"),
        start,
        end,
        phone,
        // A link alone is not a place: it is the Join button's.
        location: location.filter(|l| !is_https(l)),
        link,
        organizer,
        sequence,
        cancelled: cancel_all
            || get("STATUS").is_some_and(|p| p.value.eq_ignore_ascii_case("CANCELLED")),
    })
}

fn is_https(value: &str) -> bool {
    let value = value.trim();
    value.len() > 8
        && value
            .get(..8)
            .is_some_and(|scheme| scheme.eq_ignore_ascii_case("https://"))
        && !value.contains(char::is_whitespace)
}

/// The first link in `text` to a known video call service.
fn meeting_link(text: &str) -> Option<String> {
    const HOSTS: [&str; 8] = [
        "meet.google.com",
        "zoom.us",
        "zoom.com",
        "teams.microsoft.com",
        "teams.live.com",
        "webex.com",
        "whereby.com",
        "meet.jit.si",
    ];
    let ends = |c: char| c.is_whitespace() || "<>\"')".contains(c);
    text.match_indices("https://").find_map(|(at, _)| {
        // The host first, which ends at a slash: reading each candidate's whole link would
        // take quadratic time on a text of "https://" over and over.
        let host: String = text[at + 8..]
            .chars()
            .take_while(|c| !ends(*c) && !"/?#".contains(*c))
            .collect::<String>()
            .to_ascii_lowercase();
        HOSTS
            .iter()
            .any(|h| host == *h || host.ends_with(&format!(".{h}")))
            .then(|| text[at..].chars().take_while(|c| !ends(*c)).collect())
    })
}

/// A phone number in `text`: a `tel:` link's, else one written with a country code
/// (`+1 929 555 0100`) or in groups (`(415) 885-9174`, `415.885.9174`). Runs of digits
/// split only by spaces (meeting IDs, PINs) and dates are not numbers to call.
fn phone(text: &str) -> Option<String> {
    let allowed = |c: char| c.is_ascii_digit() || "+-.() ".contains(c);
    let digits = |s: &str| s.chars().filter(char::is_ascii_digit).count();
    if let Some(at) = text.to_ascii_lowercase().find("tel:") {
        let number: String = text[at + 4..]
            .chars()
            .take_while(|c| allowed(*c) && *c != ' ')
            .collect();
        if (7..=15).contains(&digits(&number)) {
            return Some(number);
        }
    }
    let mut rest = text;
    while let Some(begin) = rest.find(|c: char| c == '+' || c == '(' || c.is_ascii_digit()) {
        let run = &rest[begin..];
        let len = run.find(|c: char| !allowed(c)).unwrap_or(run.len());
        // Up to the last digit (a closing bracket only after one).
        let found = run[..len].trim_end_matches(|c: char| !c.is_ascii_digit());
        let count = digits(found);
        let grouped = found.contains(['-', '.', '(']) && !found.contains("  ");
        if (found.starts_with('+') && (8..=15).contains(&count))
            || (grouped && (10..=11).contains(&count))
        {
            return Some(found.to_string());
        }
        rest = &run[len.max(1)..];
    }
    None
}

/// A DTSTART or DTEND: a day, a moment in UTC (`Z`), in a named zone (`TZID`), or floating
/// (the same clock time wherever one is, so here).
fn when(prop: &Line, zones: &[Zone]) -> Option<When> {
    let value = prop.value.trim();
    if prop
        .param("VALUE")
        .is_some_and(|v| v.eq_ignore_ascii_case("DATE"))
        || value.len() == 8
    {
        return NaiveDate::parse_from_str(value, "%Y%m%d")
            .ok()
            .map(When::Day);
    }
    if let Some(utc) = value.strip_suffix(['Z', 'z']) {
        let naive = NaiveDateTime::parse_from_str(utc, "%Y%m%dT%H%M%S").ok()?;
        return Some(When::At(
            Utc.from_utc_datetime(&naive).with_timezone(&Local),
        ));
    }
    let naive = NaiveDateTime::parse_from_str(value, "%Y%m%dT%H%M%S").ok()?;
    let here = || Local.from_local_datetime(&naive).earliest();
    let at = match prop.param("TZID") {
        None => here(),
        Some(tzid) => in_zone(naive, tzid, zones).or_else(here),
    };
    at.map(When::At)
}

/// `naive` on the clocks of zone `tzid`: by its IANA name, else by the file's own
/// description of it (Outlook names zones as Windows does, "Pacific Standard Time").
fn in_zone(naive: NaiveDateTime, tzid: &str, zones: &[Zone]) -> Option<DateTime<Local>> {
    let name = tzid.trim().trim_start_matches('/');
    if let Ok(zone) = jiff::tz::TimeZone::get(name) {
        let civil = jiff::civil::DateTime::new(
            i16::try_from(naive.year()).ok()?,
            i8::try_from(naive.month()).ok()?,
            i8::try_from(naive.day()).ok()?,
            i8::try_from(naive.hour()).ok()?,
            i8::try_from(naive.minute()).ok()?,
            i8::try_from(naive.second()).ok()?,
            0,
        )
        .ok()?;
        let seconds = zone.to_timestamp(civil).ok()?.as_second();
        return Local.timestamp_opt(seconds, 0).single();
    }
    let zone = zones.iter().find(|z| z.id == tzid)?;
    let offset = zone.offset_at(naive)?;
    offset
        .from_local_datetime(&naive)
        .earliest()
        .map(|at| at.with_timezone(&Local))
}

/// A VTIMEZONE: its standard and daylight times, each from when it starts (yearly, by
/// month and weekday, when it repeats).
#[derive(Debug)]
struct Zone {
    id: String,
    observances: Vec<Observance>,
}

#[derive(Debug)]
struct Observance {
    start: NaiveDateTime,
    offset: FixedOffset,
    /// `(month, nth weekday)`: "2SU" in March is (3, 2, Sun); -1 is the last.
    yearly: Option<(u32, i32, chrono::Weekday)>,
}

impl Zone {
    /// The offset of the observance that began most recently before `at`.
    fn offset_at(&self, at: NaiveDateTime) -> Option<FixedOffset> {
        self.observances
            .iter()
            .filter_map(|o| {
                let began = match o.yearly {
                    None => Some(o.start).filter(|s| *s <= at),
                    Some(rule) => [at.year(), at.year() - 1]
                        .into_iter()
                        .filter_map(|y| nth_weekday(y, rule).map(|d| d.and_time(o.start.time())))
                        .find(|d| *d <= at && *d >= o.start),
                }?;
                Some((began, o.offset))
            })
            .max_by_key(|(began, _)| *began)
            .map(|(_, offset)| offset)
    }
}

/// The nth (or, negative, nth from last) `weekday` of `month` in `year`.
fn nth_weekday(year: i32, (month, nth, weekday): (u32, i32, chrono::Weekday)) -> Option<NaiveDate> {
    let n = u8::try_from(nth.unsigned_abs()).ok()?;
    if nth > 0 {
        return NaiveDate::from_weekday_of_month_opt(year, month, weekday, n);
    }
    let mut day = NaiveDate::from_ymd_opt(year, month + 1, 1)
        .or_else(|| NaiveDate::from_ymd_opt(year + 1, 1, 1))?
        .pred_opt()?;
    while day.weekday() != weekday {
        day = day.pred_opt()?;
    }
    day.checked_sub_days(chrono::Days::new(7 * u64::from(n - 1)))
        .filter(|d| d.month() == month)
}

fn zones(lines: &[Line]) -> Vec<Zone> {
    let mut zones = Vec::new();
    let mut zone: Option<Zone> = None;
    let mut part: Option<Vec<&Line>> = None;
    for line in lines {
        let value = line.value.to_ascii_uppercase();
        match (line.name.as_str(), value.as_str()) {
            ("BEGIN", "VTIMEZONE") => {
                zone = Some(Zone {
                    id: String::new(),
                    observances: Vec::new(),
                })
            }
            ("END", "VTIMEZONE") => zones.extend(zone.take()),
            ("BEGIN", "STANDARD" | "DAYLIGHT") if zone.is_some() => part = Some(Vec::new()),
            ("END", "STANDARD" | "DAYLIGHT") => {
                if let (Some(props), Some(zone)) = (part.take(), &mut zone) {
                    zone.observances.extend(observance(&props));
                }
            }
            ("TZID", _) if part.is_none() => {
                if let Some(zone) = &mut zone {
                    zone.id = line.value.clone();
                }
            }
            _ => {
                if let Some(props) = &mut part {
                    props.push(line);
                }
            }
        }
    }
    zones
}

fn observance(props: &[&Line]) -> Option<Observance> {
    let get = |name: &str| {
        props
            .iter()
            .find(|p| p.name == name)
            .map(|p| p.value.trim())
    };
    let start = NaiveDateTime::parse_from_str(get("DTSTART")?, "%Y%m%dT%H%M%S").ok()?;
    let offset = utc_offset(get("TZOFFSETTO")?)?;
    let yearly = get("RRULE").and_then(|rule| {
        let part = |key: &str| {
            rule.split(';')
                .find_map(|p| {
                    p.split_once('=')
                        .filter(|(k, _)| k.eq_ignore_ascii_case(key))
                })
                .map(|(_, v)| v)
        };
        let month = part("BYMONTH")?
            .parse()
            .ok()
            .filter(|m| (1..=12).contains(m))?;
        let by_day = part("BYDAY")?;
        let (nth, day) = by_day.split_at_checked(by_day.len().checked_sub(2)?)?;
        let weekday = match day.to_ascii_uppercase().as_str() {
            "MO" => chrono::Weekday::Mon,
            "TU" => chrono::Weekday::Tue,
            "WE" => chrono::Weekday::Wed,
            "TH" => chrono::Weekday::Thu,
            "FR" => chrono::Weekday::Fri,
            "SA" => chrono::Weekday::Sat,
            "SU" => chrono::Weekday::Sun,
            _ => return None,
        };
        let nth = nth
            .trim_start_matches('+')
            .parse()
            .ok()
            .filter(|n: &i32| (1..=5).contains(&n.abs()))?;
        Some((month, nth, weekday))
    });
    Some(Observance {
        start,
        offset,
        yearly,
    })
}

/// "+0530", "-0500" or "-050000".
fn utc_offset(value: &str) -> Option<FixedOffset> {
    let (sign, digits) = match value.as_bytes().first()? {
        b'+' => (1, &value[1..]),
        b'-' => (-1, &value[1..]),
        _ => return None,
    };
    let field = |range: std::ops::Range<usize>| digits.get(range)?.parse::<i32>().ok();
    let seconds = field(0..2)? * 3600 + field(2..4)? * 60 + field(4..6).unwrap_or(0);
    FixedOffset::east_opt(sign * seconds)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn local(y: i32, mo: u32, d: u32, h: u32, mi: u32) -> When {
        When::At(
            Utc.with_ymd_and_hms(y, mo, d, h, mi, 0)
                .unwrap()
                .with_timezone(&Local),
        )
    }

    #[test]
    fn a_google_invitation_gives_its_title_time_place_and_call() {
        let ics = "BEGIN:VCALENDAR\r\nMETHOD:REQUEST\r\nBEGIN:VEVENT\r\n\
DTSTART:20261217T220000Z\r\nDTEND:20261217T230000Z\r\nUID:abc@google.com\r\n\
SUMMARY:Design crit\\, round 2\r\nLOCATION:Studio B\\, 4th floor\r\n\
DESCRIPTION:Join with Google Meet: https://meet.google.com/abc-defg-hij\\n\\nJoin by phone\\n\r\n \
(US) +1 929-555-0100 PIN: 123456789#\r\n\
X-GOOGLE-CONFERENCE:https://meet.google.com/abc-defg-hij\r\n\
BEGIN:VALARM\r\nACTION:DISPLAY\r\nDESCRIPTION:Reminder\r\nTRIGGER:-P0DT0H10M0S\r\nEND:VALARM\r\n\
END:VEVENT\r\nEND:VCALENDAR\r\n";
        let events = events(ics);
        assert_eq!(events.len(), 1);
        let e = &events[0];
        assert_eq!(e.title.as_deref(), Some("Design crit, round 2"));
        assert_eq!(e.location.as_deref(), Some("Studio B, 4th floor"));
        assert_eq!(e.start, local(2026, 12, 17, 22, 0));
        assert_eq!(e.end, Some(local(2026, 12, 17, 23, 0)));
        assert_eq!(
            e.link.as_deref(),
            Some("https://meet.google.com/abc-defg-hij")
        );
        assert_eq!(e.phone.as_deref(), Some("+1 929-555-0100"));
        assert!(!e.cancelled);
    }

    #[test]
    fn a_named_zone_is_turned_into_this_computer_s_time() {
        let ics = "BEGIN:VEVENT\nUID:1\nDTSTART;TZID=America/New_York:20260715T090000\nEND:VEVENT";
        // 9 AM in New York in July is 13:00 UTC (EDT).
        assert_eq!(events(ics)[0].start, local(2026, 7, 15, 13, 0));
    }

    #[test]
    fn an_outlook_zone_is_read_from_the_file_s_own_description() {
        let ics = "BEGIN:VCALENDAR\nBEGIN:VTIMEZONE\nTZID:Eastern Standard Time\n\
BEGIN:STANDARD\nDTSTART:16010101T020000\nTZOFFSETFROM:-0400\nTZOFFSETTO:-0500\n\
RRULE:FREQ=YEARLY;INTERVAL=1;BYDAY=1SU;BYMONTH=11\nEND:STANDARD\n\
BEGIN:DAYLIGHT\nDTSTART:16010101T020000\nTZOFFSETFROM:-0500\nTZOFFSETTO:-0400\n\
RRULE:FREQ=YEARLY;INTERVAL=1;BYDAY=2SU;BYMONTH=3\nEND:DAYLIGHT\nEND:VTIMEZONE\n\
BEGIN:VEVENT\nUID:a\nDTSTART;TZID=Eastern Standard Time:20260715T090000\n\
DTEND;TZID=Eastern Standard Time:20260715T100000\nEND:VEVENT\n\
BEGIN:VEVENT\nUID:b\nDTSTART;TZID=Eastern Standard Time:20261215T090000\nEND:VEVENT\n\
END:VCALENDAR";
        let events = events(ics);
        assert_eq!(events[0].start, local(2026, 7, 15, 13, 0));
        assert_eq!(events[0].end, Some(local(2026, 7, 15, 14, 0)));
        assert_eq!(events[1].start, local(2026, 12, 15, 14, 0));
    }

    #[test]
    fn an_all_day_event_ends_on_its_last_day() {
        let one = "BEGIN:VEVENT\nUID:1\nDTSTART;VALUE=DATE:20261224\nDTEND;VALUE=DATE:20261225\nEND:VEVENT";
        let e = &events(one)[0];
        assert_eq!(
            e.start,
            When::Day(NaiveDate::from_ymd_opt(2026, 12, 24).unwrap())
        );
        assert_eq!(e.end, None);
        let three = "BEGIN:VEVENT\nUID:1\nDTSTART:20261224\nDTEND:20261227\nEND:VEVENT";
        assert_eq!(
            events(three)[0].end,
            Some(When::Day(NaiveDate::from_ymd_opt(2026, 12, 26).unwrap()))
        );
    }

    #[test]
    fn a_cancellation_says_so() {
        let by_method = "METHOD:CANCEL\nBEGIN:VEVENT\nUID:1\nDTSTART:20261224T100000Z\nEND:VEVENT";
        assert!(events(by_method)[0].cancelled);
        let by_status =
            "BEGIN:VEVENT\nUID:1\nSTATUS:CANCELLED\nDTSTART:20261224T100000Z\nEND:VEVENT";
        assert!(events(by_status)[0].cancelled);
    }

    #[test]
    fn a_repeating_event_stands_for_its_changed_occurrences() {
        let ics = "BEGIN:VEVENT\nUID:w\nSUMMARY:Weekly\nDTSTART:20261201T100000Z\nRRULE:FREQ=WEEKLY\nEND:VEVENT\n\
BEGIN:VEVENT\nUID:w\nSUMMARY:Weekly (moved)\nRECURRENCE-ID:20261208T100000Z\nDTSTART:20261209T100000Z\nEND:VEVENT";
        let events = events(ics);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].title.as_deref(), Some("Weekly"));
    }

    #[test]
    fn a_link_for_a_place_is_the_join_link() {
        let ics = "BEGIN:VEVENT\nUID:1\nDTSTART:20261224T100000Z\nLOCATION:https://zoom.us/j/123\nEND:VEVENT";
        let e = &events(ics)[0];
        assert_eq!(e.location, None);
        assert_eq!(e.link.as_deref(), Some("https://zoom.us/j/123"));
        let teams = "BEGIN:VEVENT\nUID:1\nDTSTART:20261224T100000Z\nDESCRIPTION:See https://example.com/agenda \
and join at https://teams.microsoft.com/l/meetup-join/xyz\nEND:VEVENT";
        assert_eq!(
            events(teams)[0].link.as_deref(),
            Some("https://teams.microsoft.com/l/meetup-join/xyz")
        );
        let plain =
            "BEGIN:VEVENT\nUID:1\nDTSTART:20261224T100000Z\nURL:http://example.com\nEND:VEVENT";
        assert_eq!(events(plain)[0].link, None);
    }

    #[test]
    fn phone_numbers_are_told_from_ids_and_dates() {
        assert_eq!(
            phone("Call (415) 885-9174 to confirm").as_deref(),
            Some("(415) 885-9174")
        );
        assert_eq!(phone("415.885.9174").as_deref(), Some("415.885.9174"));
        assert_eq!(
            phone("Dial +44 20 7946 0958").as_deref(),
            Some("+44 20 7946 0958")
        );
        assert_eq!(
            phone("tel:+1-929-555-0100,,123#").as_deref(),
            Some("+1-929-555-0100")
        );
        assert_eq!(phone("Meeting ID: 812 3456 7890"), None);
        assert_eq!(phone("On 2026-12-17 from 10-11"), None);
        assert_eq!(phone("Room 4"), None);
    }

    #[test]
    fn text_in_any_script_is_read_without_a_panic() {
        // A link check on the first eight bytes would cut 東京 in half.
        let ics = "BEGIN:VEVENT\nUID:1\nDTSTART:20261224T100000Z\nLOCATION:東京駅前の会議室\n\
URL:日本語のURLです\nEND:VEVENT";
        let e = &events(ics)[0];
        assert_eq!(e.location.as_deref(), Some("東京駅前の会議室"));
        assert_eq!(e.link, None);
    }

    #[test]
    fn a_broken_zone_rule_is_ignored_without_a_panic() {
        for rule in [
            "FREQ=YEARLY;BYDAY=0SU;BYMONTH=3",
            "FREQ=YEARLY;BYDAY=-0SU;BYMONTH=3",
            "FREQ=YEARLY;BYDAY=1SU;BYMONTH=4294967295",
            "FREQ=YEARLY;BYDAY=1SU;BYMONTH=13",
            "FREQ=YEARLY;BYDAY=2日;BYMONTH=3",
            "FREQ=YEARLY;BYDAY=-99SU;BYMONTH=3",
        ] {
            let ics = format!(
                "BEGIN:VTIMEZONE\nTZID:Odd\nBEGIN:DAYLIGHT\nDTSTART:16010101T020000\n\
TZOFFSETTO:-0400\nRRULE:{rule}\nEND:DAYLIGHT\nEND:VTIMEZONE\n\
BEGIN:VEVENT\nUID:1\nDTSTART;TZID=Odd:20260715T090000\nEND:VEVENT"
            );
            assert_eq!(events(&ics).len(), 1, "{rule}");
        }
    }

    #[test]
    fn a_huge_or_crowded_file_is_bounded() {
        let one = "BEGIN:VEVENT\nUID:x\nDTSTART:20261224T100000Z\nEND:VEVENT\n";
        let crowded: String = (0..MOST_EVENTS * 3)
            .map(|i| one.replace("UID:x", &format!("UID:{i}")))
            .collect();
        assert_eq!(events(&crowded).len(), MOST_EVENTS);
        let huge = one.repeat(MOST_BYTES / one.len() + 1);
        assert!(events(&huge).is_empty());
        // Link after link with no host to call: read in linear time.
        let links = format!("DESCRIPTION:{}", "https://".repeat(100_000));
        assert_eq!(meeting_link(&links), None);
        assert_eq!(
            meeting_link("see https://example.com/?u=https://zoom.us/j/1 now").as_deref(),
            Some("https://zoom.us/j/1")
        );
    }

    #[test]
    fn not_an_invitation_has_no_events() {
        assert!(events("").is_empty());
        assert!(events("hello: world").is_empty());
        assert!(events("BEGIN:VEVENT\nSUMMARY:No start\nEND:VEVENT").is_empty());
    }
}
