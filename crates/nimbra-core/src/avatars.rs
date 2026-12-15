//! Sender pictures: a face or logo for whoever a message is from, in place of their
//! initials. Each source is asked in the order the user chose (`Settings::avatar_sources`)
//! and the first picture found is shown:
//!
//! - `Apple`: the thumbnail of the card with the address in Apple Contacts, which the app
//!   hands over only while the user has them on (`system_contacts`), handed in by the
//!   caller (`ContactPhotos`). Read from there each time, never kept in this store.
//! - `Business`: the BIMI logo of the sender's domain (`bimi`), only when the message passed
//!   DMARC for it (`Authenticity::Pass`).
//! - `Gravatar`: the picture the person keeps at Gravatar for their address. Gravatar is
//!   sent a SHA-256 hash of the address (easy to reverse for an address someone already
//!   knows or guesses) and the reader's IP address, so it learns who writes to whom.
//! - `Website`: the icon of the sender's organisation's site, for a company domain (never a
//!   personal mail provider's, whose icon says nothing about the person).
//! - `Google`: the same icon as Google's favicon service keeps it, for sites that refuse or
//!   are too slow for an app asking itself. Google learns the sender's domain and the
//!   reader's IP address, so it learns who gets mail from whom.
//!
//! `Apple` and `Business` are on for a new user (`Source::on_by_default`; `Apple` gives
//! nothing until the user turns Apple Contacts on): the others tell a third party about
//! the mail, so they wait until the user turns them on.
//!
//! Each source says how far the sender must be vouched for (`Source::needs_pass`): a brand
//! logo only when the message passed DMARC (`Authenticity::Pass`), as BIMI itself requires;
//! the others also when its provider said nothing either way (`Unknown`), as most mail apps
//! show them, since a domain that publishes no DMARC policy can never pass. No source is
//! asked for a message whose authentication failed (`Authenticity::Fail`), so a forged
//! message never wears the real sender's face.
//!
//! Every picture is kept in a shared encrypted store (`Store::open_shared("avatars")`) as the
//! bitmap the apps show (PNG, JPEG, GIF or WebP; SVG is drawn into PNG here), by source,
//! address or domain and size, under a hashed record name so no file name tells who writes
//! to you. Found pictures are kept a week and misses a day; transient failures are not kept.
//! The store is capped (`MAX_RECORDS`, `MAX_STORE_BYTES`), oldest first out. Every download
//! goes through `fetching::get`.

use std::collections::HashSet;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::Result;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::fetching::{Fetched, Oversize, get};
use crate::mail::Authenticity;
use crate::rich::ImageKind;
use crate::settings::AvatarSourceSetting;
use crate::store::Store;

/// Where a picture can come from. Ids (`id`) are what settings keep, so they never change.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Source {
    Apple,
    Business,
    Gravatar,
    Website,
    Google,
}

impl Source {
    /// Every source, in the order a new user has them: the photo the user gave a contact,
    /// then a picture someone chose for themselves, before a guess from their domain.
    pub const ALL: [Source; 5] = [
        Source::Apple,
        Source::Business,
        Source::Gravatar,
        Source::Website,
        Source::Google,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Source::Apple => "apple",
            Source::Business => "business",
            Source::Gravatar => "gravatar",
            Source::Website => "website",
            Source::Google => "google",
        }
    }

    pub fn from_id(id: &str) -> Option<Source> {
        Source::ALL.into_iter().find(|source| source.id() == id)
    }

    /// Whether a user who never saw the source has it on: Apple Contacts (nothing leaves
    /// the device, and it gives nothing until the user turns Apple Contacts on) and the brand
    /// logo. Gravatar learns a hash of the sender's address and the reader's IP address, a
    /// site icon tells the sender's site that its mail is read, and Google learns whose
    /// mail it is: these wait until the user turns them on.
    fn on_by_default(self) -> bool {
        matches!(self, Source::Apple | Source::Business)
    }

    /// Whether the source is asked only for a sender whose provider vouched for them
    /// (`Authenticity::Pass`), rather than also for one it said nothing of (`Unknown`).
    /// No source is asked for a sender that failed (`Fail`). A brand logo vouches for its
    /// brand, so it needs the pass BIMI asks for; a contact's photo, Gravatar and a site's
    /// icon stand for the address or domain the mail claims, which a domain without a DMARC
    /// policy cannot prove either way.
    fn needs_pass(self) -> bool {
        match self {
            Source::Business => true,
            Source::Apple | Source::Gravatar | Source::Website | Source::Google => false,
        }
    }
}

/// The sources as settings keep them, made whole: known ids only, each once, in the user's
/// order, with any source they have not seen yet (one added in a later version) at its place
/// in `Source::ALL`, after the sources that come before it there.
pub fn normalize(sources: &[AvatarSourceSetting]) -> Vec<AvatarSourceSetting> {
    let mut kept: Vec<(Source, bool)> = Vec::with_capacity(Source::ALL.len());
    for setting in sources {
        if let Some(source) = Source::from_id(&setting.id)
            && !kept.iter().any(|(k, _)| *k == source)
        {
            kept.push((source, setting.enabled));
        }
    }
    for (index, source) in Source::ALL.into_iter().enumerate() {
        if kept.iter().any(|(k, _)| *k == source) {
            continue;
        }
        let at = Source::ALL[..index]
            .iter()
            .rev()
            .find_map(|before| kept.iter().position(|(k, _)| k == before))
            .map_or(0, |position| position + 1);
        kept.insert(at, (source, source.on_by_default()));
    }
    kept.into_iter()
        .map(|(source, enabled)| AvatarSourceSetting {
            id: source.id().to_string(),
            enabled,
        })
        .collect()
}

/// The sources that are on, in order.
pub fn enabled(sources: &[AvatarSourceSetting]) -> Vec<Source> {
    normalize(sources)
        .iter()
        .filter(|setting| setting.enabled)
        .filter_map(|setting| Source::from_id(&setting.id))
        .collect()
}

/// Whose picture, and how large it will be shown.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AvatarRequest {
    /// The sender's address, as written.
    pub address: String,
    /// Whether the message's sender is vouched for (`mail::authenticity`).
    pub authenticity: Authenticity,
    /// The size it is drawn at, in pixels (points times the screen's scale).
    pub pixels: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Picture {
    pub bytes: Vec<u8>,
    pub kind: ImageKind,
    pub source: Source,
}

/// The sizes pictures are asked for and kept at: a request takes the next one up.
pub const SIZES: [u32; 5] = [32, 64, 128, 256, 512];
/// How long a picture is kept before it is asked for again (and shown meanwhile).
pub const KEEP_PICTURE: Duration = Duration::from_secs(7 * 24 * 60 * 60);
/// How long that a source has no picture is kept.
pub const KEEP_NONE: Duration = Duration::from_secs(24 * 60 * 60);
/// The most records the store keeps (pictures, misses and the BIMI logos behind them).
pub const MAX_RECORDS: usize = 4000;
/// The most the store's files may take together.
pub const MAX_STORE_BYTES: u64 = 64 * 1024 * 1024;
/// The largest picture downloaded.
const MAX_PICTURE: usize = 512 * 1024;
/// The most of a home page read for its icon links.
const MAX_PAGE: usize = 256 * 1024;
/// Smaller than this is not worth showing; larger than `MAX_SIDE` is not decoded.
const MIN_SIDE: usize = 32;
const MAX_SIDE: usize = 2048;
/// A site's icon links tried, best first.
const MOST_LINKS: usize = 4;
/// The cap is checked every so many saves, not at each.
const EVICT_EVERY: u32 = 32;
/// How long a request waits for another thread fetching the same picture.
const WAIT_FOR_OTHER: Duration = Duration::from_secs(25);

/// The photos of the user's contacts in Apple Contacts (`Source::Apple`), as the caller
/// has them (`system_contacts::SystemBook`).
pub trait ContactPhotos {
    /// The photo a contact has for `address` (lowercase, its domain in ASCII): `None` when
    /// no contact has one. Disk or memory only, never the network.
    fn photo(&self, address: &str) -> Option<Vec<u8>>;
}

/// The picture for `request` from the first of `sources` (in order) that has one, from the
/// store or else downloaded and kept. `None` when none has one, or the sender failed
/// authentication. A picture kept past its week is shown when asking again fails. Errors
/// only when nothing was found and some source could not be asked now (offline, a server
/// error): ask again later. `Source::Apple` is passed over: see `picture_with`. Blocking
/// (DNS and network on a miss).
pub fn picture(
    store: &Store,
    sources: &[Source],
    request: &AvatarRequest,
) -> Result<Option<Picture>> {
    picture_with(store, sources, request, None)
}

/// As `picture`, with the photos of the user's Apple Contacts for `Source::Apple` (read
/// from `contacts` each time, never kept in `store`).
pub fn picture_with(
    store: &Store,
    sources: &[Source],
    request: &AvatarRequest,
    contacts: Option<&dyn ContactPhotos>,
) -> Result<Option<Picture>> {
    let Some(asked) = Asked::new(request) else {
        return Ok(None);
    };
    let mut failed = None;
    for &source in sources {
        let Some(subject) = asked.subject(source) else {
            continue;
        };
        if source == Source::Apple {
            match contact_photo(contacts, &subject) {
                Some(found) => return Ok(Some(found)),
                None => continue,
            }
        }
        let key = Key::new(source, &subject, asked.size);
        let _busy = Busy::claim(&key.picture);
        let stale = match look(store, &key) {
            Look::Fresh(Some(found)) => return Ok(Some(picture_of(found, source))),
            Look::Fresh(None) => continue,
            Look::Stale(stale) => stale,
        };
        match download(store, source, &subject, asked.size) {
            Ok(Some(found)) => {
                keep(store, &key, Some(&found.1));
                return Ok(Some(picture_of(found, source)));
            }
            Ok(None) => keep(store, &key, None),
            Err(_) if stale.is_some() => return Ok(stale.map(|found| picture_of(found, source))),
            Err(error) => failed = Some(error),
        }
    }
    failed.map_or(Ok(None), Err)
}

