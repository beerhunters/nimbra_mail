//! Apple Contacts, as the app reads them with the Contacts framework and hands them over:
//! the engine never asks the system itself, and none of it touches the network. Used for
//! address suggestions in the composer (`contacts::rank_with`), the people a search offers
//! (`contacts::people`), the `apple` source of sender pictures (`avatars`), on mail that
//! did not fail DMARC, and the photo on the user's own card as their account's picture
//! (`accounts::shown_photo`).
//!
//! The app hands it over only while the user has Apple Contacts on in Settings, and calls
//! `SystemBook::clear` when they turn it off, when access is taken away, on Settings ›
//! Privacy › Clear and when they sign out of their last account.
//!
//! The whole set is handed over each time it is read (`SystemBook::set`), which takes the
//! place of the last one at once. It is kept in a shared encrypted store (`STORE`), so it
//! works at launch before the app has read Contacts again: one record with every contact
//! (`BOOK`), and one per thumbnail named by its hash, so an unchanged thumbnail is not
//! written again and cards with the same photo share it. The book is written after the
//! thumbnails it names and before the ones it no longer names go, so a hand-over cut short
//! leaves the last one whole.
//!
//! Bounded: at most `MAX_CONTACTS` contacts, `MAX_EMAILS` addresses each, and thumbnails
//! that are PNG or JPEG of a size that can be read, at most `MAX_THUMBNAIL` each and
//! `MAX_THUMBNAILS_BYTES` together. Nothing here logs.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError, RwLock};

use anyhow::Result;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::mail::Person;
use crate::rich::ImageKind;
use crate::store::Store;

/// The shared store the system's contacts are kept in (`Store::open_shared`).
pub const STORE: &str = "applecontacts";
/// The store record of every contact.
const BOOK: &str = "book";
/// The store records of the thumbnails, by hash.
const THUMBNAIL_PREFIX: &str = "th-";

/// The most contacts kept.
pub const MAX_CONTACTS: usize = 50_000;
/// The most addresses kept for a contact.
pub const MAX_EMAILS: usize = 10;
/// The longest identifier kept.
const MAX_ID: usize = 256;
/// A name, nickname or organisation longer than this is cut.
const MAX_TEXT: usize = 200;
/// A label longer than this is cut.
const MAX_LABEL: usize = 40;
/// The largest thumbnail kept.
pub const MAX_THUMBNAIL: usize = 128 * 1024;
/// The most the thumbnails kept take together.
pub const MAX_THUMBNAILS_BYTES: usize = 64 * 1024 * 1024;

/// A contact as the app reads it from the system (`CNContact`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SystemContact {
    /// The system's identifier for the contact.
    pub identifier: String,
    /// Their name as the system formats it (`CNContactFormatter`); may be empty.
    pub name: String,
    pub given: String,
    pub family: String,
    pub nickname: String,
    pub organization: String,
    /// The card's addresses in its order, with their labels.
    pub emails: Vec<Email>,
    /// The card's thumbnail (`thumbnailImageData`).
    pub thumbnail: Option<Vec<u8>>,
    /// The user's own card ("My Card").
    pub is_me: bool,
}

/// An address on a card, with its label as the app shows it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Email {
    pub address: String,
    #[serde(default)]
    pub label: String,
}

/// A contact found for what is typed: one of their addresses, how well it matched, and
/// the organisation to show with them.
#[derive(Clone, Debug, PartialEq)]
pub struct Match {
    pub person: Person,
    pub organization: String,
    pub score: f64,
}