/// What `picture` would give from the store alone, without the network: `None` also when
/// a source before the one with a picture is not known yet, so the app asks `picture`.
/// `Source::Apple` is passed over: see `cached_with`. Blocking (disk).
pub fn cached(store: &Store, sources: &[Source], request: &AvatarRequest) -> Option<Picture> {
    cached_with(store, sources, request, None)
}

/// As `cached`, with the photos of the user's Apple Contacts for `Source::Apple`.
pub fn cached_with(
    store: &Store,
    sources: &[Source],
    request: &AvatarRequest,
    contacts: Option<&dyn ContactPhotos>,
) -> Option<Picture> {
    let asked = Asked::new(request)?;
    for &source in sources {
        let Some(subject) = asked.subject(source) else {
            continue;
        };
        if source == Source::Apple {
            match contact_photo(contacts, &subject) {
                Some(found) => return Some(found),
                None => continue,
            }
        }
        match look(store, &Key::new(source, &subject, asked.size)) {
            Look::Fresh(Some(found)) => return Some(picture_of(found, source)),
            Look::Fresh(None) => continue,
            Look::Stale(_) => return None,
        }
    }
    None
}

/// What the store keeps of this sender, for a reader that cannot ask anyone (the iOS
/// notification extension, from what the app found): the first source in `sources` with a
/// picture kept, at the size asked or the nearest kept (larger first), even one past its
/// week. The same rule as asking: nothing for mail that failed its checks, a brand logo
/// only for mail that passed. Apple Contacts are not read. No network, nothing written.
pub fn kept_any_size(
    store: &Store,
    sources: &[Source],
    request: &AvatarRequest,
) -> Option<Picture> {
    let asked = Asked::new(request)?;
    let larger = SIZES.into_iter().filter(|&size| size >= asked.size);
    let smaller = SIZES.into_iter().rev().filter(|&size| size < asked.size);
    let sizes: Vec<u32> = larger.chain(smaller).collect();
    for &source in sources {
        if source == Source::Apple {
            continue;
        }
        let Some(subject) = asked.subject(source) else {
            continue;
        };
        for &size in &sizes {
            match look(store, &Key::new(source, &subject, size)) {
                Look::Fresh(Some(found)) | Look::Stale(Some(found)) => {
                    return Some(picture_of(found, source));
                }
                // A miss holds for every size: the next source.
                Look::Fresh(None) => break,
                Look::Stale(None) => {}
            }
        }
    }
    None
}

/// The photo of a contact with `address`, when it is one the apps may show.
fn contact_photo(contacts: Option<&dyn ContactPhotos>, address: &str) -> Option<Picture> {
    let bytes = contacts?.photo(address)?;
    let kind = showable(&bytes)?;
    Some(Picture {
        bytes,
        kind,
        source: Source::Apple,
    })
}

/// Forgets every kept picture and miss. Blocking (disk).
pub fn clear(store: &Store) {
    for name in store.names("") {
        store.remove(&name);
    }
}

/// Whether `domain` belongs to a mail provider for everyone (Gmail, iCloud, Yahoo and the
/// like), or to a service that sends others' mail from its own domain (Constant Contact,
/// Mailchimp and AWeber rewrite a From address there; Medallia sends companies' surveys):
/// its addresses are other people and companies, and its logo or site icon is none of theirs.
pub fn is_personal(domain: &str) -> bool {
    let Some(organisation) = crate::mail::organisation(domain) else {
        return false;
    };
    let brand = organisation.split('.').next().unwrap_or("");
    PERSONAL_BRANDS.contains(&brand) || PERSONAL.contains(&organisation.as_str())
}

/// Providers with a domain in many countries (`yahoo.co.jp`, `gmx.de`): any domain with one
/// of these names before its public suffix.
const PERSONAL_BRANDS: &[&str] = &[
    "aol",
    "gmx",
    "hotmail",
    "live",
    "outlook",
    "yahoo",
    "yandex",
    "windowslive",
];

const PERSONAL: &[&str] = &[
    "126.com",
    "139.com",
    "163.com",
    "aim.com",
    "alice.it",
    "appleid.com",
    "att.net",
    "aweber.com",
    "bellsouth.net",
    "bigpond.com",
    "bk.ru",
    "btinternet.com",
    "ccsend.com",
    "charter.net",
    "comcast.net",
    "cox.net",
    "daum.net",
    "disroot.org",
    "duck.com",
    "earthlink.net",
    "email.com",
    "fastmail.com",
    "fastmail.fm",
    "free.fr",
    "freenet.de",
    "gmail.com",
    "googlemail.com",
    "hanmail.net",
    "hey.com",
    "icloud.com",
    "inbox.ru",
    "interia.pl",
    "laposte.net",
    "libero.it",
    "list.ru",
    "mac.com",
    "mail.com",
    "mail.ru",
    "mailbox.org",
    "mailchimpapp.com",
    "medallia.com",
    "me.com",
    "msn.com",
    "naver.com",
    "ntlworld.com",
    "o2.pl",
    "onet.pl",
    "optusnet.com.au",
    "orange.fr",
    "passmail.net",
    "pm.me",
    "posteo.de",
    "posteo.net",
    "proton.me",
    "protonmail.ch",
    "protonmail.com",
    "qq.com",
    "rambler.ru",
    "rediffmail.com",
    "riseup.net",
    "rocketmail.com",
    "rogers.com",
    "sbcglobal.net",
    "seznam.cz",
    "sfr.fr",
    "shaw.ca",
    "simplelogin.com",
    "sina.com",
    "sky.com",
    "sympatico.ca",
    "t-online.de",
    "talktalk.net",
    "tuta.com",
    "tuta.io",
    "tutanota.com",
    "tutanota.de",
    "ukr.net",
    "verizon.net",
    "virgilio.it",
    "virginmedia.com",
    "wanadoo.fr",
    "web.de",
    "wp.pl",
    "xtra.co.nz",
    "ya.ru",
    "yeah.net",
    "ymail.com",
    "zoho.com",
    "zohomail.com",
];

/// A request made sure of: the address in lowercase with an ASCII domain, and its size.
struct Asked {
    address: String,
    domain: String,
    authenticity: Authenticity,
    size: u32,
}

impl Asked {
    fn new(request: &AvatarRequest) -> Option<Asked> {
        let address = request
            .address
            .trim()
            .trim_start_matches('<')
            .trim_end_matches('>');
        let (local, domain) = address.rsplit_once('@')?;
        let domain = crate::mail::ascii_domain(domain)?;
        let address = format!("{}@{domain}", local.to_ascii_lowercase());
        crate::mail::is_address(&address).then(|| Asked {
            address,
            domain,
            authenticity: request.authenticity,
            size: SIZES
                .into_iter()
                .find(|&size| size >= request.pixels)
                .unwrap_or(SIZES[SIZES.len() - 1]),
        })
    }

    /// What `source` is asked about for this sender (an address or a domain), or `None`
    /// when it is not to be asked.
    fn subject(&self, source: Source) -> Option<String> {
        let vouched = match self.authenticity {
            Authenticity::Pass => true,
            Authenticity::Unknown => !source.needs_pass(),
            Authenticity::Fail => false,
        };
        if !vouched {
            return None;
        }
        match source {
            Source::Apple | Source::Gravatar => Some(self.address.clone()),
            // `bimi::logo` looks up the domain's own record, else its organisation's.
            Source::Business => crate::mail::organisation(&self.domain)
                .filter(|organisation| !is_personal(organisation) && under_icann(organisation))
                .map(|_| self.domain.clone()),
            Source::Website | Source::Google => crate::mail::organisation(&self.domain)
                .filter(|organisation| !is_personal(organisation) && under_icann(organisation)),
        }
    }
}

/// Whether `domain` is registered under a public suffix of ICANN's, rather than one a company
/// runs (`github.io`, `netlify.app`), where anyone can make a domain for every recipient and
/// learn from its icon being fetched who looked at their mail.
pub(crate) fn under_icann(domain: &str) -> bool {
    psl::suffix(domain.as_bytes()).is_some_and(|suffix| suffix.typ() == Some(psl::Type::Icann))
}

// ------------------------------------------------------------------ the store

/// What the store keeps under a record: when it was asked, and the picture (base64) or none.
#[derive(Serialize, Deserialize)]
struct Kept {
    at_ms: u64,
    picture: Option<String>,
}

/// The record names of a source's picture of a subject at a size, and of its miss (which
/// holds for every size).
struct Key {
    picture: String,
    none: String,
}

impl Key {
    fn new(source: Source, subject: &str, size: u32) -> Key {
        Key {
            picture: record_name(source, subject, size),
            none: record_name(source, subject, 0),
        }
    }
}

fn record_name(source: Source, subject: &str, size: u32) -> String {
    let digest = Sha256::digest(format!("{}\n{subject}\n{size}", source.id()).as_bytes());
    let hex: String = digest[..16].iter().map(|b| format!("{b:02x}")).collect();
    format!("av-{hex}")
}

enum Look {
    /// Known: a picture, or that there is none.
    Fresh(Option<(ImageKind, Vec<u8>)>),
    /// To ask again: never asked, or asked too long ago (with what was found then).
    Stale(Option<(ImageKind, Vec<u8>)>),
}

fn look(store: &Store, key: &Key) -> Look {
    let now = now_ms();
    let fresh = |kept: &Kept, keep: Duration| {
        kept.at_ms <= now.saturating_add(KEEP_NONE.as_millis() as u64)
            && now.saturating_sub(kept.at_ms) < keep.as_millis() as u64
    };
    if let Some(kept) = store.load::<Kept>(&key.none)
        && fresh(&kept, KEEP_NONE)
    {
        return Look::Fresh(None);
    }
    let Some(kept) = store.load::<Kept>(&key.picture) else {
        return Look::Stale(None);
    };
    let found = kept
        .picture
        .as_deref()
        .and_then(|text| STANDARD.decode(text).ok())
        .and_then(|bytes| Some((showable(&bytes)?, bytes)));
    match found {
        Some(found) if fresh(&kept, KEEP_PICTURE) => Look::Fresh(Some(found)),
        found => Look::Stale(found),
    }
}

fn picture_of((kind, bytes): (ImageKind, Vec<u8>), source: Source) -> Picture {
    Picture {
        bytes,
        kind,
        source,
    }
}

/// Keeps what asking found: a picture under its size, or a miss for every size. Not being
/// able to keep it only means asking again next time.
fn keep(store: &Store, key: &Key, picture: Option<&[u8]>) {
    let (keep_as, drop) = match picture {
        Some(_) => (&key.picture, &key.none),
        None => (&key.none, &key.picture),
    };
    let kept = Kept {
        at_ms: now_ms(),
        picture: picture.map(|bytes| STANDARD.encode(bytes)),
    };
    if store.save(keep_as, &kept).is_ok() {
        store.remove(drop);
    }
    static SAVES: AtomicU32 = AtomicU32::new(0);
    if SAVES
        .fetch_add(1, Ordering::Relaxed)
        .is_multiple_of(EVICT_EVERY)
    {
        evict(store, MAX_RECORDS, MAX_STORE_BYTES);
    }
}

/// Removes the least recently written records until the store is under nine tenths of both
/// caps, once it is over either.
fn evict(store: &Store, max_records: usize, max_bytes: u64) {
    let records = store.records_by_age();
    let mut count = records.len();
    let mut bytes: u64 = records.iter().map(|(_, size)| size).sum();
    if count <= max_records && bytes <= max_bytes {
        return;
    }
    let (records_goal, bytes_goal) = (max_records / 10 * 9, max_bytes / 10 * 9);
    for (name, size) in records {
        if count <= records_goal && bytes <= bytes_goal {
            break;
        }
        store.remove(&name);
        count -= 1;
        bytes = bytes.saturating_sub(size);
    }
}

/// The records being asked for right now: a second request for one waits for the first,
/// then finds it in the store, so a page of mail from one company fetches its icon once.
static BUSY: Mutex<Option<HashSet<String>>> = Mutex::new(None);
static DONE: Condvar = Condvar::new();

struct Busy(String);

impl Busy {
    fn claim(name: &str) -> Busy {
        let until = Instant::now() + WAIT_FOR_OTHER;
        let mut busy = BUSY.lock().unwrap_or_else(PoisonError::into_inner);
        while busy.get_or_insert_default().contains(name) {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            busy = DONE
                .wait_timeout(busy, left)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
        busy.get_or_insert_default().insert(name.to_string());
        Busy(name.to_string())
    }
}

impl Drop for Busy {
    fn drop(&mut self) {
        let mut busy = BUSY.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(busy) = busy.as_mut() {
            busy.remove(&self.0);
        }
        DONE.notify_all();
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

// ------------------------------------------------------------------ the sources

/// Asks `source` for its picture of `subject` at `size`: `Ok(None)` when it has none,
/// an error when it could not be asked now.
fn download(
    store: &Store,
    source: Source,
    subject: &str,
    size: u32,
) -> Result<Option<(ImageKind, Vec<u8>)>> {
    match source {
        // Never kept here: `picture_with` reads it from the caller's contacts.
        Source::Apple => Ok(None),
        Source::Business => Ok(crate::bimi::logo(store, subject)?
            .and_then(|svg| crate::svg::to_png(&svg, size))
            .map(|png| (ImageKind::Png, png))),
        Source::Gravatar => icon(&gravatar_url(subject, size), size),
        Source::Website => website(subject, size),
        Source::Google => icon(&google_url(subject, size), size),
    }
}

/// The Gravatar picture of one of the user's own addresses, for their account: asked as a
/// sender's would be (`gravatar_url`), only when the caller has the Gravatar source on. It
/// is asked for the account itself (`accounts::refresh_photo`), never for a message, so no
/// message's authenticity comes into it; mail shows it only as `accounts::own_account`
/// allows. `Ok(None)` when there is none, an
/// error when Gravatar could not be asked now. Blocking (network).
pub fn own_gravatar(address: &str, size: u32) -> Result<Option<(ImageKind, Vec<u8>)>> {
    if !crate::mail::is_address(address.trim()) {
        return Ok(None);
    }
    icon(&gravatar_url(address, size), size)
}

/// Gravatar's picture of an address (its SHA-256, as Gravatar now hashes them), at `size`,
/// rated for everyone, and a 404 rather than a made-up picture when it has none. The hash
/// stands for the address: anyone who has a list of addresses can tell whose it is.
fn gravatar_url(address: &str, size: u32) -> String {
    let hash: String = Sha256::digest(address.trim().to_lowercase().as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    format!("https://gravatar.com/avatar/{hash}?s={size}&d=404&r=g")
}

/// Google's copy of the icon of an organisation's site, at `size` or the largest it has
/// under it. A 404 (with a stand-in globe) when it has none.
fn google_url(organisation: &str, size: u32) -> String {
    // A host name may hold `&` and `=`: encoded, it can only ever be the domain asked.
    let domain: String = url::form_urlencoded::byte_serialize(organisation.as_bytes()).collect();
    format!(
        "https://www.google.com/s2/favicons?domain={domain}&sz={}",
        size.min(256)
    )
}

/// The icon of the organisation's site, at its own domain or, when that cannot be reached
/// over https (many serve only a plain-http redirect there), at its `www` host.
fn website(organisation: &str, size: u32) -> Result<Option<(ImageKind, Vec<u8>)>> {
    site_icon(organisation, size).or_else(|_| site_icon(&format!("www.{organisation}"), size))
}

/// The icon of the site at `host`: its Apple touch icon, else the best icon its home page
/// links to, else its favicon, else a link that says it is small (`icon_links`).
fn site_icon(host: &str, size: u32) -> Result<Option<(ImageKind, Vec<u8>)>> {
    let mut failed = None;
    let touch = format!("https://{host}/apple-touch-icon.png");
    if let Some(found) = remember_failure(icon(&touch, size), &mut failed) {
        return Ok(Some(found));
    }
    let home = format!("https://{host}/");
    let page = remember_failure(
        get(&home, "text/html", MAX_PAGE, Oversize::Truncate).map(Some),
        &mut failed,
    );
    let (links, small) = match page {
        Some(Fetched::Body { bytes, url }) => icon_links(&String::from_utf8_lossy(&bytes), &url),
        _ => Default::default(),
    };
    let favicon = format!("https://{host}/favicon.ico");
    let urls = links.iter().map(url::Url::as_str).chain([favicon.as_str()]);
    for url in urls.chain(small.iter().map(url::Url::as_str)) {
        if let Some(found) = remember_failure(icon(url, size), &mut failed) {
            return Ok(Some(found));
        }
    }
    failed.map_or(Ok(None), Err)
}

/// What was found, or `None` with the error kept in `failed`, to tell a site that has no
/// icon from one that could not be asked now.
fn remember_failure<T>(result: Result<Option<T>>, failed: &mut Option<anyhow::Error>) -> Option<T> {
    result.unwrap_or_else(|error| {
        *failed = Some(error);
        None
    })
}

/// The picture at `url` as the apps can show it: a bitmap of a sensible size as it is, the
/// largest PNG in an ICO file, or an SVG drawn into a PNG of `size`.
fn icon(url: &str, size: u32) -> Result<Option<(ImageKind, Vec<u8>)>> {
    let Fetched::Body { bytes, .. } = get(url, "image/*", MAX_PICTURE, Oversize::Refuse)? else {
        return Ok(None);
    };
    if let Some(kind) = showable(&bytes) {
        return Ok(Some((kind, bytes)));
    }
    if let Some(png) = ico_png(&bytes) {
        return Ok(showable(png).map(|kind| (kind, png.to_vec())));
    }
    if let Some(png) = ico_bmp_png(&bytes) {
        return Ok(showable(&png).map(|kind| (kind, png)));
    }
    Ok(crate::svg::to_png(&bytes, size).map(|png| (ImageKind::Png, png)))
}

/// The format of a bitmap the apps may decode: one they all read, neither too small to be
/// worth showing nor so large that decoding it would take a lot of memory.
pub fn showable(bytes: &[u8]) -> Option<ImageKind> {
    let kind = crate::rich::sniff(bytes)?;
    let size = imagesize::blob_size(bytes).ok()?;
    ((MIN_SIDE..=MAX_SIDE).contains(&size.width) && (MIN_SIDE..=MAX_SIDE).contains(&size.height))
        .then_some(kind)
}

/// The largest PNG inside an ICO file (as most favicons above 32 pixels are kept). `None`
/// for anything else, and for an ICO of BMPs only (`ico_bmp_png`).
fn ico_png(bytes: &[u8]) -> Option<&[u8]> {
    let u16_at = |at: usize| Some(u16::from_le_bytes(bytes.get(at..at + 2)?.try_into().ok()?));
    let u32_at =
        |at: usize| Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?) as usize);
    if u16_at(0)? != 0 || u16_at(2)? != 1 {
        return None;
    }
    let count = usize::from(u16_at(4)?);
    if count == 0 || count > 64 {
        return None;
    }
    (0..count)
        .filter_map(|index| {
            let entry = 6 + index * 16;
            let width = match *bytes.get(entry)? {
                0 => 256,
                width => u32::from(width),
            };
            let (length, offset) = (u32_at(entry + 8)?, u32_at(entry + 12)?);
            let image = bytes.get(offset..offset.checked_add(length)?)?;
            image
                .starts_with(b"\x89PNG\r\n\x1a\n")
                .then_some((width, image))
        })
        .max_by_key(|(width, _)| *width)
        .map(|(_, image)| image)
}

/// The largest bitmap inside an ICO file of BMPs alone (as Google's, Stripe's and older
/// favicons are), drawn into a PNG: 32-bit with alpha, or 24-bit or palette colours (1, 4
/// or 8 bits) with the mask after them for see-through pixels. `None` for anything else,
/// or one smaller than `MIN_SIDE`. A 32-bit one without any alpha is taken as opaque.
fn ico_bmp_png(bytes: &[u8]) -> Option<Vec<u8>> {
    use resvg::tiny_skia::{ColorU8, Pixmap};
    let u16_at = |at: usize| Some(u16::from_le_bytes(bytes.get(at..at + 2)?.try_into().ok()?));
    let u32_at = |at: usize| Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?));
    if u16_at(0)? != 0 || u16_at(2)? != 1 {
        return None;
    }
    let count = usize::from(u16_at(4)?);
    if count == 0 || count > 64 {
        return None;
    }
    let (side, bits, palette, pixels) = (0..count)
        .filter_map(|index| {
            let entry = 6 + index * 16;
            let (length, offset) = (u32_at(entry + 8)? as usize, u32_at(entry + 12)? as usize);
            let image = bytes.get(offset..offset.checked_add(length)?)?;
            let header = u32_at(offset)? as usize;
            let width = u32_at(offset + 4)?;
            // The height counts the mask under the colours.
            let height = u32_at(offset + 8)? / 2;
            let (bits, compression) = (u16_at(offset + 14)?, u32_at(offset + 16)?);
            if header < 40 || !matches!(bits, 1 | 4 | 8 | 24 | 32) || compression != 0 {
                return None;
            }
            let side = width as usize;
            if width != height || !(MIN_SIDE..=256).contains(&side) {
                return None;
            }
            let colours = match (bits, u32_at(offset + 32)? as usize) {
                (32 | 24, _) => 0,
                (_, 0) => 1 << bits,
                (_, used) => used.min(1 << bits),
            };
            let palette = image.get(header..header + colours * 4)?;
            Some((side, bits, palette, image.get(header + colours * 4..)?))
        })
        .max_by_key(|(side, bits, ..)| (*side, *bits))?;
    let bits = usize::from(bits);
    let stride = (side * bits).div_ceil(32) * 4;
    let mask_stride = side.div_ceil(32) * 4;
    let colours = pixels.get(..stride * side)?;
    let mask = pixels.get(stride * side..stride * side + mask_stride * side);
    let opaque = bits == 32 && colours.as_chunks::<4>().0.iter().all(|bgra| bgra[3] == 0);
    let mut pixmap = Pixmap::new(side as u32, side as u32)?;
    for stored in 0..side {
        let row = &colours[stored * stride..];
        for column in 0..side {
            let [blue, green, red, alpha] = match bits {
                32 => {
                    let p = &row[column * 4..column * 4 + 4];
                    [p[0], p[1], p[2], if opaque { 255 } else { p[3] }]
                }
                24 => [
                    row[column * 3],
                    row[column * 3 + 1],
                    row[column * 3 + 2],
                    255,
                ],
                _ => {
                    let at = column * bits;
                    let index =
                        (usize::from(row[at / 8]) >> (8 - bits - at % 8)) & ((1 << bits) - 1);
                    let p = palette.get(index * 4..index * 4 + 4)?;
                    [p[0], p[1], p[2], 255]
                }
            };
            // The mask's set bits are see-through (32-bit ones carry it in their alpha).
            let hidden = bits < 32
                && mask.is_some_and(|mask| {
                    mask[stored * mask_stride + column / 8] & (0x80 >> (column % 8)) != 0
                });
            // Rows run bottom up.
            pixmap.pixels_mut()[(side - 1 - stored) * side + column] =
                ColorU8::from_rgba(red, green, blue, if hidden { 0 } else { alpha }).premultiply();
        }
    }
    pixmap.encode_png().ok()
}