/// What a hand-over kept.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Taken {
    /// The contacts kept now.
    pub contacts: u32,
    /// Contacts left out: without an address to write to or a usable identifier, an
    /// identifier given before, or past `MAX_CONTACTS`.
    pub left_out: u32,
    /// Thumbnails left out: too large, not a PNG or JPEG of a size that can be read and
    /// is worth showing, or past `MAX_THUMBNAILS_BYTES`.
    pub thumbnails_left_out: u32,
    /// Whether the contacts kept changed.
    pub changed: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Entry {
    #[serde(rename = "c")]
    contact: Contact,
    /// The thumbnail's record.
    #[serde(rename = "t", default, skip_serializing_if = "Option::is_none")]
    thumbnail: Option<String>,
    /// The user's own card.
    #[serde(rename = "m", default, skip_serializing_if = "is_false")]
    me: bool,
}

fn is_false(value: &bool) -> bool {
    !value
}

/// A contact as it is kept: names on one line, addresses lowercase with the domain in
/// ASCII, each once.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Contact {
    id: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    given: String,
    #[serde(default)]
    family: String,
    #[serde(default)]
    nickname: String,
    #[serde(default)]
    organization: String,
    #[serde(default)]
    emails: Vec<Email>,
}

impl Contact {
    /// The contact made fit to keep: names on one line and cut, addresses checked, made
    /// lowercase and each kept once (at most `MAX_EMAILS`). `None` without a usable id or
    /// an address to write to.
    fn tidy(mut self) -> Option<Contact> {
        if self.id.is_empty() || self.id.len() > MAX_ID || self.id.chars().any(char::is_control) {
            return None;
        }
        for text in [
            &mut self.name,
            &mut self.given,
            &mut self.family,
            &mut self.nickname,
            &mut self.organization,
        ] {
            *text = text_of(text);
        }
        if self.name.is_empty() {
            self.name = text_of(&format!("{} {}", self.given, self.family));
        }
        let mut emails: Vec<Email> = Vec::with_capacity(self.emails.len().min(MAX_EMAILS));
        for email in self.emails {
            let Some(address) = address_of(&email.address) else {
                continue;
            };
            if emails.len() < MAX_EMAILS && !emails.iter().any(|e| e.address == address) {
                emails.push(Email {
                    address,
                    label: text_of(&email.label).chars().take(MAX_LABEL).collect(),
                });
            }
        }
        self.emails = emails;
        (!self.emails.is_empty()).then_some(self)
    }

    /// The name to show: theirs, else their nickname.
    fn shown_name(&self) -> &str {
        if self.name.is_empty() {
            &self.nickname
        } else {
            &self.name
        }
    }

    /// How well the contact matches what is typed (`words`, lowercase, at least one), for
    /// each of its addresses that matches: by the whole name or nickname (3), every word
    /// starting a word of the name or nickname (2) or of those and the organisation (1),
    /// or the start of the address (3) or its domain (0.5). Addresses after the first
    /// count for a little less.
    fn scores(&self, query: &str, words: &[&str]) -> Vec<(usize, f64)> {
        let lower = |text: &str| text.to_lowercase();
        let name = lower(&self.name);
        let nickname = lower(&self.nickname);
        let organization = lower(&self.organization);
        let mut name_words: Vec<String> = name.split_whitespace().map(String::from).collect();
        for part in [&self.given, &self.family] {
            name_words.extend(lower(part).split_whitespace().map(String::from));
        }
        let all_in = |pool: &[&str]| {
            words
                .iter()
                .all(|word| pool.iter().any(|candidate| candidate.starts_with(word)))
        };
        let name_pool: Vec<&str> = name_words.iter().map(String::as_str).collect();
        let nick_pool: Vec<&str> = nickname.split_whitespace().collect();
        let org_pool: Vec<&str> = organization.split_whitespace().collect();
        let mut everything = name_pool.clone();
        everything.extend(&nick_pool);
        everything.extend(&org_pool);
        let whole =
            if name.starts_with(query) || (!nickname.is_empty() && nickname.starts_with(query)) {
                3.0
            } else if all_in(&name_pool) || all_in(&nick_pool) {
                2.0
            } else if all_in(&everything) {
                1.0
            } else {
                0.0
            };
        self.emails
            .iter()
            .enumerate()
            .map(|(at, email)| {
                let address = if words.len() == 1 && email.address.starts_with(query) {
                    3.0
                } else if words.len() == 1
                    && email
                        .address
                        .split_once('@')
                        .is_some_and(|(_, domain)| domain.starts_with(query))
                {
                    0.5
                } else {
                    0.0
                };
                let place = if at == 0 { 1.0 } else { 0.9 };
                (at, f64::max(whole, address) * place)
            })
            .filter(|(_, score)| *score > 0.0)
            .collect()
    }
}

/// An address as it is kept: trimmed, without `mailto:`, lowercase, the domain in ASCII.
/// `None` when it is not one to write to.
fn address_of(value: &str) -> Option<String> {
    let value = value.trim().trim_start_matches("mailto:");
    let (local, domain) = value.rsplit_once('@')?;
    let domain = crate::mail::ascii_domain(domain)?;
    let address = format!("{}@{domain}", local.trim().to_ascii_lowercase());
    crate::mail::is_address(&address).then_some(address)
}

/// One line, without control characters or runs of spaces, cut to `MAX_TEXT`.
fn text_of(value: &str) -> String {
    value
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(MAX_TEXT)
        .collect()
}

#[derive(Default, Serialize, Deserialize)]
struct Kept {
    #[serde(default)]
    entries: Vec<Entry>,
}

/// The contacts in memory, with the first entry for each address and the first with a
/// thumbnail.
#[derive(Default)]
struct Loaded {
    kept: Kept,
    named: HashMap<String, usize>,
    pictured: HashMap<String, usize>,
}

impl Loaded {
    fn new(kept: Kept) -> Loaded {
        let mut named = HashMap::new();
        let mut pictured = HashMap::new();
        for (at, entry) in kept.entries.iter().enumerate() {
            for email in &entry.contact.emails {
                named.entry(email.address.clone()).or_insert(at);
                if entry.thumbnail.is_some() {
                    pictured.entry(email.address.clone()).or_insert(at);
                }
            }
        }
        Loaded {
            kept,
            named,
            pictured,
        }
    }
}

/// The system's contacts, as last handed over.
pub struct SystemBook {
    store: Arc<Store>,
    loaded: RwLock<Loaded>,
    /// Held while the store is written, so hand-overs and clearing take turns.
    writing: Mutex<()>,
    /// Bumped by `clear`, so a hand-over begun before it keeps nothing.
    generation: AtomicU64,
}

impl SystemBook {
    /// The contacts `store` keeps. Blocking (disk).
    pub fn open(store: Arc<Store>) -> SystemBook {
        let kept: Kept = store.load(BOOK).unwrap_or_default();
        SystemBook {
            store,
            loaded: RwLock::new(Loaded::new(kept)),
            writing: Mutex::new(()),
            generation: AtomicU64::new(0),
        }
    }

    /// The contacts kept in the app-wide store (`STORE`). Blocking (disk and keychain).
    pub fn open_shared() -> Result<SystemBook> {
        Ok(SystemBook::open(Arc::new(Store::open_shared(STORE)?)))
    }

    /// How many contacts are kept. Memory only.
    pub fn count(&self) -> usize {
        self.read().kept.entries.len()
    }