/// The icons a home page links to (`<link rel="icon">`, `apple-touch-icon`), best first:
/// touch icons and SVGs, then by the size they say they are. Icons that say they are under
/// 64 pixels come apart (the second list), to try only after `/favicon.ico`: the size a
/// page gives is not always the icon's.
fn icon_links(html: &str, page: &url::Url) -> (Vec<url::Url>, Vec<url::Url>) {
    let Ok(selector) = scraper::Selector::parse("link[rel][href]") else {
        return Default::default();
    };
    let document = scraper::Html::parse_document(html);
    let mut found: Vec<(bool, u32, url::Url)> = Vec::new();
    for link in document.select(&selector).take(64) {
        let element = link.value();
        let rel = element.attr("rel").unwrap_or("").to_ascii_lowercase();
        let rels: Vec<&str> = rel.split_whitespace().collect();
        let touch = rels
            .iter()
            .any(|r| matches!(*r, "apple-touch-icon" | "apple-touch-icon-precomposed"));
        if !touch && !rels.contains(&"icon") {
            continue;
        }
        let Some(url) = element
            .attr("href")
            .map(str::trim)
            .filter(|href| !href.is_empty() && href.len() <= 2048)
            .and_then(|href| page.join(href).ok())
            .filter(|url| url.scheme() == "https")
        else {
            continue;
        };
        let svg = element
            .attr("type")
            .is_some_and(|t| t.eq_ignore_ascii_case("image/svg+xml"))
            || url.path().to_ascii_lowercase().ends_with(".svg");
        let declared = element.attr("sizes").and_then(largest_size);
        let small = declared.is_some_and(|side| side < 64);
        let score = match (declared, svg, touch) {
            (_, true, _) => 1024,
            (Some(side), ..) => side,
            (None, _, true) => 180,
            (None, ..) => 1,
        };
        if !found.iter().any(|(_, _, known)| *known == url) {
            found.push((small, score, url));
        }
    }
    found.sort_by_key(|(_, score, _)| std::cmp::Reverse(*score));
    let ranked = |small: bool| {
        found
            .iter()
            .filter(|found| found.0 == small)
            .take(MOST_LINKS)
            .map(|(.., url)| url.clone())
            .collect()
    };
    (ranked(false), ranked(true))
}