    /// Takes `contacts` in place of those kept, all at once: each made fit to keep (names
    /// on one line and cut, addresses checked and made lowercase), the first `MAX_CONTACTS`
    /// with an address, each identifier once. Writes nothing when nothing changed.
    /// Blocking (disk).
    pub fn set(&self, contacts: Vec<SystemContact>) -> Result<Taken> {
        let generation = self.generation.load(Ordering::SeqCst);
        let (entries, thumbnails, mut taken) = tidy_all(contacts);
        let _writing = self.writing.lock().unwrap_or_else(PoisonError::into_inner);
        if self.generation.load(Ordering::SeqCst) != generation {
            return Ok(Taken {
                contacts: 0,
                ..taken
            });
        }
        if self.read().kept.entries == entries {
            return Ok(taken);
        }
        let existing = self.store.names(THUMBNAIL_PREFIX);
        let present: HashSet<&str> = existing.iter().map(String::as_str).collect();
        for (name, bytes) in &thumbnails {
            if !present.contains(name.as_str()) {
                self.store.save(name, &STANDARD.encode(bytes))?;
            }
        }
        let loaded = Loaded::new(Kept { entries });
        self.store.save(BOOK, &loaded.kept)?;
        *self.loaded.write().unwrap_or_else(PoisonError::into_inner) = loaded;
        let wanted: HashSet<&str> = thumbnails.iter().map(|(name, _)| name.as_str()).collect();
        for name in &existing {
            if !wanted.contains(name.as_str()) {
                self.store.remove(name);
            }
        }
        taken.changed = true;
        Ok(taken)
    }

    /// Forgets every contact and thumbnail (the user took access to Contacts away, or
    /// cleared what is kept). A hand-over begun before keeps nothing. Blocking (disk).
    pub fn clear(&self) {
        self.generation.fetch_add(1, Ordering::SeqCst);
        let _writing = self.writing.lock().unwrap_or_else(PoisonError::into_inner);
        *self.loaded.write().unwrap_or_else(PoisonError::into_inner) = Loaded::default();
        self.store.remove(BOOK);
        for name in self.store.names(THUMBNAIL_PREFIX) {
            self.store.remove(&name);
        }
    }

    /// The contacts that match what is typed, best first, at most `limit`: by a word of
    /// their name, their nickname or organisation, or the start of an address. Memory only.
    pub fn matches(&self, query: &str, limit: usize) -> Vec<Match> {
        let query = query.trim().to_lowercase();
        let words: Vec<&str> = query.split_whitespace().collect();
        if words.is_empty() || limit == 0 {
            return Vec::new();
        }
        let loaded = self.read();
        let mut found: Vec<Match> = Vec::new();
        for entry in &loaded.kept.entries {
            let contact = &entry.contact;
            for (at, score) in contact.scores(&query, &words) {
                found.push(Match {
                    person: Person {
                        name: contact.shown_name().to_string(),
                        address: contact.emails[at].address.clone(),
                    },
                    organization: contact.organization.clone(),
                    score,
                });
            }
        }
        found.sort_by(|a, b| {
            b.score
                .total_cmp(&a.score)
                .then_with(|| a.person.address.cmp(&b.person.address))
        });
        found.truncate(limit);
        found
    }

    /// The name the first contact with `address` has. Memory only.
    pub fn name_of(&self, address: &str) -> Option<String> {
        let address = address_of(address)?;
        let loaded = self.read();
        let at = *loaded.named.get(&address)?;
        let name = loaded.kept.entries[at].contact.shown_name();
        (!name.is_empty()).then(|| name.to_string())
    }

    /// The thumbnail of the first contact with `address` that has one. Blocking (disk).
    pub fn photo_of(&self, address: &str) -> Option<Vec<u8>> {
        let address = address_of(address)?;
        let name = {
            let loaded = self.read();
            let at = *loaded.pictured.get(&address)?;
            loaded.kept.entries[at].thumbnail.clone()?
        };
        self.thumbnail(&name)
    }

    /// The thumbnail of the user's own card, when the card lists one of `addresses` (an
    /// account's). Blocking (disk).
    pub fn my_photo(&self, addresses: &[String]) -> Option<Vec<u8>> {
        let addresses: Vec<String> = addresses.iter().filter_map(|a| address_of(a)).collect();
        let name = {
            let loaded = self.read();
            loaded.kept.entries.iter().find_map(|entry| {
                let mine = entry.me
                    && entry
                        .contact
                        .emails
                        .iter()
                        .any(|e| addresses.contains(&e.address));
                if mine { entry.thumbnail.clone() } else { None }
            })?
        };
        self.thumbnail(&name)
    }