/// The largest side in a `sizes` attribute ("16x16 32x32", "any" for an SVG's any size).
fn largest_size(sizes: &str) -> Option<u32> {
    sizes
        .split_whitespace()
        .filter_map(|size| {
            if size.eq_ignore_ascii_case("any") {
                return Some(1024);
            }
            let (width, height) = size.split_once(['x', 'X'])?;
            Some(width.parse::<u32>().ok()?.min(height.parse::<u32>().ok()?))
        })
        .max()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fetching::serve::{Reply, Server};

    fn png(side: u32) -> Vec<u8> {
        let mut pixmap = resvg::tiny_skia::Pixmap::new(side, side).unwrap();
        pixmap.fill(resvg::tiny_skia::Color::from_rgba8(200, 30, 30, 255));
        pixmap.encode_png().unwrap()
    }

    fn ask(address: &str, authenticity: Authenticity) -> AvatarRequest {
        AvatarRequest {
            address: address.into(),
            authenticity,
            pixels: 120,
        }
    }

    fn setting(id: &str, enabled: bool) -> AvatarSourceSetting {
        AvatarSourceSetting {
            id: id.into(),
            enabled,
        }
    }

    fn ids(sources: &[AvatarSourceSetting]) -> Vec<(&str, bool)> {
        sources.iter().map(|s| (s.id.as_str(), s.enabled)).collect()
    }

    /// Keeps `picture` (or a miss) for a source's subject as if asked `age` ago.
    fn kept(store: &Store, source: Source, subject: &str, picture: Option<&[u8]>, age: Duration) {
        let key = Key::new(source, subject, 128);
        let name = if picture.is_some() {
            &key.picture
        } else {
            &key.none
        };
        let at_ms = now_ms() - age.as_millis() as u64;
        store
            .save(
                name,
                &Kept {
                    at_ms,
                    picture: picture.map(|bytes| STANDARD.encode(bytes)),
                },
            )
            .unwrap();
    }

    const ANA_HASH: &str = "8e43ca37701228e74983efdbd0cff5c16b3b1e5d4e29a7c05626d4d25a018e11";

    // ---------------------------------------------------------- the order

    #[test]
    fn a_new_user_has_only_apple_contacts_and_brand_logos_on_in_the_default_order() {
        assert_eq!(
            ids(&normalize(&[])),
            [
                ("apple", true),
                ("business", true),
                ("gravatar", false),
                ("website", false),
                ("google", false)
            ]
        );
        assert_eq!(
            crate::settings::Settings::default().avatar_order(),
            [Source::Apple, Source::Business]
        );
    }

    #[test]
    fn apple_contacts_come_first_for_a_user_who_ordered_the_sources_before_them() {
        // Saved by a version without `apple`: the user's order and switches stay.
        let before = [
            setting("gravatar", true),
            setting("website", true),
            setting("business", false),
        ];
        assert_eq!(
            ids(&normalize(&before)),
            [
                ("apple", true),
                ("gravatar", true),
                ("website", true),
                ("google", false),
                ("business", false)
            ]
        );
        let turned_off = [setting("business", true), setting("apple", false)];
        assert_eq!(
            ids(&normalize(&turned_off)),
            [
                ("business", true),
                ("gravatar", false),
                ("website", false),
                ("google", false),
                ("apple", false)
            ]
        );
        assert_eq!(enabled(&turned_off), [Source::Business]);
    }

    #[test]
    fn the_users_order_and_switches_stay_and_unknown_or_repeated_ids_go() {
        let chosen = [
            setting("website", false),
            setting("pear-of-the-future", true),
            setting("gravatar", true),
            setting("website", true),
            setting("business", false),
        ];
        assert_eq!(
            ids(&normalize(&chosen)),
            [
                ("apple", true),
                ("website", false),
                ("google", false),
                ("gravatar", true),
                ("business", false)
            ]
        );
        assert_eq!(enabled(&chosen), [Source::Apple, Source::Gravatar]);
    }

    #[test]
    fn a_source_missing_from_the_list_comes_back_after_its_default_neighbour() {
        // As a source added in a later version appears for someone who reordered the rest.
        assert_eq!(
            ids(&normalize(&[
                setting("website", true),
                setting("business", false)
            ])),
            [
                ("apple", true),
                ("website", true),
                ("google", false),
                ("business", false),
                ("gravatar", false)
            ]
        );
        assert_eq!(
            ids(&normalize(&[
                setting("gravatar", false),
                setting("website", true)
            ])),
            [
                ("apple", true),
                ("business", true),
                ("gravatar", false),
                ("website", true),
                ("google", false)
            ]
        );
    }

    #[test]
    fn settings_kept_without_sources_or_with_a_broken_list_load_whole() {
        let mut settings: crate::settings::Settings =
            serde_json::from_str(r#"{"avatar_sources":[{"id":"gravatar","enabled":false}]}"#)
                .unwrap();
        settings.migrate();
        assert_eq!(
            ids(&settings.avatar_sources),
            [
                ("apple", true),
                ("business", true),
                ("gravatar", false),
                ("website", false),
                ("google", false)
            ]
        );
        let old: crate::settings::Settings = serde_json::from_str("{}").unwrap();
        assert_eq!(old.avatar_order(), [Source::Apple, Source::Business]);
        let mut set = crate::settings::Settings::default();
        set.set_avatar_sources(&[
            setting("website", true),
            setting("business", true),
            setting("website", false),
        ]);
        assert_eq!(
            set.avatar_order(),
            [Source::Apple, Source::Website, Source::Business]
        );
    }

    // ---------------------------------------------------------- domains

    #[test]
    fn no_site_icon_is_fetched_for_a_domain_anyone_can_make_one_of_per_recipient() {
        let store = Store::temp();
        let server = Server::start(&["tracker-123.github.io", "tracker-123.netlify.app"]);
        server.reply("/apple-touch-icon.png", Reply::ok(png(180)));
        for address in ["a@tracker-123.github.io", "a@mail.tracker-123.netlify.app"] {
            let request = ask(address, Authenticity::Pass);
            assert_eq!(picture(&store, &[Source::Website], &request).unwrap(), None);
        }
        assert_eq!(server.requests(), 0);
        assert!(under_icann("shop.co.uk"));
    }

    #[test]
    fn personal_mail_providers_are_told_apart_from_companies() {
        for domain in [
            "gmail.com",
            "googlemail.com",
            "icloud.com",
            "me.com",
            "outlook.com",
            "hotmail.co.uk",
            "live.fr",
            "yahoo.co.jp",
            "mail.yahoo.com",
            "gmx.de",
            "gmx.net",
            "yandex.ru",
            "proton.me",
            "qq.com",
            "privaterelay.appleid.com",
            "shared1.ccsend.com",
            "send.mailchimpapp.com",
            "send.aweber.com",
            "express.medallia.com",
        ] {
            assert!(is_personal(domain), "{domain}");
        }
        for domain in ["stripe.com", "github.com", "shop.co.uk", "googlegroups.com"] {
            assert!(!is_personal(domain), "{domain}");
        }
    }

    #[test]
    fn requests_are_read_as_an_address_and_a_size_to_keep() {
        let asked = |address: &str, pixels: u32| {
            Asked::new(&AvatarRequest {
                address: address.into(),
                authenticity: Authenticity::Unknown,
                pixels,
            })
            .map(|a| (a.address, a.size))
        };
        assert_eq!(
            asked("<Ana@Example.COM>", 120),
            Some(("ana@example.com".into(), 128))
        );
        assert_eq!(
            asked("ana@bücher.de", 0),
            Some(("ana@xn--bcher-kva.de".into(), 32))
        );
        assert_eq!(asked("ana@example.com", 64).unwrap().1, 64);
        assert_eq!(asked("ana@example.com", 65).unwrap().1, 128);
        assert_eq!(asked("ana@example.com", u32::MAX).unwrap().1, 512);
        for bad in [
            "",
            "ana",
            "ana@",
            "@example.com",
            "ana@localhost",
            "a b@example.com",
            "ana@10.0.0.1",
        ] {
            assert_eq!(asked(bad, 64), None, "{bad}");
        }
    }

    // ---------------------------------------------------------- apple contacts

    /// The user's contacts' photos: by address, counting the times asked.
    struct Photos {
        by_address: Vec<(&'static str, Vec<u8>)>,
        asked: std::cell::Cell<usize>,
    }

    impl ContactPhotos for Photos {
        fn photo(&self, address: &str) -> Option<Vec<u8>> {
            self.asked.set(self.asked.get() + 1);
            self.by_address
                .iter()
                .find(|(a, _)| *a == address)
                .map(|(_, bytes)| bytes.clone())
        }
    }

    #[test]
    fn an_apple_contacts_photo_comes_first_unless_the_mail_failed_and_is_never_kept() {
        let store = Store::temp();
        let photos = Photos {
            by_address: vec![
                ("ana@example.com", png(64)),
                ("bad@example.com", b"not a picture".to_vec()),
            ],
            asked: Default::default(),
        };
        let order = [Source::Apple, Source::Gravatar];
        let passed = ask("Ana@EXAMPLE.com", Authenticity::Pass);
        let found = picture_with(&store, &order, &passed, Some(&photos))
            .unwrap()
            .unwrap();
        assert_eq!((found.source, found.bytes), (Source::Apple, png(64)));
        assert_eq!(
            cached_with(&store, &order, &passed, Some(&photos)).map(|p| p.source),
            Some(Source::Apple)
        );
        assert!(
            store.names("").is_empty(),
            "read from the contacts each time"
        );
        // Also for mail its provider said nothing of, where the web sources are not asked.
        let unknown = ask("ana@example.com", Authenticity::Unknown);
        assert_eq!(
            picture_with(&store, &order, &unknown, Some(&photos))
                .unwrap()
                .map(|p| p.source),
            Some(Source::Apple)
        );
        assert_eq!(
            cached_with(&store, &order, &unknown, Some(&photos)).map(|p| p.source),
            Some(Source::Apple)
        );
        // Never for a forged sender.
        let asked = photos.asked.get();
        let forged = ask("ana@example.com", Authenticity::Fail);
        assert_eq!(
            picture_with(&store, &[Source::Apple], &forged, Some(&photos)).unwrap(),
            None
        );
        assert_eq!(
            cached_with(&store, &[Source::Apple], &forged, Some(&photos)),
            None
        );
        assert_eq!(photos.asked.get(), asked);
        // A photo that cannot be shown, or no contacts at all, falls through.
        let bad = ask("bad@example.com", Authenticity::Pass);
        assert_eq!(
            cached_with(&store, &[Source::Apple], &bad, Some(&photos)),
            None
        );
        assert_eq!(picture(&store, &[Source::Apple], &passed).unwrap(), None);
        assert_eq!(cached(&store, &[Source::Apple], &passed), None);
        assert!(store.names("").is_empty());
    }

    // ---------------------------------------------------------- kept, any size

    #[test]
    fn a_reader_that_cannot_ask_takes_a_kept_picture_at_any_size() {
        let store = Store::temp();
        // Kept at 128 (a row's avatar), asked at 256 (a notification's).
        kept(
            &store,
            Source::Gravatar,
            "ana@shop.com",
            Some(&png(128)),
            Duration::ZERO,
        );
        let mut request = ask("ana@shop.com", Authenticity::Unknown);
        request.pixels = 256;
        assert_eq!(cached(&store, &[Source::Gravatar], &request), None);
        let found = kept_any_size(&store, &[Source::Apple, Source::Gravatar], &request).unwrap();
        assert_eq!(found.source, Source::Gravatar);
        // Past its week it is still better than nothing here.
        let store = Store::temp();
        kept(
            &store,
            Source::Gravatar,
            "ana@shop.com",
            Some(&png(128)),
            KEEP_PICTURE * 2,
        );
        assert!(kept_any_size(&store, &[Source::Gravatar], &request).is_some());
    }

    #[test]
    fn a_reader_that_cannot_ask_keeps_the_rules_and_the_order() {
        let store = Store::temp();
        kept(
            &store,
            Source::Gravatar,
            "ana@shop.com",
            Some(&png(128)),
            Duration::ZERO,
        );
        kept(
            &store,
            Source::Website,
            "shop.com",
            Some(&png(128)),
            Duration::ZERO,
        );
        let request = ask("ana@shop.com", Authenticity::Unknown);
        // The first source on with a picture, in the user's order.
        let both = [Source::Website, Source::Gravatar];
        assert_eq!(
            kept_any_size(&store, &both, &request).map(|p| p.source),
            Some(Source::Website)
        );
        // A source off is not read.
        assert_eq!(kept_any_size(&store, &[Source::Business], &request), None);
        // Nothing for mail that failed its checks.
        let forged = ask("ana@shop.com", Authenticity::Fail);
        assert_eq!(kept_any_size(&store, &both, &forged), None);
        // A miss kept for the first source moves on to the next.
        let store = Store::temp();
        kept(&store, Source::Website, "shop.com", None, Duration::ZERO);
        kept(
            &store,
            Source::Gravatar,
            "ana@shop.com",
            Some(&png(128)),
            Duration::ZERO,
        );
        assert_eq!(
            kept_any_size(&store, &both, &request).map(|p| p.source),
            Some(Source::Gravatar)
        );
        assert!(store.names("").len() == 2, "nothing written");
    }

    // ---------------------------------------------------------- authenticity

    #[test]
    fn a_sender_that_failed_authentication_gets_no_picture_from_any_source() {
        let store = Store::temp();
        let server = Server::start(&["gravatar.com", "shop.com"]);
        server.reply("/apple-touch-icon.png", Reply::ok(png(180)));
        let request = ask("ana@shop.com", Authenticity::Fail);
        assert_eq!(picture(&store, &Source::ALL, &request).unwrap(), None);
        assert_eq!(server.requests(), 0);
        // Even with a picture kept from a message that passed.
        kept(
            &store,
            Source::Gravatar,
            "ana@shop.com",
            Some(&png(128)),
            Duration::ZERO,
        );
        assert_eq!(cached(&store, &Source::ALL, &request), None);
    }

    #[test]
    fn gravatar_and_site_icons_are_asked_unless_the_mail_failed_dmarc() {
        let store = Store::temp();
        let server = Server::start(&["gravatar.com", "shop.com"]);
        server.reply("/apple-touch-icon.png", Reply::ok(png(180)));
        let sources = [Source::Gravatar, Source::Website];
        let forged = ask("ana@shop.com", Authenticity::Fail);
        assert_eq!(picture(&store, &sources, &forged).unwrap(), None);
        assert_eq!(server.requests(), 0);
        // A domain with no DMARC policy can never pass: its icon still shows.
        let unknown = ask("ana@shop.com", Authenticity::Unknown);
        assert_eq!(
            picture(&store, &sources, &unknown)
                .unwrap()
                .map(|p| p.source),
            Some(Source::Website)
        );
        // A kept picture is shown on the same terms.
        kept(
            &store,
            Source::Gravatar,
            "bo@shop.com",
            Some(&png(128)),
            Duration::ZERO,
        );
        assert_eq!(
            cached(&store, &sources, &ask("bo@shop.com", Authenticity::Fail)),
            None
        );
        for authenticity in [Authenticity::Unknown, Authenticity::Pass] {
            assert_eq!(
                cached(&store, &sources, &ask("bo@shop.com", authenticity)).map(|p| p.source),
                Some(Source::Gravatar)
            );
        }
    }

    #[test]
    fn a_brand_logo_is_only_asked_for_mail_that_passed_dmarc() {
        let store = Store::temp();
        let server = Server::start(&["shop.com"]);
        crate::dns::answers::set_txt("_dmarc.shop.com", Some(&["v=DMARC1; p=reject"]));
        crate::dns::answers::set_txt(
            "default._bimi.shop.com",
            Some(&["v=BIMI1; l=https://shop.com/logo.svg"]),
        );
        server.reply(
            "/logo.svg",
            Reply::ok(&br#"<?xml version="1.0"?><!DOCTYPE svg><svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 4 4"><rect width="4" height="4"/></svg>"#[..]),
        );
        let unknown = ask("news@shop.com", Authenticity::Unknown);
        assert_eq!(
            picture(&store, &[Source::Business], &unknown).unwrap(),
            None
        );
        assert_eq!(server.requests(), 0);
        let passed = ask("news@shop.com", Authenticity::Pass);
        let found = picture(&store, &[Source::Business], &passed)
            .unwrap()
            .unwrap();
        assert_eq!(
            (found.kind, found.source),
            (ImageKind::Png, Source::Business)
        );
        assert_eq!(imagesize::blob_size(&found.bytes).unwrap().width, 128);
        assert_eq!(cached(&store, &[Source::Business], &passed), Some(found));
    }

    #[test]
    fn a_personal_providers_brand_logo_or_site_icon_never_stands_for_a_person() {
        let store = Store::temp();
        let server = Server::start(&["gmail.com", "gravatar.com"]);
        server.reply("/apple-touch-icon.png", Reply::ok(png(180)));
        let request = ask("ana@gmail.com", Authenticity::Pass);
        assert_eq!(
            picture(&store, &[Source::Business, Source::Website], &request).unwrap(),
            None
        );
        assert_eq!(server.requests(), 0);
    }

    #[test]
    fn google_is_asked_for_the_organisations_icon_and_its_404_is_a_miss() {
        let store = Store::temp();
        let server = Server::start(&["www.google.com"]);
        server.reply("/s2/favicons?domain=shop.co.uk&sz=128", Reply::ok(png(128)));
        let found = picture(
            &store,
            &[Source::Google],
            &ask("orders@news.shop.co.uk", Authenticity::Unknown),
        )
        .unwrap()
        .unwrap();
        assert_eq!((found.bytes, found.source), (png(128), Source::Google));
        let none = ask("ana@nothing.com", Authenticity::Unknown);
        assert_eq!(picture(&store, &[Source::Google], &none).unwrap(), None);
        for address in ["ana@gmail.com", "a@tracker-123.github.io"] {
            let request = ask(address, Authenticity::Unknown);
            assert_eq!(picture(&store, &[Source::Google], &request).unwrap(), None);
        }
        assert_eq!(server.requests(), 2);
    }

    // ---------------------------------------------------------- gravatar

    #[test]
    fn gravatar_is_asked_by_the_addresss_sha256_at_the_size_kept() {
        let store = Store::temp();
        let server = Server::start(&["gravatar.com"]);
        let path = format!("/avatar/{ANA_HASH}?s=128&d=404&r=g");
        server.reply(&path, Reply::ok(png(128)));
        let request = ask("Ana@Example.com", Authenticity::Pass);
        let found = picture(&store, &[Source::Gravatar], &request)
            .unwrap()
            .unwrap();
        assert_eq!((found.bytes, found.source), (png(128), Source::Gravatar));
        assert_eq!(server.asked(), [format!("gravatar.com{path}")]);
        // Kept: asked again without the network, also cache only.
        assert!(
            picture(&store, &[Source::Gravatar], &request)
                .unwrap()
                .is_some()
        );
        assert!(cached(&store, &[Source::Gravatar], &request).is_some());
        assert_eq!(server.requests(), 1);
    }

    #[test]
    fn no_picture_at_gravatar_is_kept_for_a_day() {
        let store = Store::temp();
        let server = Server::start(&["gravatar.com"]);
        let request = ask("ana@example.com", Authenticity::Pass);
        assert_eq!(
            picture(&store, &[Source::Gravatar], &request).unwrap(),
            None
        );
        assert_eq!(
            picture(&store, &[Source::Gravatar], &request).unwrap(),
            None
        );
        assert_eq!(server.requests(), 1);
        // A day on, it is asked again.
        kept(
            &store,
            Source::Gravatar,
            "ana@example.com",
            None,
            KEEP_NONE + Duration::from_secs(1),
        );
        assert_eq!(
            picture(&store, &[Source::Gravatar], &request).unwrap(),
            None
        );
        assert_eq!(server.requests(), 2);
    }

    #[test]
    fn a_transient_failure_is_an_error_and_is_not_kept() {
        let store = Store::temp();
        let server = Server::start(&["gravatar.com"]);
        server.reply(
            &format!("/avatar/{ANA_HASH}?s=128&d=404&r=g"),
            Reply::status(503),
        );
        let request = ask("ana@example.com", Authenticity::Pass);
        assert!(picture(&store, &[Source::Gravatar], &request).is_err());
        assert!(picture(&store, &[Source::Gravatar], &request).is_err());
        assert_eq!(server.requests(), 2);
        assert_eq!(cached(&store, &[Source::Gravatar], &request), None);
    }

    #[test]
    fn a_picture_kept_past_its_week_is_asked_for_again_and_shown_while_that_fails() {
        let store = Store::temp();
        let server = Server::start(&["gravatar.com"]);
        let path = format!("/avatar/{ANA_HASH}?s=128&d=404&r=g");
        let old = png(64);
        kept(
            &store,
            Source::Gravatar,
            "ana@example.com",
            Some(&old),
            KEEP_PICTURE - Duration::from_secs(60),
        );
        let request = ask("ana@example.com", Authenticity::Pass);
        assert_eq!(
            picture(&store, &[Source::Gravatar], &request)
                .unwrap()
                .unwrap()
                .bytes,
            old
        );
        assert_eq!(server.requests(), 0);

        kept(
            &store,
            Source::Gravatar,
            "ana@example.com",
            Some(&old),
            KEEP_PICTURE + Duration::from_secs(60),
        );
        assert_eq!(cached(&store, &[Source::Gravatar], &request), None);
        server.reply(&path, Reply::status(500));
        assert_eq!(
            picture(&store, &[Source::Gravatar], &request)
                .unwrap()
                .unwrap()
                .bytes,
            old
        );
        server.reply(&path, Reply::ok(png(128)));
        assert_eq!(
            picture(&store, &[Source::Gravatar], &request)
                .unwrap()
                .unwrap()
                .bytes,
            png(128)
        );
        assert_eq!(server.requests(), 2);
    }

    #[test]
    fn a_picture_dated_in_the_future_is_not_trusted_as_fresh() {
        let store = Store::temp();
        let key = Key::new(Source::Gravatar, "ana@example.com", 128);
        let kept = Kept {
            at_ms: now_ms() + 30 * 24 * 60 * 60 * 1000,
            picture: Some(STANDARD.encode(png(64))),
        };
        store.save(&key.picture, &kept).unwrap();
        let request = ask("ana@example.com", Authenticity::Pass);
        assert_eq!(cached(&store, &[Source::Gravatar], &request), None);
    }

    #[test]
    fn what_is_kept_is_checked_again_as_it_is_read() {
        let store = Store::temp();
        let request = ask("ana@example.com", Authenticity::Pass);
        for bytes in [&b"not an image"[..], &png(8)] {
            kept(
                &store,
                Source::Gravatar,
                "ana@example.com",
                Some(bytes),
                Duration::ZERO,
            );
            assert_eq!(cached(&store, &[Source::Gravatar], &request), None);
        }
    }

    // ---------------------------------------------------------- the order, asked

    #[test]
    fn the_first_source_with_a_picture_wins_and_misses_fall_through() {
        let store = Store::temp();
        let server = Server::start(&["gravatar.com", "shop.com"]);
        server.reply("shop.com/apple-touch-icon.png", Reply::ok(png(180)));
        let request = ask("ana@shop.com", Authenticity::Pass);
        let order = [Source::Gravatar, Source::Website];
        assert_eq!(
            picture(&store, &order, &request).unwrap().unwrap().source,
            Source::Website
        );
        // Both answers are kept: the miss at Gravatar too, so cache only finds the icon.
        assert_eq!(
            cached(&store, &order, &request).unwrap().source,
            Source::Website
        );
        let requests = server.requests();
        assert_eq!(
            picture(&store, &order, &request).unwrap().unwrap().source,
            Source::Website
        );
        assert_eq!(server.requests(), requests);
        // Turned the other way round, the icon is first.
        let order = [Source::Website, Source::Gravatar];
        assert_eq!(
            cached(&store, &order, &request).unwrap().source,
            Source::Website
        );
    }

    #[test]
    fn cache_only_waits_for_a_source_before_it_that_is_not_known_yet() {
        let store = Store::temp();
        kept(
            &store,
            Source::Website,
            "shop.com",
            Some(&png(180)),
            Duration::ZERO,
        );
        let request = ask("ana@shop.com", Authenticity::Pass);
        assert_eq!(
            cached(&store, &[Source::Gravatar, Source::Website], &request),
            None
        );
        kept(
            &store,
            Source::Gravatar,
            "ana@shop.com",
            None,
            Duration::ZERO,
        );
        assert!(cached(&store, &[Source::Gravatar, Source::Website], &request).is_some());
        assert_eq!(cached(&store, &[], &request), None);
    }

    #[test]
    fn a_failure_before_a_picture_found_later_still_gives_the_picture() {
        let store = Store::temp();
        let server = Server::start(&["gravatar.com", "shop.com"]);
        server.reply(
            &format!("/avatar/{}?s=128&d=404&r=g", hash_of("ana@shop.com")),
            Reply::status(429),
        );
        server.reply("shop.com/apple-touch-icon.png", Reply::ok(png(180)));
        let request = ask("ana@shop.com", Authenticity::Pass);
        let found = picture(&store, &[Source::Gravatar, Source::Website], &request).unwrap();
        assert_eq!(found.unwrap().source, Source::Website);
        // Gravatar was not answered, so cache only still waits for it.
        assert_eq!(
            cached(&store, &[Source::Gravatar, Source::Website], &request),
            None
        );
    }

    fn hash_of(address: &str) -> String {
        Sha256::digest(address.as_bytes())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    }

    // ---------------------------------------------------------- site icons

    #[test]
    fn a_site_icon_comes_from_the_best_link_on_its_home_page() {
        let store = Store::temp();
        let server = Server::start(&["shop.co.uk", "www.shop.co.uk", "cdn.shop.co.uk"]);
        server.reply("shop.co.uk/", Reply::redirect("https://www.shop.co.uk/"));
        server.reply(
            "www.shop.co.uk/",
            Reply::ok(
                r#"<html><head>
                <link rel="icon" href="/small.png" sizes="16x16">
                <link rel="icon" href="/mid.png" sizes="96x96">
                <link rel="shortcut icon" href="https://cdn.shop.co.uk/big.png" sizes="192x192">
                <link rel="stylesheet" href="/site.css">
                <link rel="icon" href="http://www.shop.co.uk/plain.png" sizes="512x512">
                </head></html>"#,
            ),
        );
        server.reply("cdn.shop.co.uk/big.png", Reply::ok(png(192)));
        server.reply("www.shop.co.uk/mid.png", Reply::ok(png(96)));
        let request = ask("orders@news.shop.co.uk", Authenticity::Pass);
        let found = picture(&store, &[Source::Website], &request)
            .unwrap()
            .unwrap();
        assert_eq!(found.bytes, png(192));
        assert!(
            !server
                .asked()
                .iter()
                .any(|a| a.ends_with("small.png") || a.ends_with("plain.png"))
        );
    }

    #[test]
    fn links_are_ranked_and_only_https_icons_kept() {
        let page = url::Url::parse("https://www.shop.com/en/").unwrap();
        let links = icon_links(
            r#"<link rel="icon" href="a.png">
            <link rel="ICON" type="image/svg+xml" href="/logo.svg">
            <link rel="apple-touch-icon" href="/touch.png">
            <link rel="icon" href="/tiny.png" sizes="32x32">
            <link rel="icon" href="/big.png" sizes="16x16 256x256">
            <link rel="icon" href="javascript:alert(1)">
            <link rel="icon" href="data:image/png;base64,AAAA">
            <link rel="icon" href="">
            <link rel="preload" href="/font.woff2">"#,
            &page,
        );
        let paths = |links: &[url::Url]| {
            links
                .iter()
                .map(|u| u.path().to_string())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            paths(&links.0),
            ["/logo.svg", "/big.png", "/touch.png", "/en/a.png"]
        );
        assert_eq!(paths(&links.1), ["/tiny.png"]);
        assert_eq!(largest_size("any"), Some(1024));
        assert_eq!(largest_size("32X32 bad 64x48"), Some(48));
        assert_eq!(largest_size("x"), None);
    }

    #[test]
    fn a_link_that_says_it_is_small_is_tried_after_the_favicon() {
        let store = Store::temp();
        let server = Server::start(&["shop.com"]);
        server.reply(
            "shop.com/",
            Reply::ok(r#"<link rel="icon" href="/brand.ico" sizes="32x32">"#),
        );
        server.reply("shop.com/brand.ico", Reply::ok(png(64)));
        let request = ask("news@shop.com", Authenticity::Pass);
        let found = picture(&store, &[Source::Website], &request)
            .unwrap()
            .unwrap();
        assert_eq!(found.bytes, png(64));
        let asked = server.asked();
        let at = |path: &str| asked.iter().position(|a| a.ends_with(path)).unwrap();
        assert!(at("/favicon.ico") < at("/brand.ico"));
    }

    #[test]
    fn a_favicon_ico_gives_its_largest_png() {
        let store = Store::temp();
        let server = Server::start(&["shop.com"]);
        server.reply(
            "/favicon.ico",
            Reply::ok(ico(&[(16, png(16)), (64, png(64)), (48, png(48))])),
        );
        let found = picture(
            &store,
            &[Source::Website],
            &ask("a@shop.com", Authenticity::Pass),
        )
        .unwrap()
        .unwrap();
        assert_eq!(found.bytes, png(64));
        assert_eq!(found.kind, ImageKind::Png);

        // An ICO of 32-bit BMPs alone gives its largest, drawn into a PNG: rows bottom up,
        // colours as BGRA, and one with no alpha at all taken as opaque.
        let bmp = |side: usize, bottom_blue: bool, alpha: u8| {
            let mut dib = Vec::new();
            for value in [40u32, side as u32, side as u32 * 2] {
                dib.extend(value.to_le_bytes());
            }
            dib.extend(1u16.to_le_bytes());
            dib.extend(32u16.to_le_bytes());
            dib.extend([0u8; 24]);
            for row in 0..side {
                let blue = (row == 0) == bottom_blue;
                let pixel = if blue {
                    [255, 0, 0, alpha]
                } else {
                    [0, 0, 255, alpha]
                };
                for _ in 0..side {
                    dib.extend(pixel);
                }
            }
            dib.extend(vec![0u8; side.div_ceil(32) * 4 * side]);
            dib
        };
        let store = Store::temp();
        let server = Server::start(&["bank.com"]);
        server.reply(
            "/favicon.ico",
            Reply::ok(ico(&[
                (16, bmp(16, true, 255)),
                (48, bmp(48, true, 0)),
                (32, bmp(32, true, 255)),
            ])),
        );
        let found = picture(
            &store,
            &[Source::Website],
            &ask("a@bank.com", Authenticity::Pass),
        )
        .unwrap()
        .unwrap();
        let drawn = resvg::tiny_skia::Pixmap::decode_png(&found.bytes).unwrap();
        assert_eq!((drawn.width(), drawn.height()), (48, 48));
        let (top, bottom) = (drawn.pixel(0, 0).unwrap(), drawn.pixel(0, 47).unwrap());
        assert_eq!((top.red(), top.blue(), top.alpha()), (255, 0, 255));
        assert_eq!((bottom.red(), bottom.blue(), bottom.alpha()), (0, 255, 255));
    }

    #[test]
    fn an_ico_of_palette_or_24_bit_bitmaps_is_drawn_with_its_mask() {
        // 32 by 32, bottom row blue and the rest red, its top-left pixel masked out.
        let side = 32;
        let dib = |bits: u16| {
            let mut dib = Vec::new();
            for value in [40u32, side as u32, side as u32 * 2] {
                dib.extend(value.to_le_bytes());
            }
            dib.extend(1u16.to_le_bytes());
            dib.extend(bits.to_le_bytes());
            dib.extend([0u8; 16]);
            dib.extend((if bits == 24 { 0u32 } else { 2 }).to_le_bytes());
            dib.extend([0u8; 4]);
            if bits != 24 {
                dib.extend([0, 0, 255, 0, 255, 0, 0, 0]);
            }
            let stride = (side * usize::from(bits)).div_ceil(32) * 4;
            for stored in 0..side {
                let blue = stored == 0;
                let mut row = match bits {
                    24 => [if blue { [255, 0, 0] } else { [0, 0, 255] }]
                        .repeat(side)
                        .concat(),
                    8 => vec![u8::from(blue); side],
                    4 => vec![if blue { 0x11 } else { 0 }; side / 2],
                    _ => vec![if blue { 0xff } else { 0 }; side / 8],
                };
                row.resize(stride, 0);
                dib.extend(row);
            }
            for stored in 0..side {
                dib.extend([if stored == side - 1 { 0x80 } else { 0 }, 0, 0, 0]);
            }
            dib
        };
        for bits in [1, 4, 8, 24] {
            let drawn = ico_bmp_png(&ico(&[(32, dib(bits))])).expect("drawn");
            let drawn = resvg::tiny_skia::Pixmap::decode_png(&drawn).unwrap();
            let (masked, top, bottom) = (
                drawn.pixel(0, 0).unwrap(),
                drawn.pixel(1, 0).unwrap(),
                drawn.pixel(1, 31).unwrap(),
            );
            assert_eq!(masked.alpha(), 0, "{bits} bits");
            assert_eq!(
                (top.red(), top.blue(), top.alpha()),
                (255, 0, 255),
                "{bits} bits"
            );
            assert_eq!(
                (bottom.red(), bottom.blue(), bottom.alpha()),
                (0, 255, 255),
                "{bits} bits"
            );
        }
    }

    #[test]
    fn a_site_svg_icon_is_drawn_and_a_tiny_or_broken_one_refused() {
        let store = Store::temp();
        let server = Server::start(&["shop.com"]);
        server.reply(
            "/",
            Reply::ok(r#"<link rel="icon" href="/i.svg"><link rel="icon" href="/t.png">"#),
        );
        server.reply(
            "/i.svg",
            Reply::ok(&b"<svg xmlns=\"http://www.w3.org/2000/svg\"><script/></svg>"[..]),
        );
        server.reply("/t.png", Reply::ok(png(16)));
        server.reply(
            "/apple-touch-icon.png",
            Reply::ok(&b"<html>not found</html>"[..]),
        );
        let request = ask("a@shop.com", Authenticity::Pass);
        assert_eq!(picture(&store, &[Source::Website], &request).unwrap(), None);
        server.reply(
            "/i.svg",
            Reply::ok(&br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 2 2"><circle cx="1" cy="1" r="1"/></svg>"#[..]),
        );
        let fresh = Store::temp();
        let found = picture(&fresh, &[Source::Website], &request)
            .unwrap()
            .unwrap();
        assert_eq!(imagesize::blob_size(&found.bytes).unwrap().width, 128);
    }

    #[test]
    fn a_site_that_could_not_be_asked_is_an_error_and_one_without_icons_a_kept_miss() {
        let store = Store::temp();
        let server = Server::start(&["shop.com"]);
        server.reply("/", Reply::status(502));
        let request = ask("a@shop.com", Authenticity::Pass);
        assert!(picture(&store, &[Source::Website], &request).is_err());
        server.reply("/", Reply::ok("<html></html>"));
        assert_eq!(picture(&store, &[Source::Website], &request).unwrap(), None);
        let requests = server.requests();
        assert_eq!(picture(&store, &[Source::Website], &request).unwrap(), None);
        assert_eq!(server.requests(), requests);
    }

    #[test]
    fn a_site_only_on_www_gives_its_icon_when_the_bare_domain_cannot_be_reached() {
        let store = Store::temp();
        let server = Server::start(&["www.shop.com"]);
        server.reply("/favicon.ico", Reply::ok(png(64)));
        let request = ask("news@t.shop.com", Authenticity::Pass);
        let found = picture(&store, &[Source::Website], &request)
            .unwrap()
            .unwrap();
        assert_eq!(found.bytes, png(64));
    }

    fn ico(images: &[(u8, Vec<u8>)]) -> Vec<u8> {
        let mut bytes = vec![0, 0, 1, 0];
        bytes.extend((images.len() as u16).to_le_bytes());
        let mut offset = 6 + 16 * images.len();
        for (side, image) in images {
            bytes.extend([*side, *side, 0, 0, 1, 0, 32, 0]);
            bytes.extend((image.len() as u32).to_le_bytes());
            bytes.extend((offset as u32).to_le_bytes());
            offset += image.len();
        }
        for (_, image) in images {
            bytes.extend(image);
        }
        bytes
    }

    #[test]
    fn broken_ico_files_give_nothing() {
        let good = ico(&[(32, png(32))]);
        assert!(ico_png(&good).is_some());
        let mut far = good.clone();
        far[18..22].copy_from_slice(&u32::MAX.to_le_bytes());
        let mut long = good.clone();
        long[14..18].copy_from_slice(&u32::MAX.to_le_bytes());
        let mut many = good.clone();
        many[4..6].copy_from_slice(&1000u16.to_le_bytes());
        let bmp = ico(&[(32, b"\x28\0\0\0 a bitmap".to_vec())]);
        for bad in [
            &far[..],
            &long,
            &many,
            &bmp,
            &good[..10],
            &[0, 0, 2, 0, 1, 0],
            &[],
        ] {
            assert_eq!(ico_png(bad), None);
        }
    }

    #[test]
    fn bitmaps_too_small_or_too_large_to_show_are_refused() {
        assert_eq!(showable(&png(32)), Some(ImageKind::Png));
        assert_eq!(showable(&png(31)), None);
        let mut huge = png(32);
        // The IHDR width and height, as a hostile server would claim them.
        huge[16..20].copy_from_slice(&40_000u32.to_be_bytes());
        huge[20..24].copy_from_slice(&40_000u32.to_be_bytes());
        assert_eq!(showable(&huge), None);
        assert_eq!(showable(b"GIF89a"), None);
    }

    // ---------------------------------------------------------- the store

    #[test]
    fn the_store_is_kept_under_its_caps_oldest_out_first() {
        let store = Store::temp();
        let start = SystemTime::now() - Duration::from_secs(3600);
        for n in 0..12u64 {
            let name = format!("av-{n:02}");
            store
                .save(
                    &name,
                    &Kept {
                        at_ms: 0,
                        picture: None,
                    },
                )
                .unwrap();
            store.set_written(&name, start + Duration::from_secs(n));
        }
        evict(&store, 12, u64::MAX);
        assert_eq!(store.records_by_age().len(), 12);
        evict(&store, 10, u64::MAX);
        let left: Vec<String> = store.records_by_age().into_iter().map(|(n, _)| n).collect();
        assert_eq!(
            left,
            (3..12).map(|n| format!("av-{n:02}")).collect::<Vec<_>>()
        );
        let size = store.records_by_age()[0].1;
        evict(&store, 100, size * 5);
        assert_eq!(store.records_by_age().len(), 4);
    }

    #[test]
    fn clearing_forgets_every_picture_and_miss() {
        let store = Store::temp();
        kept(
            &store,
            Source::Gravatar,
            "ana@example.com",
            Some(&png(64)),
            Duration::ZERO,
        );
        kept(&store, Source::Website, "example.com", None, Duration::ZERO);
        clear(&store);
        assert!(store.records_by_age().is_empty());
        assert_eq!(
            cached(
                &store,
                &Source::ALL,
                &ask("ana@example.com", Authenticity::Pass)
            ),
            None
        );
    }

    #[test]
    fn record_names_are_valid_and_hide_who_they_are_for() {
        let name = record_name(Source::Gravatar, "ana@example.com", 128);
        assert!(name.len() <= 64 && name.starts_with("av-"));
        assert!(!name.contains("ana"));
        assert_ne!(name, record_name(Source::Gravatar, "ana@example.com", 64));
        assert_ne!(name, record_name(Source::Website, "ana@example.com", 128));
    }
}