    fn thumbnail(&self, name: &str) -> Option<Vec<u8>> {
        let text: String = self.store.load(name)?;
        STANDARD.decode(text).ok()
    }

    fn read(&self) -> std::sync::RwLockReadGuard<'_, Loaded> {
        self.loaded.read().unwrap_or_else(PoisonError::into_inner)
    }
}

impl crate::avatars::ContactPhotos for SystemBook {
    fn photo(&self, address: &str) -> Option<Vec<u8>> {
        self.photo_of(address)
    }
}

/// Thumbnails to keep, each once, by record name.
type Thumbnails = Vec<(String, Vec<u8>)>;

/// The contacts made fit to keep, the thumbnails they name, and what was left out.
fn tidy_all(contacts: Vec<SystemContact>) -> (Vec<Entry>, Thumbnails, Taken) {
    let mut taken = Taken::default();
    let mut entries: Vec<Entry> = Vec::with_capacity(contacts.len().min(MAX_CONTACTS));
    let mut identifiers: HashSet<String> = HashSet::with_capacity(entries.capacity());
    let mut thumbnails: Thumbnails = Vec::new();
    let mut named: HashSet<String> = HashSet::new();
    let mut thumbnail_bytes = 0usize;
    for given in contacts {
        if entries.len() >= MAX_CONTACTS {
            taken.left_out += 1;
            continue;
        }
        let SystemContact {
            identifier,
            name,
            given,
            family,
            nickname,
            organization,
            emails,
            thumbnail,
            is_me,
        } = given;
        let tidy = Contact {
            id: identifier,
            name,
            given,
            family,
            nickname,
            organization,
            emails,
        }
        .tidy();
        let Some(contact) = tidy.filter(|c| !identifiers.contains(&c.id)) else {
            taken.left_out += 1;
            continue;
        };
        identifiers.insert(contact.id.clone());
        let thumbnail = thumbnail.and_then(|bytes| {
            let name = thumbnail_name(&bytes);
            match name {
                Some(name) if named.contains(&name) => Some(name),
                Some(name) if thumbnail_bytes + bytes.len() <= MAX_THUMBNAILS_BYTES => {
                    thumbnail_bytes += bytes.len();
                    named.insert(name.clone());
                    thumbnails.push((name.clone(), bytes));
                    Some(name)
                }
                _ => {
                    taken.thumbnails_left_out += 1;
                    None
                }
            }
        });
        entries.push(Entry {
            contact,
            thumbnail,
            me: is_me,
        });
    }
    taken.contacts = u32::try_from(entries.len()).unwrap_or(u32::MAX);
    (entries, thumbnails, taken)
}

/// The record a thumbnail is kept under, or `None` when it is not one to keep.
fn thumbnail_name(bytes: &[u8]) -> Option<String> {
    if bytes.len() > MAX_THUMBNAIL
        || !matches!(
            crate::avatars::showable(bytes),
            Some(ImageKind::Png | ImageKind::Jpeg)
        )
    {
        return None;
    }
    let digest = Sha256::digest(bytes);
    let hex: String = digest[..16].iter().map(|b| format!("{b:02x}")).collect();
    Some(format!("{THUMBNAIL_PREFIX}{hex}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    /// A PNG's signature and header, `side` pixels square, with `extra` bytes after: enough
    /// for its size to be read, and different for each `extra`.
    fn png(side: u32, extra: usize) -> Vec<u8> {
        let mut bytes = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        bytes.extend_from_slice(&side.to_be_bytes());
        bytes.extend_from_slice(&side.to_be_bytes());
        bytes.extend_from_slice(&[8, 6, 0, 0, 0, 0, 0, 0, 0]);
        bytes.extend((0..extra).map(|n| (n % 251) as u8));
        bytes
    }

    /// A JPEG's start and frame header, `side` pixels square.
    fn jpeg(side: u16) -> Vec<u8> {
        let mut bytes = vec![0xff, 0xd8, 0xff, 0xc0, 0x00, 0x11, 0x08];
        bytes.extend_from_slice(&side.to_be_bytes());
        bytes.extend_from_slice(&side.to_be_bytes());
        bytes.extend_from_slice(&[3, 1, 0x22, 0, 2, 0x11, 1, 3, 0x11, 1, 0xff, 0xd9]);
        bytes
    }

    fn contact(identifier: &str, name: &str, emails: &[&str]) -> SystemContact {
        SystemContact {
            identifier: identifier.into(),
            name: name.into(),
            emails: emails
                .iter()
                .map(|address| Email {
                    address: address.to_string(),
                    label: "work".into(),
                })
                .collect(),
            ..SystemContact::default()
        }
    }

    fn with_thumbnail(mut contact: SystemContact, bytes: Vec<u8>) -> SystemContact {
        contact.thumbnail = Some(bytes);
        contact
    }

    fn book() -> SystemBook {
        SystemBook::open(Arc::new(Store::temp()))
    }

    fn found(book: &SystemBook, query: &str) -> Vec<(String, String)> {
        book.matches(query, 10)
            .into_iter()
            .map(|m| (m.person.name, m.person.address))
            .collect()
    }

    #[test]
    fn a_hand_over_takes_the_place_of_the_last_one_whole_and_is_there_at_the_next_launch() {
        let store = Arc::new(Store::temp());
        let book = SystemBook::open(store.clone());
        let taken = book
            .set(vec![
                with_thumbnail(contact("1", "Ada Byron", &["ada@one.example"]), png(64, 1)),
                with_thumbnail(contact("2", "Old Friend", &["old@one.example"]), png(64, 2)),
            ])
            .unwrap();
        assert_eq!((taken.contacts, taken.changed), (2, true));
        assert_eq!(store.names(THUMBNAIL_PREFIX).len(), 2);
        let taken = book
            .set(vec![
                with_thumbnail(
                    contact("1", "Ada Lovelace", &["ada@one.example"]),
                    png(64, 1),
                ),
                contact("3", "New Person", &["new@two.example"]),
            ])
            .unwrap();
        assert_eq!((taken.contacts, taken.changed), (2, true));
        assert!(found(&book, "old").is_empty());
        assert_eq!(
            found(&book, "ada"),
            [("Ada Lovelace".to_string(), "ada@one.example".to_string())]
        );
        assert_eq!(
            store.names(THUMBNAIL_PREFIX).len(),
            1,
            "the thumbnail no card names goes"
        );
        assert_eq!(book.photo_of("old@one.example"), None);

        let reopened = SystemBook::open(store.clone());
        assert_eq!(reopened.count(), 2);
        assert_eq!(
            reopened.name_of("ADA@one.example").as_deref(),
            Some("Ada Lovelace")
        );
        assert_eq!(reopened.photo_of("ada@one.example"), Some(png(64, 1)));
        assert!(
            !reopened
                .set(vec![
                    with_thumbnail(
                        contact("1", "Ada Lovelace", &["ada@one.example"]),
                        png(64, 1)
                    ),
                    contact("3", "New Person", &["new@two.example"]),
                ])
                .unwrap()
                .changed
        );
    }

    #[test]
    fn contacts_are_tidied_and_capped_and_those_without_an_address_or_identifier_left_out() {
        let book = book();
        let mut long = contact("long", &format!("  Very\n{}  ", "Long".repeat(100)), &[]);
        long.emails = (0..15)
            .map(|n| Email {
                address: format!(" Many{n}@Long.Example "),
                label: "x".repeat(100),
            })
            .collect();
        let mut unnamed = contact("unnamed", "", &["kim@names.example"]);
        unnamed.given = " Kim ".into();
        unnamed.family = "Lee".into();
        let taken = book
            .set(vec![
                long,
                unnamed,
                contact("unnamed", "Again", &["again@names.example"]),
                contact("", "No Id", &["noid@names.example"]),
                contact("bad\u{0}id", "Bad Id", &["badid@names.example"]),
                contact("none", "No Address", &["not an address"]),
            ])
            .unwrap();
        assert_eq!((taken.contacts, taken.left_out), (2, 4));
        let loaded = book.read();
        let long = &loaded.kept.entries[0].contact;
        assert_eq!(long.name.chars().count(), 200);
        assert!(long.name.starts_with("Very Long"));
        assert_eq!(long.emails.len(), MAX_EMAILS);
        assert_eq!(long.emails[0].address, "many0@long.example");
        assert_eq!(long.emails[0].label.chars().count(), 40);
        assert_eq!(loaded.kept.entries[1].contact.name, "Kim Lee");
    }

    #[test]
    fn only_png_and_jpeg_thumbnails_of_a_readable_size_within_the_caps_are_kept() {
        let book = book();
        let gif = b"GIF89a\x40\x00\x40\x00\x00\x00\x00".to_vec();
        let taken = book
            .set(vec![
                with_thumbnail(contact("png", "P", &["p@pics.example"]), png(64, 0)),
                with_thumbnail(contact("jpeg", "J", &["j@pics.example"]), jpeg(64)),
                with_thumbnail(contact("same", "S", &["s@pics.example"]), png(64, 0)),
                with_thumbnail(contact("gif", "G", &["g@pics.example"]), gif),
                with_thumbnail(
                    contact("junk", "X", &["x@pics.example"]),
                    b"<svg/>".to_vec(),
                ),
                with_thumbnail(contact("tiny", "T", &["t@pics.example"]), png(8, 0)),
                with_thumbnail(
                    contact("cut", "C", &["c@pics.example"]),
                    b"\x89PNG\r\n\x1a\n".to_vec(),
                ),
                with_thumbnail(
                    contact("big", "B", &["b@pics.example"]),
                    png(64, MAX_THUMBNAIL),
                ),
            ])
            .unwrap();
        assert_eq!((taken.contacts, taken.thumbnails_left_out), (8, 5));
        assert_eq!(book.photo_of("j@pics.example"), Some(jpeg(64)));
        assert_eq!(book.photo_of("s@pics.example"), Some(png(64, 0)));
        for refused in ["g", "x", "t", "c", "b"] {
            assert_eq!(book.photo_of(&format!("{refused}@pics.example")), None);
        }
        assert_eq!(
            book.store.names(THUMBNAIL_PREFIX).len(),
            2,
            "one per picture"
        );
    }

    #[test]
    fn thumbnails_past_what_they_may_take_together_are_left_out() {
        let book = book();
        let each = MAX_THUMBNAIL - 64;
        let fit = MAX_THUMBNAILS_BYTES / (each + 33);
        let contacts: Vec<SystemContact> = (0..fit + 3)
            .map(|n| {
                with_thumbnail(
                    contact(&n.to_string(), "", &[&format!("p{n}@many.example")]),
                    png(64, each - 33 + n % 7),
                )
            })
            .collect();
        let mut contacts = contacts;
        for (n, contact) in contacts.iter_mut().enumerate() {
            // Each one different.
            if let Some(bytes) = contact.thumbnail.as_mut() {
                bytes.extend_from_slice(&(n as u64).to_be_bytes());
            }
        }
        let taken = book.set(contacts).unwrap();
        assert_eq!(taken.contacts as usize, fit + 3);
        assert!(taken.thumbnails_left_out >= 3);
        let kept: usize = book
            .store
            .names(THUMBNAIL_PREFIX)
            .iter()
            .filter_map(|name| book.thumbnail(name))
            .map(|bytes| bytes.len())
            .sum();
        assert!(kept <= MAX_THUMBNAILS_BYTES);
    }

    #[test]
    fn the_users_own_card_gives_their_photo_for_an_address_on_it_only() {
        let book = book();
        let mut me = with_thumbnail(
            contact("me", "Me", &["me@home.example", "me@work.example"]),
            png(128, 9),
        );
        me.is_me = true;
        book.set(vec![
            with_thumbnail(
                contact("other", "Not Me", &["other@home.example"]),
                png(64, 1),
            ),
            me,
        ])
        .unwrap();
        assert_eq!(
            book.my_photo(&["ME@work.example".to_string()]),
            Some(png(128, 9))
        );
        assert_eq!(book.my_photo(&["other@home.example".to_string()]), None);
        assert_eq!(book.my_photo(&[]), None);
    }

    #[test]
    fn clearing_forgets_every_contact_and_thumbnail() {
        let store = Arc::new(Store::temp());
        let book = SystemBook::open(store.clone());
        let mut me = with_thumbnail(contact("me", "Pic", &["pic@gone.example"]), png(64, 3));
        me.is_me = true;
        book.set(vec![me, contact("1", "Gone Soon", &["gone@gone.example"])])
            .unwrap();
        book.clear();
        assert_eq!(book.count(), 0);
        assert!(found(&book, "gone").is_empty());
        assert_eq!(book.photo_of("pic@gone.example"), None);
        assert_eq!(book.my_photo(&["pic@gone.example".to_string()]), None);
        assert!(store.names("").is_empty());
        assert_eq!(SystemBook::open(store).count(), 0);
    }

    #[test]
    fn fifty_thousand_contacts_are_handed_over_and_read_back_quickly() {
        let contacts: Vec<SystemContact> = (0..MAX_CONTACTS + 10)
            .map(|n| {
                let mut contact = contact(
                    &format!("{n:08X}-0000-4000-8000-000000000000:ABPerson"),
                    &format!("Person {n} Example"),
                    &[
                        &format!("person{n}@work.example.com"),
                        &format!("p.{n}@home.example.org"),
                    ],
                );
                contact.given = format!("Person {n}");
                contact.family = "Example".into();
                contact.organization = format!("Company {}", n % 500);
                if n % 10 == 0 {
                    let mut bytes = jpeg(96);
                    bytes.extend_from_slice(&(n as u64).to_be_bytes());
                    bytes.resize(4096, 0);
                    contact.thumbnail = Some(bytes);
                }
                contact
            })
            .collect();
        let store = Arc::new(Store::temp());
        let book = SystemBook::open(store.clone());
        let started = Instant::now();
        let taken = book.set(contacts.clone()).unwrap();
        let first = started.elapsed();
        assert_eq!(
            (taken.contacts as usize, taken.left_out),
            (MAX_CONTACTS, 10)
        );

        let started = Instant::now();
        assert!(!book.set(contacts.clone()).unwrap().changed);
        let unchanged = started.elapsed();

        let mut changed = contacts;
        changed[7].name = "Renamed".into();
        let started = Instant::now();
        assert!(book.set(changed).unwrap().changed);
        let again = started.elapsed();

        let started = Instant::now();
        let reopened = SystemBook::open(store);
        let load = started.elapsed();
        assert_eq!(reopened.count(), MAX_CONTACTS);

        let started = Instant::now();
        let hits = reopened.matches("person4999@", 20);
        let search = started.elapsed();
        assert_eq!(hits[0].person.address, "person4999@work.example.com");
        eprintln!(
            "50k: first set {first:?}, unchanged {unchanged:?}, changed {again:?}, load {load:?}, search {search:?}"
        );
        let bound = if cfg!(debug_assertions) {
            Duration::from_secs(30)
        } else {
            Duration::from_secs(5)
        };
        assert!(first + load < bound, "{first:?} + {load:?}");
    }
}
