//! Microsoft Exchange Web Services (EWS) provider for on-premise Exchange Server
//! (2013 SP1, 2016, 2019) over HTTPS with Basic authentication (`DOMAIN\user` or UPN).
//!
//! Features:
//! - Conversation threading via `FindConversation` + `GetConversationItems` (grouping
//!   related messages by Exchange `ConversationId`, with accurate `UnreadCount` and
//!   batch thread actions).
//! - Incremental Inbox sync via `SyncFolderItems` (advancing to tip on initial sync).
//! - Corporate directory / GAL autocomplete via `ResolveNames` (`ContactsActiveDirectory`).
//!
//! Security notes:
//! - Always connects over HTTPS (`tls::https_agent()`, strict certificate verification).
//! - Password is stored exclusively in the OS keychain (`secret_store`), never on disk or
//!   in logs/errors.
//! - All dynamic XML values are escaped via `xml_escape`; responses are parsed safely with
//!   `roxmltree` (no DTD/entity expansion).

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, anyhow, bail};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use chrono::DateTime;
use serde::{Deserialize, Serialize};

use crate::mail::{
    self, Attachment, Authenticity, Change, Changes, Draft, DraftGone, Label, Message, Met,
    Offline, Outgoing, Person, Provider, SavedDraft, SignedOut, Summary, View,
};
use crate::servers::is_host;
use crate::store::Store;

const KEYCHAIN_SERVICE: &str = "nimbra";
const KEYCHAIN_USER: &str = "ews-password";
const TIMEOUT: Duration = Duration::from_secs(30);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
/// Prefix distinguishing Exchange ConversationId thread keys from raw ItemId keys (e.g. drafts).
const CONV_PREFIX: &str = "conv:";
/// Prefix for EWS sync states generated after the archive/folder-label fix; older states
/// trigger a one-time `HistoryExpired` relist in `mailstore` to purge stale Inbox rows.
const SYNC_STATE_PREFIX: &str = "v3:";
/// Encrypted store record for subject-merged conversation groups.
const CONV_GROUPS_KEY: &str = "ews-conv-groups";
/// How long GAL (`ResolveNames`) answers stay cached in memory.
const GAL_CACHE_TTL: Duration = Duration::from_secs(600);
/// Largest inline `cid:` image embedded as a `data:` URI (2 MB).
const MAX_INLINE_IMAGE_BYTES: u64 = 2 * 1024 * 1024;
const MAX_INLINE_IMAGES_PER_MSG: usize = 12;

/// An Exchange EWS account's server configuration (password lives in the OS keychain).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Server {
    /// Hostname (e.g. `mailbox.symmetron.ru`) or full `https://` endpoint URL.
    pub host: String,
    /// Login username (`symmetron\Georgii.Kovalev` or `Georgii.Kovalev@symmetron.ru`).
    pub username: String,
}

impl Server {
    pub fn new(host: &str, username: &str) -> Self {
        let host = host
            .trim()
            .trim_start_matches("https://")
            .trim_start_matches("http://")
            .split('/')
            .next()
            .unwrap_or_default()
            .trim_end_matches('.')
            .to_ascii_lowercase();
        Self {
            host,
            username: username.trim().to_string(),
        }
    }

    pub fn check(&self) -> Result<()> {
        if self.host.is_empty() || !is_host(&self.host) {
            bail!(
                "“{}” is not a valid Exchange server host.",
                mail::sanitize(&self.host)
            );
        }
        if self.username.trim().is_empty() || self.username.chars().any(char::is_control) {
            bail!("The Exchange user name is empty or not valid.");
        }
        Ok(())
    }

    pub fn endpoint(&self) -> Result<String> {
        self.check()?;
        Ok(format!("https://{}/EWS/Exchange.asmx", self.host))
    }
}

fn key_user(account: &str) -> Result<String> {
    if !mail::is_account_id(account) {
        bail!("invalid account id");
    }
    Ok(if account.is_empty() {
        KEYCHAIN_USER.to_string()
    } else {
        format!("{KEYCHAIN_USER}:{account}")
    })
}

pub fn save_password(account: &str, password: &str) -> Result<()> {
    crate::secret_store::save(KEYCHAIN_SERVICE, &key_user(account)?, password)
        .context("saving the Exchange password to the keychain")
}

pub fn stored_password(account: &str) -> Result<Option<String>> {
    match crate::secret_store::load(KEYCHAIN_SERVICE, &key_user(account)?) {
        Ok(password) => Ok(Some(password)),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(error) => Err(error).context("reading the Exchange password from the keychain"),
    }
}

pub fn forget_password(account: &str) {
    if let Ok(user) = key_user(account) {
        crate::secret_store::forget(KEYCHAIN_SERVICE, &user);
    }
}

/// Verifies credentials against the Exchange EWS endpoint using a lightweight `GetFolder`.
pub fn check_login(server: &Server, password: &str) -> Result<()> {
    let client = Client::new(
        String::new(),
        String::new(),
        server.clone(),
        password.to_string(),
    );
    let body = r#"<m:GetFolder>
  <m:FolderShape><t:BaseShape>IdOnly</t:BaseShape></m:FolderShape>
  <m:FolderIds><t:DistinguishedFolderId Id="inbox"/></m:FolderIds>
</m:GetFolder>"#;
    let xml = client.soap(body)?;
    check_soap_ok(&xml)?;
    Ok(())
}

#[derive(Clone, Debug)]
struct FolderInfo {
    id: String,
    name: String,
}

pub struct Client {
    account_id: String,
    email: String,
    server: Server,
    auth_header: String,
    agent: ureq::Agent,
    writes: AtomicU64,
    folders: Mutex<Option<Vec<FolderInfo>>>,
    /// Distinguished folder real IDs (inbox, archive, etc.) cached after lookup.
    system_ids: Mutex<HashMap<String, String>>,
    /// Cached item IDs per conversation thread key (`conv:<ConversationId>`).
    conv_items: Mutex<HashMap<String, Vec<String>>>,
    /// Reverse lookup: raw EWS `ItemId` -> canonical conversation key (`conv:<PrimaryId>`).
    item_to_conv: Mutex<HashMap<String, String>>,
    /// When multiple Exchange conversations share the same normalized subject, maps the
    /// primary thread key (`conv:<PrimaryId>`) to all merged raw `ConversationId`s.
    conv_groups: Mutex<HashMap<String, Vec<String>>>,
    /// Reverse lookup: raw `ConversationId` -> canonical thread key (`conv:<PrimaryId>`).
    conv_alias: Mutex<HashMap<String, String>>,
    /// Cached sender `(display_name, email_address)` per conversation thread key (`conv:<id>`).
    conv_sender: Mutex<HashMap<String, (String, String)>>,
    /// Account's encrypted store, for persisting `conv_groups` across restarts.
    store: Mutex<Option<Arc<Store>>>,
    /// In-memory cache of `ResolveNames` (GAL) queries.
    gal_cache: Mutex<HashMap<String, (Instant, Vec<Person>)>>,
}

impl Client {
    pub fn new(account_id: String, email: String, server: Server, password: String) -> Self {
        let raw = format!("{}:{password}", server.username);
        let auth_header = format!("Basic {}", STANDARD.encode(raw.as_bytes()));
        let agent = crate::tls::https_agent()
            .https_only(true)
            .redirects(2)
            .timeout_connect(CONNECT_TIMEOUT)
            .timeout(TIMEOUT)
            .build();
        Self {
            account_id,
            email,
            server,
            auth_header,
            agent,
            writes: AtomicU64::new(0),
            folders: Mutex::new(None),
            system_ids: Mutex::new(HashMap::new()),
            conv_items: Mutex::new(HashMap::new()),
            item_to_conv: Mutex::new(HashMap::new()),
            conv_groups: Mutex::new(HashMap::new()),
            conv_alias: Mutex::new(HashMap::new()),
            conv_sender: Mutex::new(HashMap::new()),
            store: Mutex::new(None),
            gal_cache: Mutex::new(HashMap::new()),
        }
    }

    fn bump_writes(&self) {
        self.writes.fetch_add(1, Ordering::Relaxed);
    }

    fn soap(&self, inner_body: &str) -> Result<String> {
        let endpoint = self.server.endpoint()?;
        let envelope = format!(
            r#"<?xml version="1.0" encoding="utf-8"?>
<soap:Envelope xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance"
               xmlns:m="http://schemas.microsoft.com/exchange/services/2006/messages"
               xmlns:t="http://schemas.microsoft.com/exchange/services/2006/types"
               xmlns:soap="http://schemas.xmlsoap.org/soap/envelope/">
  <soap:Header>
    <t:RequestServerVersion Version="Exchange2013_SP1"/>
  </soap:Header>
  <soap:Body>
    {inner_body}
  </soap:Body>
</soap:Envelope>"#
        );
        let response = self
            .agent
            .post(&endpoint)
            .set("Content-Type", "text/xml; charset=utf-8")
            .set("Authorization", &self.auth_header)
            .send_string(&envelope);
        match response {
            Ok(resp) => resp
                .into_string()
                .context("reading Exchange EWS response"),
            Err(ureq::Error::Status(401, _)) => Err(SignedOut {
                account: self.account_id.clone(),
            }
            .into()),
            Err(ureq::Error::Status(403, _)) => {
                bail!("Exchange refused access (HTTP 403). Check EWS permissions for your account.")
            }
            Err(ureq::Error::Status(code, resp)) => {
                let text = resp.into_string().unwrap_or_default();
                if let Some(msg) = soap_fault_message(&text) {
                    bail!("Exchange error (HTTP {code}): {}", mail::sanitize(&msg));
                }
                bail!("Exchange server returned HTTP {code}.");
            }
            Err(ureq::Error::Transport(err)) => {
                Err(anyhow!(Offline).context(format!("Exchange server unreachable: {err}")))
            }
        }
    }

    fn distinguished_folder_id(&self, distinguished: &str) -> Result<String> {
        if let Some(id) = self
            .system_ids
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(distinguished)
            .cloned()
        {
            return Ok(id);
        }
        let body = format!(
            r#"<m:GetFolder>
  <m:FolderShape><t:BaseShape>IdOnly</t:BaseShape></m:FolderShape>
  <m:FolderIds><t:DistinguishedFolderId Id="{distinguished}"/></m:FolderIds>
</m:GetFolder>"#
        );
        let xml = self.soap(&body)?;
        check_soap_ok(&xml)?;
        let doc = roxmltree::Document::parse(&xml).context("parsing Exchange folder XML")?;
        let id = doc
            .descendants()
            .find(|n| n.has_tag_name("FolderId"))
            .and_then(|n| n.attribute("Id"))
            .map(str::to_string)
            .ok_or_else(|| anyhow!("Exchange did not return folder id for {distinguished}"))?;
        self.system_ids
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(distinguished.to_string(), id.clone());
        Ok(id)
    }

    /// Resolves the Archive folder's real Exchange `FolderId`, creating one if the mailbox
    /// has neither a built-in `archive` distinguished folder nor an `Archive`/`Архив` folder.
    fn archive_folder_id(&self) -> Result<String> {
        if let Ok(id) = self.distinguished_folder_id("archive") {
            return Ok(id);
        }
        let folders = self.user_folders()?;
        if let Some(f) = folders
            .iter()
            .find(|f| f.name.eq_ignore_ascii_case("Archive") || f.name == "Архив")
        {
            self.system_ids
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert("archive".to_string(), f.id.clone());
            return Ok(f.id.clone());
        }
        let created = self.create_label("Archive")?;
        self.system_ids
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert("archive".to_string(), created.id.clone());
        Ok(created.id)
    }

    /// Resolves or creates an Archive folder XML snippet.
    fn archive_folder_xml(&self) -> Result<String> {
        let id = self.archive_folder_id()?;
        Ok(format!(r#"<t:FolderId Id="{}"/>"#, xml_escape(&id)))
    }

    /// Maps real Exchange `FolderId`s to Nimbra label tags (`INBOX`, `ARCHIVE`, `SENT`,
    /// `DRAFT`, `TRASH`, `SPAM`, or custom folder IDs).
    fn folder_label_map(&self) -> HashMap<String, String> {
        // Ensure core system folders are resolved (cached after first lookup).
        let _ = self.distinguished_folder_id("inbox");
        let _ = self.archive_folder_id();
        let _ = self.distinguished_folder_id("sentitems");
        let _ = self.distinguished_folder_id("drafts");
        let _ = self.distinguished_folder_id("deleteditems");
        let _ = self.distinguished_folder_id("junkemail");

        let mut map = HashMap::new();
        // Custom user folders first so system roles (e.g. fallback Archive folder) win.
        if let Some(folders) = self
            .folders
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
        {
            for f in folders {
                map.insert(f.id.clone(), f.id);
            }
        }
        let sys = self
            .system_ids
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        for (dist, tag) in [
            ("inbox", "INBOX"),
            ("archive", "ARCHIVE"),
            ("sentitems", "SENT"),
            ("drafts", "DRAFT"),
            ("deleteditems", "TRASH"),
            ("junkemail", "SPAM"),
        ] {
            if let Some(id) = sys.get(dist) {
                map.insert(id.clone(), tag.to_string());
            }
        }
        map
    }

    /// Returns the Nimbra label tag for an Exchange `ParentFolderId`, refreshing the folder
    /// cache once if the ID is not yet known.
    fn resolve_folder_label(&self, folder_id: &str, map: &mut HashMap<String, String>) -> Option<String> {
        if let Some(label) = map.get(folder_id) {
            return Some(label.clone());
        }
        // Unknown folder id: refresh custom folder list once in case a folder was added.
        *self
            .folders
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = None;
        if let Ok(folders) = self.user_folders() {
            for f in folders {
                map.entry(f.id.clone()).or_insert(f.id);
            }
        }
        map.get(folder_id).cloned()
    }

    fn user_folders(&self) -> Result<Vec<FolderInfo>> {
        if let Some(cached) = self
            .folders
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
        {
            return Ok(cached);
        }
        let body = r#"<m:FindFolder Traversal="Deep">
  <m:FolderShape>
    <t:BaseShape>Default</t:BaseShape>
  </m:FolderShape>
  <m:IndexedPageFolderView MaxEntriesReturned="200" Offset="0" BasePoint="Beginning"/>
  <m:ParentFolderIds>
    <t:DistinguishedFolderId Id="msgfolderroot"/>
  </m:ParentFolderIds>
</m:FindFolder>"#;
        let xml = self.soap(body)?;
        check_soap_ok(&xml)?;
        let doc = roxmltree::Document::parse(&xml).context("parsing Exchange FindFolder XML")?;

        let mut system = HashMap::new();
        for d in [
            "inbox",
            "sentitems",
            "drafts",
            "deleteditems",
            "junkemail",
            "outbox",
            "archive",
        ] {
            if let Ok(id) = self.distinguished_folder_id(d) {
                system.insert(id, d);
            }
        }

        let mut list = Vec::new();
        for node in doc.descendants().filter(|n| n.has_tag_name("Folder")) {
            let class = child_text(node, "FolderClass").unwrap_or_default();
            if !class.is_empty() && !class.starts_with("IPF.Note") {
                continue;
            }
            let Some(id) = node
                .children()
                .find(|c| c.has_tag_name("FolderId"))
                .and_then(|c| c.attribute("Id"))
            else {
                continue;
            };
            if system.contains_key(id) {
                continue;
            }
            let Some(name) = child_text(node, "DisplayName") else {
                continue;
            };
            if name.trim().is_empty() {
                continue;
            }
            list.push(FolderInfo {
                id: id.to_string(),
                name,
            });
        }
        *self
            .folders
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(list.clone());
        Ok(list)
    }

    fn folder_xml_for(&self, view: View, label_id: Option<&str>) -> Result<(&'static str, String)> {
        let base = view.base();
        let (label_tag, xml) = match base {
            View::Inbox | View::Primary => (
                "INBOX",
                r#"<t:DistinguishedFolderId Id="inbox"/>"#.to_string(),
            ),
            View::Sent => (
                "SENT",
                r#"<t:DistinguishedFolderId Id="sentitems"/>"#.to_string(),
            ),
            View::Drafts => (
                "DRAFT",
                r#"<t:DistinguishedFolderId Id="drafts"/>"#.to_string(),
            ),
            View::Trash => (
                "TRASH",
                r#"<t:DistinguishedFolderId Id="deleteditems"/>"#.to_string(),
            ),
            View::Spam => (
                "SPAM",
                r#"<t:DistinguishedFolderId Id="junkemail"/>"#.to_string(),
            ),
            View::Done => ("ARCHIVE", self.archive_folder_xml()?),
            View::AllMail | View::Starred | View::Search => (
                "INBOX",
                r#"<t:DistinguishedFolderId Id="inbox"/>"#.to_string(),
            ),
            View::Label(_) => {
                let id = label_id.ok_or_else(|| anyhow!("missing folder id"))?;
                (
                    "LABEL",
                    format!(r#"<t:FolderId Id="{}"/>"#, xml_escape(id)),
                )
            }
            _ => (
                "INBOX",
                r#"<t:DistinguishedFolderId Id="inbox"/>"#.to_string(),
            ),
        };
        Ok((label_tag, xml))
    }

    fn fetch_message_node(&self, id: &str, include_mime: bool) -> Result<String> {
        let mime_flag = if include_mime { "true" } else { "false" };
        let body = format!(
            r#"<m:GetItem>
  <m:ItemShape>
    <t:BaseShape>AllProperties</t:BaseShape>
    <t:IncludeMimeContent>{mime_flag}</t:IncludeMimeContent>
    <t:BodyType>HTML</t:BodyType>
  </m:ItemShape>
  <m:ItemIds>
    <t:ItemId Id="{}"/>
  </m:ItemIds>
</m:GetItem>"#,
            xml_escape(id)
        );
        let xml = self.soap(&body)?;
        check_soap_ok(&xml)?;
        Ok(xml)
    }

    /// Fetches all items in one or more Exchange conversations via `GetConversationItems`.
    fn fetch_conversations_items(
        &self,
        conv_ids: &[String],
        base_shape: &str,
        ignore_deleted: bool,
    ) -> Result<String> {
        let convs_xml: String = conv_ids
            .iter()
            .map(|id| {
                format!(
                    r#"<t:Conversation><t:ConversationId Id="{}"/></t:Conversation>"#,
                    xml_escape(id)
                )
            })
            .collect();
        let body_type = if base_shape == "AllProperties" {
            "<t:BodyType>HTML</t:BodyType>"
        } else {
            ""
        };
        let extra_props = if base_shape == "IdOnly" {
            r#"<t:AdditionalProperties>
      <t:FieldURI FieldURI="item:ParentFolderId"/>
      <t:FieldURI FieldURI="item:ConversationId"/>
    </t:AdditionalProperties>"#
        } else if base_shape == "Default" {
            r#"<t:AdditionalProperties>
      <t:FieldURI FieldURI="item:ParentFolderId"/>
      <t:FieldURI FieldURI="message:IsRead"/>
      <t:FieldURI FieldURI="item:HasAttachments"/>
      <t:FieldURI FieldURI="item:Flag"/>
      <t:FieldURI FieldURI="item:Preview"/>
      <t:FieldURI FieldURI="item:ConversationId"/>
    </t:AdditionalProperties>"#
        } else {
            ""
        };
        let ignore_xml = if ignore_deleted {
            r#"<m:FoldersToIgnore>
    <t:DistinguishedFolderId Id="deleteditems"/>
  </m:FoldersToIgnore>"#
        } else {
            ""
        };
        let body = format!(
            r#"<m:GetConversationItems>
  <m:ItemShape>
    <t:BaseShape>{base_shape}</t:BaseShape>
    {body_type}
    {extra_props}
  </m:ItemShape>
  {ignore_xml}
  <m:SortOrder>DateOrderAscending</m:SortOrder>
  <m:Conversations>
    {convs_xml}
  </m:Conversations>
</m:GetConversationItems>"#
        );
        let xml = self.soap(&body)?;
        check_soap_ok(&xml)?;
        Ok(xml)
    }

    fn group_conv_ids(&self, thread_key: &str, primary_conv_id: &str) -> Vec<String> {
        self.conv_groups
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(thread_key)
            .filter(|v| !v.is_empty())
            .cloned()
            .unwrap_or_else(|| vec![primary_conv_id.to_string()])
    }

    /// Always fetches fresh item IDs together with their current `ParentFolderId` label.
    fn fetch_thread_items_with_folders(
        &self,
        id: &str,
        ignore_deleted: bool,
    ) -> Result<Vec<(String, Option<String>)>> {
        let Some(conv_id) = id.strip_prefix(CONV_PREFIX) else {
            let xml = self.fetch_message_node(id, false)?;
            let doc = roxmltree::Document::parse(&xml)?;
            let mut folder_map = self.folder_label_map();
            let items = doc
                .descendants()
                .filter(|n| is_mail_node(*n))
                .filter_map(|n| {
                    let iid = item_id(n)?;
                    let label = parent_folder_id(n)
                        .and_then(|fid| self.resolve_folder_label(&fid, &mut folder_map));
                    Some((iid, label))
                })
                .collect();
            return Ok(items);
        };
        let conv_ids = self.group_conv_ids(id, conv_id);
        let xml = self.fetch_conversations_items(&conv_ids, "IdOnly", ignore_deleted)?;
        let doc = roxmltree::Document::parse(&xml)?;
        let mut folder_map = self.folder_label_map();
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        for node in doc.descendants().filter(|n| is_mail_node(*n)) {
            if let Some(iid) = item_id(node)
                && seen.insert(iid.clone())
            {
                let label = parent_folder_id(node)
                    .and_then(|fid| self.resolve_folder_label(&fid, &mut folder_map));
                out.push((iid, label));
            }
        }
        let ids: Vec<String> = out.iter().map(|(i, _)| i.clone()).collect();
        if !ids.is_empty() {
            self.remember_conv_items(id, ids);
        }
        Ok(out)
    }

    /// Executes an EWS `MoveItem` SOAP call, updating `item_to_conv` with any newly assigned
    /// `ItemId`s and invalidating `conv_items` for `thread_id`.
    /// Returns `Ok(moved_count)` (or `Err(DraftGone)` if every item was `ErrorItemNotFound`).
    fn move_items(
        &self,
        thread_id: &str,
        items: &[String],
        dest_folder_xml: &str,
        action_name: &str,
    ) -> Result<usize> {
        if items.is_empty() {
            return Ok(0);
        }
        let body = format!(
            r#"<m:MoveItem>
  <m:ToFolderId>{dest_folder_xml}</m:ToFolderId>
  <m:ItemIds>{}</m:ItemIds>
</m:MoveItem>"#,
            item_ids_xml(items)
        );
        let xml = self.soap(&body)?;
        // Always invalidate cached item IDs for this thread: MoveItem changes ItemIds on Exchange.
        self.conv_items
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(thread_id);

        if let Some(fault) = soap_fault_message(&xml) {
            eprintln!("nimbra: EWS MoveItem ({action_name}) fault: {fault}");
            bail!("Exchange fault: {}", mail::sanitize(&fault));
        }

        let (moved_new_ids, success_count, not_found_count, first_err) =
            parse_move_item_responses(&xml)?;

        // Keep old IDs in `item_to_conv` (for SyncFolderItems <Delete>) and record new IDs too.
        if !moved_new_ids.is_empty() && thread_id.starts_with(CONV_PREFIX) {
            let mut rev = self
                .item_to_conv
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if rev.len() > 8000 {
                rev.clear();
            }
            for new_id in &moved_new_ids {
                rev.insert(new_id.clone(), thread_id.to_string());
            }
        }

        if let Some((code, text)) = first_err {
            eprintln!("nimbra: EWS MoveItem ({action_name}) error ({code}): {text}");
            if success_count == 0 {
                bail!(
                    "Exchange error ({}): {}",
                    mail::sanitize(&code),
                    mail::sanitize(&text)
                );
            }
        }
        if not_found_count > 0 {
            eprintln!(
                "nimbra: EWS MoveItem ({action_name}): {not_found_count} item(s) not found, {success_count} moved",
            );
            if success_count == 0 {
                return Err(DraftGone.into());
            }
        }
        self.bump_writes();
        Ok(success_count)
    }

    /// Resolves all item IDs belonging to thread key `id` (either `conv:<ConversationId>` or a raw `ItemId`).
    fn resolve_thread_items(&self, id: &str) -> Result<Vec<String>> {
        let Some(conv_id) = id.strip_prefix(CONV_PREFIX) else {
            return Ok(vec![id.to_string()]);
        };
        if let Some(cached) = self
            .conv_items
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(id)
            .filter(|v| !v.is_empty())
            .cloned()
        {
            return Ok(cached);
        }
        let conv_ids = self.group_conv_ids(id, conv_id);
        let xml = self.fetch_conversations_items(&conv_ids, "IdOnly", true)?;
        let doc = roxmltree::Document::parse(&xml)?;
        let mut ids = Vec::new();
        for node in doc.descendants().filter(|n| is_mail_node(*n)) {
            if let Some(item) = item_id(node)
                && !ids.contains(&item)
            {
                ids.push(item);
            }
        }
        if !ids.is_empty() {
            self.remember_conv_items(id, ids.clone());
        }
        Ok(ids)
    }

    fn canonical_key(&self, key: &str) -> String {
        if let Some(raw) = key.strip_prefix(CONV_PREFIX) {
            if let Some(canon) = self
                .conv_alias
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .get(raw)
                .cloned()
            {
                return canon;
            }
        }
        key.to_string()
    }

    fn resolve_items_to_conv_keys(&self, item_ids: &[String]) -> HashMap<String, String> {
        let mut resolved = HashMap::new();
        let mut missing = Vec::new();
        {
            let map = self
                .item_to_conv
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            for id in item_ids {
                if let Some(conv_key) = map.get(id) {
                    resolved.insert(id.clone(), self.canonical_key(conv_key));
                } else if !missing.contains(id) {
                    missing.push(id.clone());
                }
            }
        }
        if missing.is_empty() {
            return resolved;
        }
        for chunk in missing.chunks(50) {
            let ids_xml = item_ids_xml(chunk);
            let body = format!(
                r#"<m:GetItem>
  <m:ItemShape>
    <t:BaseShape>IdOnly</t:BaseShape>
    <t:AdditionalProperties>
      <t:FieldURI FieldURI="item:ConversationId"/>
    </t:AdditionalProperties>
  </m:ItemShape>
  <m:ItemIds>{ids_xml}</m:ItemIds>
</m:GetItem>"#
            );
            let Ok(xml) = self.soap(&body) else {
                continue;
            };
            let Ok(doc) = roxmltree::Document::parse(&xml) else {
                continue;
            };
            let mut rev = self
                .item_to_conv
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if rev.len() > 8000 {
                rev.clear();
            }
            for node in doc.descendants().filter(|n| is_mail_node(*n)) {
                if let (Some(iid), Some(ckey)) = (item_id(node), conversation_key(node)) {
                    let canon = self.canonical_key(&ckey);
                    rev.insert(iid.clone(), canon.clone());
                    resolved.insert(iid, canon);
                }
            }
        }
        resolved
    }

    fn remember_conv_items(&self, conv_key: &str, ids: Vec<String>) {
        if ids.is_empty() {
            return;
        }
        {
            let mut rev = self
                .item_to_conv
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if rev.len() > 8000 {
                rev.clear();
            }
            for item in &ids {
                rev.insert(item.clone(), conv_key.to_string());
            }
        }
        let mut map = self
            .conv_items
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if map.len() > 2000 {
            map.clear();
        }
        map.insert(conv_key.to_string(), ids);
    }

    fn remember_conv_group(&self, conv_key: &str, raw_conv_ids: Vec<String>) {
        if raw_conv_ids.len() <= 1 {
            return;
        }
        {
            let mut alias = self
                .conv_alias
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            for raw in &raw_conv_ids {
                alias.insert(raw.clone(), conv_key.to_string());
            }
        }
        let snapshot = {
            let mut map = self
                .conv_groups
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if map.get(conv_key) == Some(&raw_conv_ids) {
                return;
            }
            if map.len() > 2000 {
                map.clear();
            }
            map.insert(conv_key.to_string(), raw_conv_ids);
            map.clone()
        };
        if let Some(store) = self
            .store
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
        {
            store.save_soon(CONV_GROUPS_KEY, snapshot);
        }
    }

    /// Batch-fetches inline `cid:` attachments referenced in `msg.html` and embeds them as
    /// `data:<mime>;base64,...` URIs so corporate screenshots and signatures render cleanly.
    fn resolve_inline_images(&self, msg: &mut Message, inline: &[(String, String, String)]) {
        if inline.is_empty() || msg.html.is_none() {
            return;
        }
        let ids_xml: String = inline
            .iter()
            .take(MAX_INLINE_IMAGES_PER_MSG)
            .map(|(att_id, _, _)| format!(r#"<t:AttachmentId Id="{}"/>"#, xml_escape(att_id)))
            .collect();
        let body = format!(
            r#"<m:GetAttachment>
  <m:AttachmentIds>{ids_xml}</m:AttachmentIds>
</m:GetAttachment>"#
        );
        let Ok(xml) = self.soap(&body) else {
            return;
        };
        let Ok(doc) = roxmltree::Document::parse(&xml) else {
            return;
        };
        let mut by_id: HashMap<String, String> = HashMap::new();
        for att in doc.descendants().filter(|n| n.has_tag_name("FileAttachment")) {
            let Some(att_id) = att
                .children()
                .find(|c| c.has_tag_name("AttachmentId"))
                .and_then(|c| c.attribute("Id"))
            else {
                continue;
            };
            if let Some(content) = child_text(att, "Content") {
                let cleaned: String = content.chars().filter(|c| !c.is_whitespace()).collect();
                by_id.insert(att_id.to_string(), cleaned);
            }
        }
        if let Some(html) = &mut msg.html {
            for (att_id, cid, mime) in inline.iter().take(MAX_INLINE_IMAGES_PER_MSG) {
                if let Some(b64) = by_id.get(att_id) {
                    let data_uri = format!("data:{mime};base64,{b64}");
                    let needle = format!("cid:{cid}");
                    if html.contains(&needle) {
                        *html = html.replace(&needle, &data_uri);
                    } else {
                        let lower_needle = format!("cid:{}", cid.to_ascii_lowercase());
                        if html.contains(&lower_needle) {
                            *html = html.replace(&lower_needle, &data_uri);
                        }
                    }
                }
            }
        }
    }

    /// Lists conversations in a folder via EWS `FindConversation`, additionally merging
    /// conversations that share the same normalized subject (e.g. without `Re:` / `Fwd:` / `Ответ:`).
    fn list_conversations(
        &self,
        folder_xml: &str,
        effective_label: &str,
        limit: usize,
        offset: usize,
    ) -> Result<(Vec<Summary>, Option<String>)> {
        let body = format!(
            r#"<m:FindConversation>
  <m:IndexedPageItemView MaxEntriesReturned="{limit}" Offset="{offset}" BasePoint="Beginning"/>
  <m:SortOrder>
    <t:FieldOrder Order="Descending">
      <t:FieldURI FieldURI="conversation:LastDeliveryTime"/>
    </t:FieldOrder>
  </m:SortOrder>
  <m:ParentFolderId>
    {folder_xml}
  </m:ParentFolderId>
</m:FindConversation>"#
        );
        let xml = self.soap(&body)?;
        check_soap_ok(&xml)?;
        let doc = roxmltree::Document::parse(&xml).context("parsing Exchange FindConversation")?;
        let mut raw_count = 0usize;
        let mut parsed = Vec::new();
        for node in doc.descendants().filter(|n| n.has_tag_name("Conversation")) {
            raw_count += 1;
            if let Some((summary, items)) = parse_conversation(node, effective_label) {
                parsed.push((summary, items));
            }
        }
        let existing_alias = self
            .conv_alias
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        let merged = merge_by_subject(parsed, effective_label, &existing_alias);
        let mut rows = Vec::with_capacity(merged.len());
        for (summary, items, conv_ids) in merged {
            self.remember_conv_items(&summary.id, items);
            self.remember_conv_group(&summary.id, conv_ids);
            rows.push(summary);
        }
        // Batch-resolve sender email addresses for Exchange conversations so avatars,
        // email-domain rules, and "Create rule…" work without opening each thread first.
        self.fill_conversation_senders(&mut rows);
        let next = if raw_count >= limit {
            Some((offset + raw_count).to_string())
        } else {
            None
        };
        Ok((rows, next))
    }

    /// Populates `sender_address` (and `brand_domain`) on `FindConversation` summaries via
    /// cached values or one batched `GetItem` (`IdOnly` + `message:From`) SOAP call.
    fn fill_conversation_senders(&self, rows: &mut [Summary]) {
        let mut need: Vec<(usize, String)> = Vec::new();
        {
            let senders = self
                .conv_sender
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            let conv_items = self
                .conv_items
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            for (idx, row) in rows.iter_mut().enumerate() {
                if !row.sender_address.is_empty() {
                    continue;
                }
                if let Some((name, addr)) = senders.get(&row.id) {
                    if !addr.is_empty() {
                        row.sender_address = addr.clone();
                        row.senders = vec![addr.to_ascii_lowercase()];
                        if row.sender.is_empty() && !name.is_empty() {
                            row.sender = name.clone();
                        }
                        continue;
                    }
                }
                if let Some(newest_item) = conv_items.get(&row.id).and_then(|v| v.last()) {
                    need.push((idx, newest_item.clone()));
                }
            }
        }
        if need.is_empty() {
            return;
        }
        let item_ids: Vec<String> = need.iter().map(|(_, iid)| iid.clone()).collect();
        let mut resolved: HashMap<String, Person> = HashMap::new();
        for chunk in item_ids.chunks(50) {
            let ids_xml = item_ids_xml(chunk);
            let body = format!(
                r#"<m:GetItem>
  <m:ItemShape>
    <t:BaseShape>IdOnly</t:BaseShape>
    <t:AdditionalProperties>
      <t:FieldURI FieldURI="message:From"/>
    </t:AdditionalProperties>
  </m:ItemShape>
  <m:ItemIds>{ids_xml}</m:ItemIds>
</m:GetItem>"#
            );
            let Ok(xml) = self.soap(&body) else {
                continue;
            };
            let Ok(doc) = roxmltree::Document::parse(&xml) else {
                continue;
            };
            for node in doc.descendants().filter(|n| is_mail_node(*n)) {
                if let Some(iid) = item_id(node)
                    && let Some(from) = node
                        .children()
                        .find(|c| c.has_tag_name("From"))
                        .and_then(parse_mailbox)
                    && !from.address.is_empty()
                {
                    resolved.insert(iid, from);
                }
            }
        }
        if resolved.is_empty() {
            return;
        }
        let mut cache = self
            .conv_sender
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if cache.len() > 3000 {
            cache.clear();
        }
        for (idx, iid) in need {
            if let Some(person) = resolved.get(&iid) {
                let row = &mut rows[idx];
                row.sender_address = person.address.clone();
                row.senders = vec![person.address.to_ascii_lowercase()];
                if row.sender.is_empty() && !person.name.is_empty() {
                    row.sender = person.name.clone();
                }
                cache.insert(row.id.clone(), (person.name.clone(), person.address.clone()));
            }
        }
    }

    fn build_message_xml(&self, outgoing: &Outgoing) -> String {
        let subject = xml_escape(&outgoing.subject);
        let (body_type, body_content) = match &outgoing.html {
            Some(html) if !html.trim().is_empty() => ("HTML", html.as_str()),
            _ => ("Text", outgoing.body.as_str()),
        };
        let to_xml = recipients_xml("ToRecipients", &outgoing.to);
        let cc_xml = recipients_xml("CcRecipients", &outgoing.cc);
        let bcc_xml = recipients_xml("BccRecipients", &outgoing.bcc);
        // Exchange XSD (types.xsd): <t:InReplyTo> belongs to ItemType and MUST precede
        // MessageType elements such as <t:ToRecipients>, while <t:References> follows them.
        let in_reply_to = outgoing
            .reply
            .as_ref()
            .filter(|r| !r.message_id.is_empty())
            .map(|r| format!("<t:InReplyTo>{}</t:InReplyTo>", xml_escape(&r.message_id)))
            .unwrap_or_default();
        let references = outgoing
            .reply
            .as_ref()
            .filter(|r| !r.references.is_empty())
            .map(|r| {
                format!(
                    "<t:References>{}</t:References>",
                    xml_escape(&r.references.join(" "))
                )
            })
            .unwrap_or_default();
        format!(
            r#"<t:Message>
      <t:Subject>{subject}</t:Subject>
      <t:Body BodyType="{body_type}">{}</t:Body>
      {in_reply_to}
      {to_xml}
      {cc_xml}
      {bcc_xml}
      {references}
    </t:Message>"#,
            xml_escape(body_content)
        )
    }

    fn attach_files(&self, item_id: &str, outgoing: &Outgoing) -> Result<()> {
        let mut all_files: Vec<(String, String, Vec<u8>)> = outgoing
            .files
            .iter()
            .map(|f| (f.name.clone(), f.mime.clone(), f.bytes.clone()))
            .collect();
        for kept in &outgoing.kept {
            if let Ok(bytes) = self.download(&kept.message_id, &kept.attachment_id) {
                all_files.push((kept.name.clone(), kept.mime.clone(), bytes));
            }
        }
        if all_files.is_empty() {
            return Ok(());
        }
        let mut attachments_xml = String::new();
        for (name, mime, bytes) in all_files {
            attachments_xml.push_str(&format!(
                r#"<t:FileAttachment>
        <t:Name>{}</t:Name>
        <t:ContentType>{}</t:ContentType>
        <t:Content>{}</t:Content>
      </t:FileAttachment>"#,
                xml_escape(&name),
                xml_escape(&mime),
                STANDARD.encode(&bytes)
            ));
        }
        let body = format!(
            r#"<m:CreateAttachment>
  <m:ParentItemId Id="{}"/>
  <m:Attachments>
    {attachments_xml}
  </m:Attachments>
</m:CreateAttachment>"#,
            xml_escape(item_id)
        );
        let xml = self.soap(&body)?;
        check_soap_ok(&xml)?;
        Ok(())
    }
}

impl Provider for Client {
    fn profile(&self) -> Result<(String, String)> {
        let state = self.sync_inbox_to_tip()?;
        Ok((self.email.clone(), state))
    }

    fn writes(&self) -> u64 {
        self.writes.load(Ordering::Relaxed)
    }

    fn forget_rows(&self) {
        *self
            .folders
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = None;
        self.system_ids
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
        self.conv_items
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
        self.item_to_conv
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
        self.conv_groups
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
        self.conv_alias
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
        self.conv_sender
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
    }

    fn keep_rows_in(&self, store: &Arc<Store>) {
        *self.store.lock().unwrap_or_else(PoisonError::into_inner) = Some(store.clone());
        if let Some(saved) = store.load::<HashMap<String, Vec<String>>>(CONV_GROUPS_KEY) {
            let mut map = self
                .conv_groups
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            let mut alias = self
                .conv_alias
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            for (k, v) in saved {
                for raw in &v {
                    alias.insert(raw.clone(), k.clone());
                }
                map.entry(k).or_insert(v);
            }
        }
    }

    fn history(&self, start: &str) -> Result<Changes> {
        if start.is_empty() {
            let latest = self.sync_inbox_to_tip()?;
            return Ok(Changes {
                latest,
                ..Default::default()
            });
        }
        let Some(raw_state) = start.strip_prefix(SYNC_STATE_PREFIX) else {
            // One-time upgrade from pre-dedup sync states: tell mailstore to relist cleanly
            // so any old duplicate raw-ItemId rows are purged from the local SQLite cache.
            return Err(crate::mail::HistoryExpired.into());
        };
        let (latest, threads, new_unread_inbox) = self.sync_inbox_changes(raw_state)?;
        Ok(Changes {
            latest: format!("{SYNC_STATE_PREFIX}{latest}"),
            threads,
            new_unread_inbox,
            new_unread_elsewhere: Vec::new(),
        })
    }

    fn threads_page(
        &self,
        view: View,
        label_id: Option<&str>,
        limit: usize,
        page: Option<&str>,
    ) -> Result<(Vec<Summary>, Option<String>)> {
        let base = view.base();
        if matches!(
            base,
            View::Updates | View::Promotions | View::Social | View::Important
        ) {
            return Ok((Vec::new(), None));
        }
        let offset: usize = page.and_then(|p| p.parse().ok()).unwrap_or(0);
        let max_entries = limit.clamp(1, 100);
        let (label_tag, folder_xml) = if matches!(base, View::Search | View::AllMail | View::Starred)
        {
            let mut xml = String::from(
                r#"<t:DistinguishedFolderId Id="inbox"/><t:DistinguishedFolderId Id="sentitems"/>"#,
            );
            if let Ok(arch_xml) = self.archive_folder_xml() {
                xml.push_str(&arch_xml);
            }
            if base == View::Search
                && let Ok(folders) = self.user_folders()
            {
                for f in folders.iter().take(20) {
                    xml.push_str(&format!(r#"<t:FolderId Id="{}"/>"#, xml_escape(&f.id)));
                }
            }
            (
                match base {
                    View::AllMail => "ALL",
                    View::Starred => "STARRED",
                    _ => "SEARCH",
                },
                xml,
            )
        } else {
            self.folder_xml_for(base, label_id)?
        };
        let effective_label = if label_tag == "LABEL" {
            label_id.unwrap_or("INBOX").to_string()
        } else {
            label_tag.to_string()
        };

        // Use native Exchange conversation grouping for standard folders & labels.
        // Drafts, Starred, Search, and AllMail query across parent folders directly.
        if !matches!(base, View::Drafts | View::Starred | View::Search | View::AllMail) {
            return self.list_conversations(&folder_xml, &effective_label, max_entries, offset);
        }

        let recipient_row = matches!(base, View::Sent | View::Drafts);
        let restriction = if base == View::Starred {
            r#"<m:Restriction>
    <t:IsEqualTo>
      <t:FieldURI FieldURI="item:Flag"/>
      <t:FieldURIOrConstant><t:Constant Value="2"/></t:FieldURIOrConstant>
    </t:IsEqualTo>
  </m:Restriction>"#
                .to_string()
        } else {
            String::new()
        };
        let query_xml = if base == View::Search {
            let q = label_id.unwrap_or("").trim();
            if q.is_empty() {
                return Ok((Vec::new(), None));
            }
            format!("<m:QueryString>{}</m:QueryString>", xml_escape(q))
        } else {
            String::new()
        };

        let body = format!(
            r#"<m:FindItem Traversal="Shallow">
  <m:ItemShape>
    <t:BaseShape>Default</t:BaseShape>
    <t:AdditionalProperties>
      <t:FieldURI FieldURI="message:IsRead"/>
      <t:FieldURI FieldURI="item:HasAttachments"/>
      <t:FieldURI FieldURI="item:Flag"/>
      <t:FieldURI FieldURI="message:ToRecipients"/>
      <t:FieldURI FieldURI="item:Preview"/>
      <t:FieldURI FieldURI="item:ConversationId"/>
    </t:AdditionalProperties>
  </m:ItemShape>
  <m:IndexedPageItemView MaxEntriesReturned="{max_entries}" Offset="{offset}" BasePoint="Beginning"/>
  {restriction}
  <m:SortOrder>
    <t:FieldOrder Order="Descending">
      <t:FieldURI FieldURI="item:DateTimeReceived"/>
    </t:FieldOrder>
  </m:SortOrder>
  <m:ParentFolderIds>
    {folder_xml}
  </m:ParentFolderIds>
  {query_xml}
</m:FindItem>"#
        );

        let xml = self.soap(&body)?;
        check_soap_ok(&xml)?;
        let doc = roxmltree::Document::parse(&xml).context("parsing Exchange FindItem XML")?;
        let includes_last = doc
            .descendants()
            .find(|n| n.has_tag_name("RootFolder"))
            .and_then(|n| n.attribute("IncludesLastItemInRange"))
            .is_some_and(|v| v.eq_ignore_ascii_case("true"));

        let mut rows = Vec::new();
        for node in doc.descendants().filter(|n| is_mail_node(*n)) {
            if let Some(summary) = parse_summary(node, &effective_label, recipient_row) {
                rows.push(summary);
            }
        }
        let next = if !includes_last && !rows.is_empty() {
            Some((offset + rows.len()).to_string())
        } else {
            None
        };
        Ok((rows, next))
    }

    fn page_after(
        &self,
        _view: View,
        _label_id: Option<&str>,
        count: usize,
    ) -> Result<Option<String>> {
        Ok(Some(count.to_string()))
    }

    fn summary(&self, id: &str, recipient: bool) -> Result<Summary> {
        let mut folder_map = self.folder_label_map();
        if let Some(conv_id) = id.strip_prefix(CONV_PREFIX) {
            let canon = self.canonical_key(id);
            if canon != id {
                // This secondary ConversationId was merged into `canon`; report gone so
                // mailstore deletes any stale duplicate row under the secondary ID.
                return Err(DraftGone.into());
            }
            let conv_ids = self.group_conv_ids(id, conv_id);
            let xml = self.fetch_conversations_items(&conv_ids, "Default", true)?;
            let doc = roxmltree::Document::parse(&xml)?;
            let nodes: Vec<_> = doc.descendants().filter(|n| is_mail_node(*n)).collect();
            if nodes.is_empty() {
                return Err(DraftGone.into());
            }
            let item_ids: Vec<String> = nodes.iter().filter_map(|n| item_id(*n)).collect();
            self.remember_conv_items(id, item_ids);
            let folder_labels: Vec<Option<String>> = nodes
                .iter()
                .map(|n| {
                    parent_folder_id(*n)
                        .and_then(|fid| self.resolve_folder_label(&fid, &mut folder_map))
                })
                .collect();
            return aggregate_conversation_summary(id, &nodes, &folder_labels, recipient)
                .ok_or_else(|| anyhow!("could not parse Exchange conversation summary"));
        }
        let xml = self.fetch_message_node(id, false)?;
        let doc = roxmltree::Document::parse(&xml).context("parsing Exchange GetItem XML")?;
        let node = doc
            .descendants()
            .find(|n| is_mail_node(*n))
            .ok_or_else(|| anyhow!(DraftGone))?;
        let label = parent_folder_id(node)
            .and_then(|fid| self.resolve_folder_label(&fid, &mut folder_map))
            .unwrap_or_default();
        parse_summary(node, &label, recipient)
            .ok_or_else(|| anyhow!("could not parse Exchange message summary"))
    }

    fn thread(&self, id: &str) -> Result<Vec<Message>> {
        if let Some(conv_id) = id.strip_prefix(CONV_PREFIX) {
            let conv_ids = self.group_conv_ids(id, conv_id);
            let xml = self.fetch_conversations_items(&conv_ids, "AllProperties", true)?;
            let doc = roxmltree::Document::parse(&xml)?;
            let mut seen_keys = HashSet::new();
            let mut item_ids = Vec::new();
            let mut messages = Vec::new();
            for node in doc.descendants().filter(|n| is_mail_node(*n)) {
                let Some(key) = item_id(node) else {
                    continue;
                };
                if !seen_keys.insert(key.clone()) {
                    continue;
                }
                item_ids.push(key.clone());
                let (mut msg, inline) = parse_message_with_inline(node, &key, &self.email);
                self.resolve_inline_images(&mut msg, &inline);
                messages.push(msg);
            }
            if !item_ids.is_empty() {
                self.remember_conv_items(id, item_ids);
            }
            messages.sort_by_key(|m| m.timestamp_ms);
            if !messages.is_empty() {
                return Ok(messages);
            }
            return Err(DraftGone.into());
        }
        let xml = self.fetch_message_node(id, false)?;
        let doc = roxmltree::Document::parse(&xml).context("parsing Exchange GetItem XML")?;
        let node = doc
            .descendants()
            .find(|n| is_mail_node(*n))
            .ok_or_else(|| anyhow!(DraftGone))?;
        let (mut msg, inline) = parse_message_with_inline(node, id, &self.email);
        self.resolve_inline_images(&mut msg, &inline);
        Ok(vec![msg])
    }

    fn download(&self, message_id: &str, attachment_id: &str) -> Result<Vec<u8>> {
        if attachment_id == mail::ORIGINAL {
            let xml = self.fetch_message_node(message_id, true)?;
            let doc = roxmltree::Document::parse(&xml)?;
            let b64 = doc
                .descendants()
                .find(|n| n.has_tag_name("MimeContent"))
                .and_then(|n| n.text())
                .ok_or_else(|| anyhow!("Exchange did not return MIME content"))?;
            let cleaned: String = b64.chars().filter(|c| !c.is_whitespace()).collect();
            return STANDARD
                .decode(&cleaned)
                .context("decoding Exchange MIME content");
        }
        let body = format!(
            r#"<m:GetAttachment>
  <m:AttachmentIds>
    <t:AttachmentId Id="{}"/>
  </m:AttachmentIds>
</m:GetAttachment>"#,
            xml_escape(attachment_id)
        );
        let xml = self.soap(&body)?;
        check_soap_ok(&xml)?;
        let doc = roxmltree::Document::parse(&xml)?;
        let b64 = doc
            .descendants()
            .find(|n| n.has_tag_name("Content"))
            .and_then(|n| n.text())
            .ok_or_else(|| anyhow!("Exchange attachment has no content"))?;
        let cleaned: String = b64.chars().filter(|c| !c.is_whitespace()).collect();
        STANDARD
            .decode(&cleaned)
            .context("decoding Exchange attachment")
    }

    fn change(&self, id: &str, change: Change) -> Result<()> {
        match change {
            Change::Archive
            | Change::Unarchive
            | Change::Untrash
            | Change::NotSpam
            | Change::Trash
            | Change::Spam => {
                let ignore_deleted = !matches!(change, Change::Untrash);
                let items_with_folders =
                    self.fetch_thread_items_with_folders(id, ignore_deleted)?;
                let targets: Vec<String> = filter_move_targets(&items_with_folders, change);
                if targets.is_empty() {
                    return Ok(());
                }
                let (dest_xml, action_name) = match change {
                    Change::Archive => (self.archive_folder_xml()?, "Archive"),
                    Change::Unarchive => {
                        (r#"<t:DistinguishedFolderId Id="inbox"/>"#.to_string(), "Unarchive")
                    }
                    Change::Untrash => {
                        (r#"<t:DistinguishedFolderId Id="inbox"/>"#.to_string(), "Untrash")
                    }
                    Change::NotSpam => {
                        (r#"<t:DistinguishedFolderId Id="inbox"/>"#.to_string(), "NotSpam")
                    }
                    Change::Trash => (
                        r#"<t:DistinguishedFolderId Id="deleteditems"/>"#.to_string(),
                        "Trash",
                    ),
                    Change::Spam => (
                        r#"<t:DistinguishedFolderId Id="junkemail"/>"#.to_string(),
                        "Spam",
                    ),
                    _ => unreachable!(),
                };
                self.move_items(id, &targets, &dest_xml, action_name)?;
                return Ok(());
            }
            Change::MarkRead | Change::MarkUnread | Change::Star | Change::Unstar => {}
        }

        // UpdateItem path (read/unread, star/unstar): retry once with fresh IDs if cache went stale.
        for attempt in 0..2 {
            let items = if attempt == 0 {
                self.resolve_thread_items(id)?
            } else {
                self.conv_items
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .remove(id);
                self.resolve_thread_items(id)?
            };
            if items.is_empty() {
                return Ok(());
            }
            let body = match change {
                Change::MarkRead | Change::MarkUnread => {
                    let val = if matches!(change, Change::MarkRead) {
                        "true"
                    } else {
                        "false"
                    };
                    let changes_xml: String = items
                        .iter()
                        .map(|item| {
                            format!(
                                r#"<t:ItemChange>
      <t:ItemId Id="{}"/>
      <t:Updates>
        <t:SetItemField>
          <t:FieldURI FieldURI="message:IsRead"/>
          <t:Message><t:IsRead>{val}</t:IsRead></t:Message>
        </t:SetItemField>
      </t:Updates>
    </t:ItemChange>"#,
                                xml_escape(item)
                            )
                        })
                        .collect();
                    format!(
                        r#"<m:UpdateItem MessageDisposition="SaveOnly" ConflictResolution="AlwaysOverwrite">
  <m:ItemChanges>{changes_xml}</m:ItemChanges>
</m:UpdateItem>"#
                    )
                }
                Change::Star | Change::Unstar => {
                    let status = if matches!(change, Change::Star) {
                        "Flagged"
                    } else {
                        "NotFlagged"
                    };
                    // Flag/unflag the newest item (or all items on unstar).
                    let targets: &[String] = if matches!(change, Change::Star) {
                        &items[items.len().saturating_sub(1)..]
                    } else {
                        &items
                    };
                    let changes_xml: String = targets
                        .iter()
                        .map(|item| {
                            format!(
                                r#"<t:ItemChange>
      <t:ItemId Id="{}"/>
      <t:Updates>
        <t:SetItemField>
          <t:FieldURI FieldURI="item:Flag"/>
          <t:Message><t:Flag><t:FlagStatus>{status}</t:FlagStatus></t:Flag></t:Message>
        </t:SetItemField>
      </t:Updates>
    </t:ItemChange>"#,
                                xml_escape(item)
                            )
                        })
                        .collect();
                    format!(
                        r#"<m:UpdateItem MessageDisposition="SaveOnly" ConflictResolution="AlwaysOverwrite">
  <m:ItemChanges>{changes_xml}</m:ItemChanges>
</m:UpdateItem>"#
                    )
                }
                _ => unreachable!(),
            };
            let xml = self.soap(&body)?;
            match check_soap_ok(&xml) {
                Ok(()) => {
                    self.bump_writes();
                    return Ok(());
                }
                Err(err) if attempt == 0 && err.is::<DraftGone>() => {
                    continue;
                }
                Err(err) => {
                    eprintln!("nimbra: EWS UpdateItem ({change:?}) failed: {err}");
                    return Err(err);
                }
            }
        }
        Ok(())
    }

    fn draft_for_thread(&self, thread_id: &str) -> Result<Draft> {
        self.draft(thread_id)
    }

    fn draft(&self, id: &str) -> Result<Draft> {
        let raw_id = self
            .resolve_thread_items(id)
            .ok()
            .and_then(|v| v.into_iter().last())
            .unwrap_or_else(|| id.to_string());
        let xml = match self.fetch_message_node(&raw_id, false) {
            Ok(xml) => xml,
            Err(_) => return Err(DraftGone.into()),
        };
        let doc = roxmltree::Document::parse(&xml).map_err(|_| anyhow!(DraftGone))?;
        let node = doc
            .descendants()
            .find(|n| is_mail_node(*n))
            .ok_or_else(|| anyhow!(DraftGone))?;
        let msg = parse_message(node, &raw_id, &self.email);
        let subject = child_text(node, "Subject").unwrap_or_default();
        let plain = msg
            .blocks
            .iter()
            .map(|b| b.text.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        let (body, quoted) = mail::split_quote(&plain);
        Ok(Draft {
            id: raw_id.clone(),
            thread_id: raw_id,
            from: Some(msg.from),
            to: format_people(&msg.to),
            cc: format_people(&msg.cc),
            bcc: format_people(&msg.bcc),
            attachments: msg.attachments,
            subject,
            body,
            quoted,
            html: msg.html,
            reply: None,
        })
    }

    fn save_draft(&self, id: Option<&str>, outgoing: &Outgoing) -> Result<SavedDraft> {
        let msg_xml = self.build_message_xml(outgoing);
        let body = format!(
            r#"<m:CreateItem MessageDisposition="SaveOnly">
  <m:SavedItemFolderId><t:DistinguishedFolderId Id="drafts"/></m:SavedItemFolderId>
  <m:Items>
    {msg_xml}
  </m:Items>
</m:CreateItem>"#
        );
        let xml = self.soap(&body)?;
        check_soap_ok(&xml)?;
        let doc = roxmltree::Document::parse(&xml)?;
        let new_id = doc
            .descendants()
            .find(|n| n.has_tag_name("ItemId"))
            .and_then(|n| n.attribute("Id"))
            .map(str::to_string)
            .ok_or_else(|| anyhow!("Exchange did not return saved draft id"))?;
        self.attach_files(&new_id, outgoing)?;
        if let Some(old_id) = id {
            let _ = self.delete_draft(old_id);
        }
        self.bump_writes();
        Ok(SavedDraft {
            id: new_id.clone(),
            message_id: new_id.clone(),
            thread_id: new_id,
        })
    }

    fn send_draft(&self, id: &str, outgoing: &Outgoing) -> Result<()> {
        let saved = self.save_draft(Some(id), outgoing)?;
        self.send_saved_draft(&saved.id)
    }

    fn keep_as_draft(&self, id: Option<&str>, outgoing: &Outgoing) -> Result<SavedDraft> {
        self.save_draft(id, outgoing)
    }

    fn send_saved_draft(&self, id: &str) -> Result<()> {
        let body = format!(
            r#"<m:SendItem SaveItemToFolder="true">
  <m:ItemIds><t:ItemId Id="{}"/></m:ItemIds>
  <m:SavedItemFolderId><t:DistinguishedFolderId Id="sentitems"/></m:SavedItemFolderId>
</m:SendItem>"#,
            xml_escape(id)
        );
        let xml = self.soap(&body)?;
        check_soap_ok(&xml)?;
        self.bump_writes();
        Ok(())
    }

    fn delete_draft(&self, id: &str) -> Result<()> {
        let body = format!(
            r#"<m:DeleteItem DeleteType="HardDelete">
  <m:ItemIds><t:ItemId Id="{}"/></m:ItemIds>
</m:DeleteItem>"#,
            xml_escape(id)
        );
        let xml = self.soap(&body)?;
        check_soap_ok(&xml)?;
        self.bump_writes();
        Ok(())
    }

    fn send_message(&self, outgoing: &Outgoing) -> Result<()> {
        if !outgoing.files.is_empty() || !outgoing.kept.is_empty() {
            let saved = self.save_draft(None, outgoing)?;
            return self.send_saved_draft(&saved.id);
        }
        let msg_xml = self.build_message_xml(outgoing);
        let body = format!(
            r#"<m:CreateItem MessageDisposition="SendAndSaveCopy">
  <m:SavedItemFolderId><t:DistinguishedFolderId Id="sentitems"/></m:SavedItemFolderId>
  <m:Items>
    {msg_xml}
  </m:Items>
</m:CreateItem>"#
        );
        let xml = self.soap(&body)?;
        check_soap_ok(&xml)?;
        self.bump_writes();
        Ok(())
    }

    fn delete_thread(&self, id: &str) -> Result<()> {
        let items = self.resolve_thread_items(id)?;
        if items.is_empty() {
            return Ok(());
        }
        let body = format!(
            r#"<m:DeleteItem DeleteType="HardDelete">
  <m:ItemIds>{}</m:ItemIds>
</m:DeleteItem>"#,
            item_ids_xml(&items)
        );
        let xml = self.soap(&body)?;
        check_soap_ok(&xml)?;
        self.conv_items
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(id);
        self.bump_writes();
        Ok(())
    }

    fn labels(&self) -> Result<Vec<Label>> {
        Ok(self
            .user_folders()?
            .into_iter()
            .map(|f| Label::new(f.id, f.name))
            .collect())
    }

    fn folders_only(&self) -> bool {
        true
    }

    fn create_label(&self, name: &str) -> Result<Label> {
        let body = format!(
            r#"<m:CreateFolder>
  <m:ParentFolderId><t:DistinguishedFolderId Id="msgfolderroot"/></m:ParentFolderId>
  <m:Folders>
    <t:Folder><t:DisplayName>{}</t:DisplayName></t:Folder>
  </m:Folders>
</m:CreateFolder>"#,
            xml_escape(name.trim())
        );
        let xml = self.soap(&body)?;
        check_soap_ok(&xml)?;
        let doc = roxmltree::Document::parse(&xml)?;
        let id = doc
            .descendants()
            .find(|n| n.has_tag_name("FolderId"))
            .and_then(|n| n.attribute("Id"))
            .map(str::to_string)
            .ok_or_else(|| anyhow!("Exchange did not return created folder id"))?;
        *self
            .folders
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = None;
        Ok(Label::new(id, name.trim()))
    }

    fn rename_label(&self, id: &str, name: &str) -> Result<()> {
        let body = format!(
            r#"<m:UpdateFolder>
  <m:FolderChanges>
    <t:FolderChange>
      <t:FolderId Id="{}"/>
      <t:Updates>
        <t:SetFolderField>
          <t:FieldURI FieldURI="folder:DisplayName"/>
          <t:Folder><t:DisplayName>{}</t:DisplayName></t:Folder>
        </t:SetFolderField>
      </t:Updates>
    </t:FolderChange>
  </m:FolderChanges>
</m:UpdateFolder>"#,
            xml_escape(id),
            xml_escape(name.trim())
        );
        let xml = self.soap(&body)?;
        check_soap_ok(&xml)?;
        *self
            .folders
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = None;
        Ok(())
    }

    fn delete_label(&self, id: &str) -> Result<()> {
        let body = format!(
            r#"<m:DeleteFolder DeleteType="MoveToDeletedItems">
  <m:FolderIds><t:FolderId Id="{}"/></m:FolderIds>
</m:DeleteFolder>"#,
            xml_escape(id)
        );
        let xml = self.soap(&body)?;
        check_soap_ok(&xml)?;
        *self
            .folders
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = None;
        self.system_ids
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|k, v| !(k == "archive" && v == id));
        Ok(())
    }

    fn add_label(&self, id: &str, label_id: &str) -> Result<()> {
        let items_with_folders = self.fetch_thread_items_with_folders(id, true)?;
        let targets: Vec<String> = items_with_folders
            .into_iter()
            .filter(|(_, folder)| {
                !matches!(
                    folder.as_deref(),
                    Some("SENT") | Some("DRAFT") | Some("TRASH")
                ) && folder.as_deref() != Some(label_id)
            })
            .map(|(iid, _)| iid)
            .collect();
        if targets.is_empty() {
            return Ok(());
        }
        let dest = format!(r#"<t:FolderId Id="{}"/>"#, xml_escape(label_id));
        self.move_items(id, &targets, &dest, "MoveToFolder")?;
        Ok(())
    }

    fn remove_label(&self, id: &str, _label_id: &str) -> Result<()> {
        self.change(id, Change::Unarchive)
    }

    fn relabel(&self, id: &str, add: &[&str], _remove: &[&str]) -> Result<()> {
        if let Some(dest) = add.first() {
            if *dest == "INBOX" {
                return self.change(id, Change::Unarchive);
            }
            if *dest == "ARCHIVE" {
                return self.change(id, Change::Archive);
            }
            if *dest == "TRASH" {
                return self.change(id, Change::Trash);
            }
            if *dest == "SPAM" {
                return self.change(id, Change::Spam);
            }
            return self.add_label(id, dest);
        }
        Ok(())
    }

    fn counts(&self, label_ids: &[String]) -> HashMap<String, (u32, u32)> {
        let mut out = HashMap::new();
        let mut requested: Vec<(String, String)> = Vec::with_capacity(label_ids.len());
        for label_id in label_ids {
            let folder_xml = match label_id.as_str() {
                "INBOX" => r#"<t:DistinguishedFolderId Id="inbox"/>"#.to_string(),
                "SENT" => r#"<t:DistinguishedFolderId Id="sentitems"/>"#.to_string(),
                "DRAFT" => r#"<t:DistinguishedFolderId Id="drafts"/>"#.to_string(),
                "TRASH" => r#"<t:DistinguishedFolderId Id="deleteditems"/>"#.to_string(),
                "SPAM" => r#"<t:DistinguishedFolderId Id="junkemail"/>"#.to_string(),
                "ARCHIVE" => match self.archive_folder_xml() {
                    Ok(xml) => xml,
                    Err(_) => continue,
                },
                other => format!(r#"<t:FolderId Id="{}"/>"#, xml_escape(other)),
            };
            requested.push((label_id.clone(), folder_xml));
        }
        if requested.is_empty() {
            return out;
        }
        // Single batched GetFolder SOAP call for all requested folders (replaces N+1 calls).
        let ids_xml: String = requested.iter().map(|(_, xml)| xml.as_str()).collect();
        let body = format!(
            r#"<m:GetFolder>
  <m:FolderShape><t:BaseShape>Default</t:BaseShape></m:FolderShape>
  <m:FolderIds>{ids_xml}</m:FolderIds>
</m:GetFolder>"#
        );
        if let Ok(xml) = self.soap(&body)
            && let Ok(doc) = roxmltree::Document::parse(&xml)
        {
            let responses = doc
                .descendants()
                .filter(|n| n.has_tag_name("GetFolderResponseMessage"));
            for ((label_id, _), resp) in requested.iter().zip(responses) {
                if resp.attribute("ResponseClass") != Some("Success") {
                    continue;
                }
                if let Some(folder) = resp.descendants().find(|n| n.has_tag_name("Folder")) {
                    let total = child_text(folder, "TotalCount")
                        .and_then(|s| s.parse::<u32>().ok())
                        .unwrap_or(0);
                    let unread = child_text(folder, "UnreadCount")
                        .and_then(|s| s.parse::<u32>().ok())
                        .unwrap_or(0);
                    out.insert(label_id.clone(), (unread, total));
                }
            }
        }
        out
    }

    fn unread_elsewhere(&self) -> Result<u32> {
        let folders = self.user_folders()?;
        if folders.is_empty() {
            return Ok(0);
        }
        let archive_id = self
            .system_ids
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get("archive")
            .cloned();
        let ids: Vec<String> = folders
            .into_iter()
            .filter(|f| {
                archive_id.as_deref() != Some(f.id.as_str())
                    && !f.name.eq_ignore_ascii_case("Archive")
                    && f.name != "Архив"
            })
            .map(|f| f.id)
            .collect();
        if ids.is_empty() {
            return Ok(0);
        }
        let counts = self.counts(&ids);
        Ok(counts.values().map(|(unread, _)| *unread).sum())
    }

    fn empty_bin(&self, bin: crate::mail::Bin) -> Result<usize> {
        let folder_id = match bin {
            crate::mail::Bin::Trash => "deleteditems",
            crate::mail::Bin::Spam => "junkemail",
        };
        let body = format!(
            r#"<m:EmptyFolder DeleteType="HardDelete" DeleteSubFolders="true">
  <m:FolderIds><t:DistinguishedFolderId Id="{folder_id}"/></m:FolderIds>
</m:EmptyFolder>"#
        );
        let xml = self.soap(&body)?;
        check_soap_ok(&xml)?;
        self.bump_writes();
        Ok(1)
    }

    fn rsvp_invite(&self, message_id: &str, status: &str) -> Result<bool> {
        let raw_id = if message_id.starts_with(CONV_PREFIX) {
            let items = self.resolve_thread_items(message_id)?;
            let Some(last) = items.into_iter().last() else {
                return Ok(false);
            };
            last
        } else {
            message_id.to_string()
        };
        // Exchange requires a fresh ChangeKey for calendar response objects.
        let xml = self.fetch_message_node(&raw_id, false)?;
        let doc = roxmltree::Document::parse(&xml)?;
        let Some(req_node) = doc
            .descendants()
            .find(|n| n.has_tag_name("MeetingRequest"))
        else {
            // Regular mail with an `.ics` attachment (not a native Exchange MeetingRequest):
            // fall back to sending a standard iTIP REPLY email.
            return Ok(false);
        };
        let Some(id_node) = req_node.children().find(|c| c.has_tag_name("ItemId")) else {
            return Ok(false);
        };
        let Some(item_id_val) = id_node.attribute("Id") else {
            return Ok(false);
        };
        let Some(change_key) = id_node.attribute("ChangeKey") else {
            return Ok(false);
        };
        let tag = match status {
            "ACCEPTED" => "AcceptItem",
            "TENTATIVE" => "TentativelyAcceptItem",
            "DECLINED" => "DeclineItem",
            _ => return Ok(false),
        };
        let body = format!(
            r#"<m:CreateItem MessageDisposition="SendAndSaveCopy">
  <m:Items>
    <t:{tag}>
      <t:ReferenceItemId Id="{}" ChangeKey="{}"/>
    </t:{tag}>
  </m:Items>
</m:CreateItem>"#,
            xml_escape(item_id_val),
            xml_escape(change_key)
        );
        let resp = self.soap(&body)?;
        check_soap_ok(&resp)?;
        self.bump_writes();
        Ok(true)
    }

    fn out_of_office(&self) -> Result<Option<crate::mail::OutOfOffice>> {
        let body = format!(
            r#"<m:GetUserOofSettingsRequest>
  <t:Mailbox><t:Address>{}</t:Address></t:Mailbox>
</m:GetUserOofSettingsRequest>"#,
            xml_escape(&self.email)
        );
        let xml = self.soap(&body)?;
        check_soap_ok(&xml)?;
        let doc = roxmltree::Document::parse(&xml)?;
        let state = doc
            .descendants()
            .find(|n| n.has_tag_name("OofState"))
            .and_then(|n| n.text())
            .unwrap_or("Disabled");
        let internal = doc
            .descendants()
            .find(|n| n.has_tag_name("InternalReply"))
            .and_then(|n| child_text(n, "Message"))
            .unwrap_or_default();
        let external = doc
            .descendants()
            .find(|n| n.has_tag_name("ExternalReply"))
            .and_then(|n| child_text(n, "Message"))
            .unwrap_or_default();
        Ok(Some(crate::mail::OutOfOffice {
            enabled: !state.eq_ignore_ascii_case("Disabled"),
            internal_reply: internal,
            external_reply: external,
        }))
    }

    fn set_out_of_office(&self, oof: &crate::mail::OutOfOffice) -> Result<bool> {
        let state = if oof.enabled { "Enabled" } else { "Disabled" };
        let body = format!(
            r#"<m:SetUserOofSettingsRequest>
  <t:Mailbox><t:Address>{}</t:Address></t:Mailbox>
  <t:UserOofSettings>
    <t:OofState>{state}</t:OofState>
    <t:ExternalAudience>All</t:ExternalAudience>
    <t:InternalReply><t:Message>{}</t:Message></t:InternalReply>
    <t:ExternalReply><t:Message>{}</t:Message></t:ExternalReply>
  </t:UserOofSettings>
</m:SetUserOofSettingsRequest>"#,
            xml_escape(&self.email),
            xml_escape(&oof.internal_reply),
            xml_escape(&oof.external_reply)
        );
        let xml = self.soap(&body)?;
        check_soap_ok(&xml)?;
        Ok(true)
    }

    fn resolve_names(&self, query: &str) -> Result<Vec<Person>> {
        let q = query.trim();
        if q.chars().count() < 2 {
            return Ok(Vec::new());
        }
        let cache_key = q.to_lowercase();
        if let Some((at, cached)) = self
            .gal_cache
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&cache_key)
            .cloned()
            && at.elapsed() < GAL_CACHE_TTL
        {
            return Ok(cached);
        }
        let body = format!(
            r#"<m:ResolveNames ReturnFullContactData="false" SearchScope="ContactsActiveDirectory">
  <m:UnresolvedEntry>{}</m:UnresolvedEntry>
</m:ResolveNames>"#,
            xml_escape(q)
        );
        let xml = self.soap(&body)?;
        let doc = roxmltree::Document::parse(&xml).context("parsing Exchange ResolveNames XML")?;
        let mut out = Vec::new();
        for res in doc.descendants().filter(|n| n.has_tag_name("Resolution")) {
            if let Some(person) = parse_mailbox(res)
                && !person.address.is_empty()
                && !out
                    .iter()
                    .any(|p: &Person| p.address.eq_ignore_ascii_case(&person.address))
            {
                out.push(person);
            }
        }
        {
            let mut cache = self
                .gal_cache
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if cache.len() > 256 {
                cache.retain(|_, (at, _)| at.elapsed() < GAL_CACHE_TTL);
            }
            cache.insert(cache_key, (Instant::now(), out.clone()));
        }
        Ok(out)
    }
}

impl Client {
    /// Advances `SyncFolderItems` to the current tip of Inbox (`IncludesLastItemInRange="true"`),
    /// so subsequent `history()` polls only see genuinely new changes instead of replaying old items.
    fn sync_inbox_to_tip(&self) -> Result<String> {
        let mut state: Option<String> = None;
        for _ in 0..30 {
            let sync_tag = state
                .as_deref()
                .map(|s| format!("<m:SyncState>{}</m:SyncState>", xml_escape(s)))
                .unwrap_or_default();
            let body = format!(
                r#"<m:SyncFolderItems>
  <m:ItemShape><t:BaseShape>IdOnly</t:BaseShape></m:ItemShape>
  <m:SyncFolderId><t:DistinguishedFolderId Id="inbox"/></m:SyncFolderId>
  {sync_tag}
  <m:MaxChangesReturned>512</m:MaxChangesReturned>
</m:SyncFolderItems>"#
            );
            let xml = self.soap(&body)?;
            check_soap_ok(&xml)?;
            let doc = roxmltree::Document::parse(&xml)?;
            let latest = doc
                .descendants()
                .find(|n| n.has_tag_name("SyncState"))
                .and_then(|n| n.text())
                .unwrap_or_default()
                .to_string();
            let last_in_range = doc
                .descendants()
                .find(|n| n.has_tag_name("IncludesLastItemInRange"))
                .and_then(|n| n.text())
                .is_some_and(|v| v.eq_ignore_ascii_case("true"));
            state = Some(latest);
            if last_in_range {
                break;
            }
        }
        Ok(format!("{SYNC_STATE_PREFIX}{}", state.unwrap_or_default()))
    }

    /// Incremental sync of Inbox via `SyncFolderItems`, returning canonical ConversationId thread keys.
    fn sync_inbox_changes(&self, state: &str) -> Result<(String, Vec<String>, Vec<String>)> {
        let mut cur_state = state.to_string();
        let mut seen_threads = HashSet::new();
        let mut threads = Vec::new();
        let mut new_unread = Vec::new();
        let mut unresolved_items = Vec::new();

        for _ in 0..5 {
            let body = format!(
                r#"<m:SyncFolderItems>
  <m:ItemShape>
    <t:BaseShape>IdOnly</t:BaseShape>
    <t:AdditionalProperties>
      <t:FieldURI FieldURI="message:IsRead"/>
      <t:FieldURI FieldURI="item:ConversationId"/>
    </t:AdditionalProperties>
  </m:ItemShape>
  <m:SyncFolderId><t:DistinguishedFolderId Id="inbox"/></m:SyncFolderId>
  <m:SyncState>{}</m:SyncState>
  <m:MaxChangesReturned>100</m:MaxChangesReturned>
</m:SyncFolderItems>"#,
                xml_escape(&cur_state)
            );
            let xml = self.soap(&body)?;
            if let Err(err) = check_soap_ok(&xml) {
                if xml.contains("ErrorInvalidSyncStateData") {
                    eprintln!("nimbra: EWS sync state expired, resetting to inbox tip");
                    let fresh_tip = self.sync_inbox_to_tip()?;
                    let raw = fresh_tip
                        .strip_prefix(SYNC_STATE_PREFIX)
                        .unwrap_or(&fresh_tip)
                        .to_string();
                    return Ok((raw, threads, new_unread));
                }
                return Err(err);
            }
            let doc = roxmltree::Document::parse(&xml)?;
            let next_state = doc
                .descendants()
                .find(|n| n.has_tag_name("SyncState"))
                .and_then(|n| n.text())
                .unwrap_or(&cur_state)
                .to_string();

            for change in doc.descendants() {
                if change.has_tag_name("Create") {
                    if let Some(msg) = change.children().find(|c| is_mail_node(*c)) {
                        if let Some(raw_key) = conversation_key(msg) {
                            let key = self.canonical_key(&raw_key);
                            if let Some(iid) = item_id(msg) {
                                self.item_to_conv
                                    .lock()
                                    .unwrap_or_else(PoisonError::into_inner)
                                    .insert(iid, key.clone());
                            }
                            let unread = child_text(msg, "IsRead")
                                .is_some_and(|v| v.eq_ignore_ascii_case("false"));
                            if seen_threads.insert(key.clone()) {
                                threads.push(key.clone());
                            }
                            if unread && !new_unread.contains(&key) {
                                new_unread.push(key);
                            }
                        } else if let Some(iid) = item_id(msg) {
                            unresolved_items.push(iid);
                        }
                    }
                } else if change.has_tag_name("Update") || change.has_tag_name("ReadFlagChange") {
                    if let Some(raw_key) = change
                        .children()
                        .find(|c| is_mail_node(*c))
                        .and_then(conversation_key)
                    {
                        let key = self.canonical_key(&raw_key);
                        if seen_threads.insert(key.clone()) {
                            threads.push(key);
                        }
                    } else if let Some(iid) = change
                        .descendants()
                        .find(|c| c.has_tag_name("ItemId"))
                        .and_then(|c| c.attribute("Id"))
                        .map(str::to_string)
                    {
                        unresolved_items.push(iid);
                    }
                } else if change.has_tag_name("Delete") {
                    if let Some(iid) = change
                        .descendants()
                        .find(|c| c.has_tag_name("ItemId"))
                        .and_then(|c| c.attribute("Id"))
                    {
                        // Resolve deleted items via our cached item -> conversation map so we
                        // refresh the conversation instead of emitting a raw ItemId.
                        if let Some(conv_key) = self
                            .item_to_conv
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner)
                            .get(iid)
                            .cloned()
                        {
                            let key = self.canonical_key(&conv_key);
                            if seen_threads.insert(key.clone()) {
                                threads.push(key);
                            }
                        }
                    }
                }
            }

            let includes_last = doc
                .descendants()
                .find(|n| n.has_tag_name("IncludesLastItemInRange"))
                .and_then(|n| n.text())
                .is_none_or(|v| v.eq_ignore_ascii_case("true"));
            if includes_last || next_state == cur_state {
                cur_state = next_state;
                break;
            }
            cur_state = next_state;
        }

        if !unresolved_items.is_empty() {
            let resolved = self.resolve_items_to_conv_keys(&unresolved_items);
            for (_, conv_key) in resolved {
                if seen_threads.insert(conv_key.clone()) {
                    threads.push(conv_key);
                }
            }
        }
        Ok((cur_state, threads, new_unread))
    }
}

// ---------------------------------------------------------------- XML helpers

fn is_mail_node(node: roxmltree::Node<'_, '_>) -> bool {
    node.has_tag_name("Message")
        || node.has_tag_name("MeetingRequest")
        || node.has_tag_name("MeetingResponse")
        || node.has_tag_name("MeetingCancellation")
        || node.has_tag_name("PostItem")
}

fn item_ids_xml(items: &[String]) -> String {
    items
        .iter()
        .map(|id| format!(r#"<t:ItemId Id="{}"/>"#, xml_escape(id)))
        .collect()
}

fn conversation_key(node: roxmltree::Node<'_, '_>) -> Option<String> {
    node.children()
        .find(|c| c.has_tag_name("ConversationId"))
        .and_then(|c| c.attribute("Id"))
        .map(|id| format!("{CONV_PREFIX}{id}"))
}

pub fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c if (c as u32) < 0x20 && !matches!(c, '\t' | '\n' | '\r') => {}
            c => out.push(c),
        }
    }
    out
}

fn check_soap_ok(xml: &str) -> Result<()> {
    let doc = roxmltree::Document::parse(xml).context("parsing Exchange SOAP XML")?;
    if let Some(fault) = soap_fault_message(xml) {
        bail!("Exchange fault: {}", mail::sanitize(&fault));
    }
    for node in doc.descendants() {
        if node.attribute("ResponseClass") == Some("Error") {
            let code = child_text(node, "ResponseCode").unwrap_or_default();
            let text = child_text(node, "MessageText").unwrap_or_default();
            if code == "ErrorItemNotFound" {
                return Err(DraftGone.into());
            }
            bail!(
                "Exchange error ({}): {}",
                mail::sanitize(&code),
                mail::sanitize(&text)
            );
        }
    }
    Ok(())
}

fn soap_fault_message(xml: &str) -> Option<String> {
    let doc = roxmltree::Document::parse(xml).ok()?;
    doc.descendants()
        .find(|n| n.has_tag_name("faultstring"))
        .and_then(|n| n.text())
        .map(str::to_string)
}

fn child_text(node: roxmltree::Node<'_, '_>, tag: &str) -> Option<String> {
    node.children()
        .find(|c| c.has_tag_name(tag))
        .and_then(|c| c.text())
        .map(str::to_string)
}

fn item_id(node: roxmltree::Node<'_, '_>) -> Option<String> {
    node.children()
        .find(|c| c.has_tag_name("ItemId"))
        .and_then(|c| c.attribute("Id"))
        .map(str::to_string)
}

fn parse_mailbox(node: roxmltree::Node<'_, '_>) -> Option<Person> {
    let mbox = if node.has_tag_name("Mailbox") {
        node
    } else {
        node.children().find(|c| c.has_tag_name("Mailbox"))?
    };
    let name = child_text(mbox, "Name").unwrap_or_default();
    let address = child_text(mbox, "EmailAddress").unwrap_or_default();
    if name.is_empty() && address.is_empty() {
        return None;
    }
    Some(Person {
        name: if name.is_empty() {
            address.clone()
        } else {
            name
        },
        address,
    })
}

fn parse_recipients(node: roxmltree::Node<'_, '_>, tag: &str) -> Vec<Person> {
    node.children()
        .find(|c| c.has_tag_name(tag))
        .map(|list| {
            list.children()
                .filter(|c| c.has_tag_name("Mailbox"))
                .filter_map(parse_mailbox)
                .collect()
        })
        .unwrap_or_default()
}

fn recipients_xml(tag: &str, raw: &str) -> String {
    let addrs: Vec<&str> = raw
        .split([',', ';'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    if addrs.is_empty() {
        return String::new();
    }
    let mut out = format!("<t:{tag}>");
    for item in addrs {
        let addr = item
            .split('<')
            .nth(1)
            .and_then(|rest| rest.split('>').next())
            .unwrap_or(item)
            .trim();
        if !addr.is_empty() {
            out.push_str(&format!(
                "<t:Mailbox><t:EmailAddress>{}</t:EmailAddress></t:Mailbox>",
                xml_escape(addr)
            ));
        }
    }
    out.push_str(&format!("</t:{tag}>"));
    out
}

fn format_people(people: &[Person]) -> String {
    people
        .iter()
        .map(|p| {
            if p.name.is_empty() || p.name == p.address {
                p.address.clone()
            } else {
                format!("{} <{}>", p.name, p.address)
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

fn parse_ts(iso: Option<String>) -> i64 {
    iso.and_then(|s| DateTime::parse_from_rfc3339(&s).ok())
        .map(|dt| dt.timestamp_millis())
        .unwrap_or(0)
}

/// Normalizes a subject for fallback thread grouping (strips `Re:`, `Fwd:`, `Fw:`, `Ответ:`,
/// `Пересл:`, `Re[2]:`, `[EXTERNAL]`, etc. and collapses whitespace).
fn normalize_subject(subject: &str) -> String {
    let mut s = subject.trim().to_lowercase();
    loop {
        let before = s.len();
        for prefix in [
            "re:",
            "fwd:",
            "fw:",
            "aw:",
            "sv:",
            "ответ:",
            "пересл:",
            "переслать:",
            "[ext]",
            "[external]",
        ] {
            if let Some(rest) = s.strip_prefix(prefix) {
                s = rest.trim_start().to_string();
            }
        }
        // Strip `re[2]:` or `fwd[3]:` style prefixes.
        if let Some(rest) = s.strip_prefix("re[")
            && let Some((_, after)) = rest.split_once("]:")
        {
            s = after.trim_start().to_string();
        }
        if s.len() == before {
            break;
        }
    }
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Merges conversations with the same non-empty normalized subject into one thread row,
/// preferring any already-established canonical primary ID from `existing_alias` so merged
/// threads keep a stable ID across syncs instead of duplicating in `mailstore`.
fn merge_by_subject(
    rows: Vec<(Summary, Vec<String>)>,
    effective_label: &str,
    existing_alias: &HashMap<String, String>,
) -> Vec<(Summary, Vec<String>, Vec<String>)> {
    let mut out: Vec<(Summary, Vec<String>, Vec<String>)> = Vec::with_capacity(rows.len());
    let mut by_subj: HashMap<String, usize> = HashMap::new();
    for (mut summary, items) in rows {
        let raw_conv = summary
            .id
            .strip_prefix(CONV_PREFIX)
            .unwrap_or(&summary.id)
            .to_string();
        let stable_id = existing_alias.get(&raw_conv).cloned();
        let norm = normalize_subject(&summary.subject);
        if !norm.is_empty()
            && let Some(&idx) = by_subj.get(&norm)
        {
            let (target, target_items, target_convs) = &mut out[idx];
            // If the target didn't already have an established canonical ID, adopt `stable_id`.
            if let Some(canon) = stable_id {
                let target_raw = target
                    .id
                    .strip_prefix(CONV_PREFIX)
                    .unwrap_or(&target.id);
                if !existing_alias.contains_key(target_raw) {
                    target.id = canon;
                }
            }
            target.message_count += summary.message_count;
            target.unread |= summary.unread;
            target.starred |= summary.starred;
            if summary.has_attachments == Some(true) {
                target.has_attachments = Some(true);
            }
            if summary.timestamp_ms > target.timestamp_ms {
                target.timestamp_ms = summary.timestamp_ms;
                if !summary.sender.is_empty() {
                    target.sender = summary.sender;
                }
            }
            let mut labels = vec![effective_label.to_string()];
            if target.unread {
                labels.push("UNREAD".to_string());
            }
            if target.starred {
                labels.push("STARRED".to_string());
            }
            target.labels = labels.clone();
            target.message_labels = vec![labels];
            for item in items {
                if !target_items.contains(&item) {
                    target_items.push(item);
                }
            }
            if !target_convs.contains(&raw_conv) {
                target_convs.push(raw_conv);
            }
            continue;
        }
        if let Some(canon) = stable_id {
            summary.id = canon;
        }
        let idx = out.len();
        if !norm.is_empty() {
            by_subj.insert(norm, idx);
        }
        out.push((summary, items, vec![raw_conv]));
    }
    out
}

fn parse_conversation(
    node: roxmltree::Node<'_, '_>,
    label: &str,
) -> Option<(Summary, Vec<String>)> {
    let raw_conv_id = node
        .children()
        .find(|c| c.has_tag_name("ConversationId"))
        .and_then(|c| c.attribute("Id"))?;
    let id = format!("{CONV_PREFIX}{raw_conv_id}");
    let subject = child_text(node, "ConversationTopic").unwrap_or_default();
    let snippet = child_text(node, "Preview").unwrap_or_default();
    let senders_list: Vec<String> = node
        .children()
        .find(|c| c.has_tag_name("UniqueSenders"))
        .map(|list| {
            list.children()
                .filter(|c| c.has_tag_name("String"))
                .filter_map(|c| c.text().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    let sender = senders_list
        .first()
        .cloned()
        .unwrap_or_default();
    let timestamp_ms = parse_ts(child_text(node, "LastDeliveryTime"));
    let message_count = child_text(node, "MessageCount")
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(1)
        .max(1);
    let unread_count = child_text(node, "UnreadCount")
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(0);
    let unread = unread_count > 0;
    let starred = child_text(node, "FlagStatus")
        .is_some_and(|s| s.eq_ignore_ascii_case("Flagged"));
    let has_attachments =
        child_text(node, "HasAttachments").map(|v| v.eq_ignore_ascii_case("true"));
    let items: Vec<String> = node
        .children()
        .find(|c| c.has_tag_name("ItemIds"))
        .map(|list| {
            list.children()
                .filter(|c| c.has_tag_name("ItemId"))
                .filter_map(|c| c.attribute("Id").map(str::to_string))
                .collect()
        })
        .unwrap_or_default();

    let mut labels = Vec::new();
    if !label.is_empty() {
        labels.push(label.to_string());
    }
    if unread {
        labels.push("UNREAD".to_string());
    }
    if starred {
        labels.push("STARRED".to_string());
    }
    let summary = Summary {
        id,
        sender,
        sender_address: String::new(),
        brand_domain: None,
        authenticity: Authenticity::Unknown,
        subject,
        snippet,
        timestamp_ms,
        message_count,
        unread,
        starred,
        labels: labels.clone(),
        message_labels: vec![labels],
        senders: Vec::new(),
        has_attachments,
        people: Vec::new(),
    };
    Some((summary, items))
}

fn parent_folder_id(node: roxmltree::Node<'_, '_>) -> Option<String> {
    node.children()
        .find(|c| c.has_tag_name("ParentFolderId"))
        .and_then(|c| c.attribute("Id"))
        .map(str::to_string)
}

/// Filters a conversation's `(item_id, folder_label)` list down to only the items that
/// should actually be moved for `change`, leaving Sent Items / Drafts / already-moved items alone.
fn filter_move_targets(items: &[(String, Option<String>)], change: Change) -> Vec<String> {
    items
        .iter()
        .filter(|(_, folder)| match change {
            Change::Archive => !matches!(
                folder.as_deref(),
                Some("ARCHIVE") | Some("SENT") | Some("DRAFT") | Some("TRASH") | Some("SPAM")
            ),
            Change::Unarchive | Change::NotSpam => !matches!(
                folder.as_deref(),
                Some("INBOX") | Some("SENT") | Some("DRAFT") | Some("TRASH")
            ),
            Change::Untrash => matches!(folder.as_deref(), Some("TRASH")),
            Change::Trash => !matches!(folder.as_deref(), Some("TRASH")),
            Change::Spam => !matches!(
                folder.as_deref(),
                Some("SPAM") | Some("SENT") | Some("DRAFT") | Some("TRASH")
            ),
            _ => true,
        })
        .map(|(iid, _)| iid.clone())
        .collect()
}

/// Parses individual `<MoveItemResponseMessage>` nodes so partial failures or stale
/// `ErrorItemNotFound` entries do not abort or get masked silently.
fn parse_move_item_responses(
    xml: &str,
) -> Result<(Vec<String>, usize, usize, Option<(String, String)>)> {
    let doc = roxmltree::Document::parse(xml).context("parsing Exchange MoveItem XML")?;
    let mut moved_new_ids = Vec::new();
    let mut success_count = 0usize;
    let mut not_found_count = 0usize;
    let mut first_err: Option<(String, String)> = None;
    for resp in doc
        .descendants()
        .filter(|n| n.has_tag_name("MoveItemResponseMessage"))
    {
        match resp.attribute("ResponseClass") {
            Some("Success") => {
                success_count += 1;
                if let Some(items_node) = resp.children().find(|n| n.has_tag_name("Items")) {
                    for item in items_node.children().filter(|n| n.is_element()) {
                        if let Some(new_id) = item_id(item) {
                            moved_new_ids.push(new_id);
                        }
                    }
                }
            }
            Some("Error") => {
                let code = child_text(resp, "ResponseCode").unwrap_or_default();
                let text = child_text(resp, "MessageText").unwrap_or_default();
                if code == "ErrorItemNotFound" {
                    not_found_count += 1;
                } else if first_err.is_none() {
                    first_err = Some((code, text));
                }
            }
            _ => {}
        }
    }
    Ok((moved_new_ids, success_count, not_found_count, first_err))
}

fn aggregate_conversation_summary(
    conv_key: &str,
    nodes: &[roxmltree::Node<'_, '_>],
    folder_labels: &[Option<String>],
    recipient_row: bool,
) -> Option<Summary> {
    let latest = *nodes.last()?;
    let latest_label = folder_labels
        .last()
        .and_then(|l| l.as_deref())
        .unwrap_or("");
    let mut base = parse_summary(latest, latest_label, recipient_row)?;
    base.id = conv_key.to_string();
    base.message_count = nodes.len();

    let mut labels = Vec::new();
    let mut message_labels = Vec::with_capacity(nodes.len());
    let mut any_unread = false;
    let mut any_starred = false;
    let mut any_attachments = false;

    for (node, folder_opt) in nodes.iter().zip(folder_labels.iter()) {
        let unread = child_text(*node, "IsRead").is_some_and(|v| v.eq_ignore_ascii_case("false"));
        let starred = node
            .children()
            .find(|c| c.has_tag_name("Flag"))
            .and_then(|f| child_text(f, "FlagStatus"))
            .is_some_and(|s| s.eq_ignore_ascii_case("Flagged"));
        let has_att =
            child_text(*node, "HasAttachments").is_some_and(|v| v.eq_ignore_ascii_case("true"));
        any_unread |= unread;
        any_starred |= starred;
        any_attachments |= has_att;

        let mut msg_lbl = Vec::new();
        if let Some(folder) = folder_opt.as_deref()
            && !folder.is_empty()
        {
            msg_lbl.push(folder.to_string());
            if !labels.iter().any(|l| l == folder) {
                labels.push(folder.to_string());
            }
        }
        if unread {
            msg_lbl.push("UNREAD".to_string());
        }
        if starred {
            msg_lbl.push("STARRED".to_string());
        }
        message_labels.push(msg_lbl);
    }

    if any_unread {
        labels.push("UNREAD".to_string());
    }
    if any_starred {
        labels.push("STARRED".to_string());
    }
    base.unread = any_unread;
    base.starred = any_starred;
    base.has_attachments = Some(any_attachments);
    base.labels = labels;
    base.message_labels = message_labels;
    Some(base)
}

fn parse_summary(
    node: roxmltree::Node<'_, '_>,
    label: &str,
    recipient_row: bool,
) -> Option<Summary> {
    let id = item_id(node)?;
    let from = node
        .children()
        .find(|c| c.has_tag_name("From"))
        .and_then(parse_mailbox)
        .unwrap_or(Person {
            name: String::new(),
            address: String::new(),
        });
    let to = parse_recipients(node, "ToRecipients");
    let (sender, sender_address) = if recipient_row {
        to.first()
            .map(|p| (p.name.clone(), p.address.clone()))
            .unwrap_or_else(|| (from.name.clone(), from.address.clone()))
    } else {
        (from.name.clone(), from.address.clone())
    };
    let subject = child_text(node, "Subject").unwrap_or_default();
    let snippet = child_text(node, "Preview").unwrap_or_default();
    let timestamp_ms = parse_ts(
        child_text(node, "DateTimeReceived").or_else(|| child_text(node, "DateTimeSent")),
    );
    let unread = child_text(node, "IsRead").is_some_and(|v| v.eq_ignore_ascii_case("false"));
    let starred = node
        .children()
        .find(|c| c.has_tag_name("Flag"))
        .and_then(|f| child_text(f, "FlagStatus"))
        .is_some_and(|s| s.eq_ignore_ascii_case("Flagged"));
    let has_attachments =
        child_text(node, "HasAttachments").map(|v| v.eq_ignore_ascii_case("true"));
    let mut labels = Vec::new();
    if !label.is_empty() {
        labels.push(label.to_string());
    }
    if unread {
        labels.push("UNREAD".to_string());
    }
    if starred {
        labels.push("STARRED".to_string());
    }
    let senders = if from.address.is_empty() {
        Vec::new()
    } else {
        vec![from.address.to_ascii_lowercase()]
    };
    let people = vec![Met {
        from: from.clone(),
        to,
        cc: Vec::new(),
        timestamp_ms,
        sent: recipient_row,
    }];
    Some(Summary {
        id,
        sender,
        sender_address,
        brand_domain: None,
        authenticity: Authenticity::Unknown,
        subject,
        snippet,
        timestamp_ms,
        message_count: 1,
        unread,
        starred,
        labels: labels.clone(),
        message_labels: vec![labels],
        senders,
        has_attachments,
        people,
    })
}

fn parse_message(node: roxmltree::Node<'_, '_>, key: &str, own_email: &str) -> Message {
    parse_message_with_inline(node, key, own_email).0
}

/// Parses an Exchange message node and returns `(Message, inline_cid_attachments)` where each
/// inline entry is `(attachment_id, content_id, mime)` for `cid:` resolution.
fn parse_message_with_inline(
    node: roxmltree::Node<'_, '_>,
    key: &str,
    own_email: &str,
) -> (Message, Vec<(String, String, String)>) {
    let from = node
        .children()
        .find(|c| c.has_tag_name("From"))
        .and_then(parse_mailbox)
        .unwrap_or(Person {
            name: String::new(),
            address: String::new(),
        });
    let to = parse_recipients(node, "ToRecipients");
    let cc = parse_recipients(node, "CcRecipients");
    let bcc = parse_recipients(node, "BccRecipients");
    let reply_to = parse_recipients(node, "ReplyTo").into_iter().next();
    let timestamp_ms = parse_ts(
        child_text(node, "DateTimeReceived").or_else(|| child_text(node, "DateTimeSent")),
    );
    let unread = child_text(node, "IsRead").is_some_and(|v| v.eq_ignore_ascii_case("false"));
    let message_id = child_text(node, "InternetMessageId").unwrap_or_default();
    let references = child_text(node, "References")
        .map(|r| r.split_whitespace().map(str::to_string).collect())
        .unwrap_or_default();

    let body_node = node.children().find(|c| c.has_tag_name("Body"));
    let body_text = body_node.and_then(|b| b.text()).unwrap_or_default();
    let is_html = body_node
        .and_then(|b| b.attribute("BodyType"))
        .is_some_and(|t| t.eq_ignore_ascii_case("HTML"));
    let (blocks, html) = if is_html {
        (crate::rich::from_html(body_text), Some(body_text.to_string()))
    } else {
        (
            crate::rich::from_text(body_text.lines().map(str::to_string).collect()),
            None,
        )
    };
    let snippet = child_text(node, "Preview").unwrap_or_default();

    let mut inline_cids = Vec::new();
    let attachments = node
        .children()
        .find(|c| c.has_tag_name("Attachments"))
        .map(|list| {
            list.children()
                .filter(|c| c.has_tag_name("FileAttachment"))
                .filter_map(|att| {
                    let att_id = att
                        .children()
                        .find(|c| c.has_tag_name("AttachmentId"))
                        .and_then(|c| c.attribute("Id"))?
                        .to_string();
                    let name = child_text(att, "Name").unwrap_or_else(|| "attachment".into());
                    let mime = child_text(att, "ContentType")
                        .unwrap_or_else(|| "application/octet-stream".into());
                    let size = child_text(att, "Size")
                        .and_then(|s| s.parse::<u64>().ok())
                        .unwrap_or(0);
                    let is_inline = child_text(att, "IsInline")
                        .is_some_and(|v| v.eq_ignore_ascii_case("true"));
                    if is_inline {
                        if let Some(cid) = child_text(att, "ContentId")
                            .map(|c| c.trim_matches(['<', '>']).to_string())
                            .filter(|c| !c.is_empty())
                            && size <= MAX_INLINE_IMAGE_BYTES
                            && mime.starts_with("image/")
                        {
                            inline_cids.push((att_id, cid, mime));
                        }
                        return None;
                    }
                    Some(Attachment {
                        message_id: key.to_string(),
                        attachment_id: att_id,
                        name,
                        mime,
                        size,
                    })
                })
                .collect()
        })
        .unwrap_or_default();

    let others: Vec<String> = to
        .iter()
        .chain(cc.iter())
        .map(|p| p.address.clone())
        .filter(|a| !a.is_empty() && !a.eq_ignore_ascii_case(own_email))
        .collect();
    let own_copy = !own_email.is_empty() && from.address.eq_ignore_ascii_case(own_email);

    let msg = Message {
        key: key.to_string(),
        address: from.address.clone(),
        sender: from.name.clone(),
        from,
        to,
        cc,
        bcc,
        reply_to,
        attachments,
        unsubscribe: None,
        message_id,
        references,
        others,
        delivered_to: Vec::new(),
        snippet,
        timestamp_ms,
        blocks,
        html,
        authenticity: Authenticity::Unknown,
        own_copy,
        unread,
        bin: None,
    };
    (msg, inline_cids)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_exchange_host_and_endpoint() {
        let s = Server::new(
            "https://Mailbox.Symmetron.ru/EWS/Exchange.asmx",
            "symmetron\\Georgii.Kovalev",
        );
        assert_eq!(s.host, "mailbox.symmetron.ru");
        assert_eq!(
            s.endpoint().unwrap(),
            "https://mailbox.symmetron.ru/EWS/Exchange.asmx"
        );
    }

    #[test]
    fn escapes_xml_special_chars() {
        assert_eq!(
            xml_escape("a < b & \"c\" 'd' > e"),
            "a &lt; b &amp; &quot;c&quot; &apos;d&apos; &gt; e"
        );
    }

    #[test]
    fn parses_find_conversation() {
        let xml = r#"<Conversation>
          <ConversationId Id="AAQk123"/>
          <ConversationTopic>Project Sync</ConversationTopic>
          <UniqueSenders><String>Alice</String><String>Bob</String></UniqueSenders>
          <LastDeliveryTime>2026-12-15T12:00:00Z</LastDeliveryTime>
          <MessageCount>3</MessageCount>
          <UnreadCount>1</UnreadCount>
          <HasAttachments>true</HasAttachments>
          <FlagStatus>Flagged</FlagStatus>
          <ItemIds><ItemId Id="i1"/><ItemId Id="i2"/><ItemId Id="i3"/></ItemIds>
        </Conversation>"#;
        let doc = roxmltree::Document::parse(xml).unwrap();
        let (sum, items) = parse_conversation(doc.root_element(), "INBOX").unwrap();
        assert_eq!(sum.id, "conv:AAQk123");
        assert_eq!(sum.subject, "Project Sync");
        assert_eq!(sum.sender, "Alice");
        assert_eq!(sum.message_count, 3);
        assert!(sum.unread);
        assert!(sum.starred);
        assert_eq!(items, vec!["i1", "i2", "i3"]);
    }

    #[test]
    fn filters_move_targets_by_folder_and_parses_move_responses() {
        let items = vec![
            ("m_inbox".to_string(), Some("INBOX".to_string())),
            ("m_sent".to_string(), Some("SENT".to_string())),
            ("m_archive".to_string(), Some("ARCHIVE".to_string())),
            ("m_trash".to_string(), Some("TRASH".to_string())),
            ("m_custom".to_string(), Some("fld_123".to_string())),
        ];
        assert_eq!(
            filter_move_targets(&items, Change::Archive),
            vec!["m_inbox", "m_custom"]
        );
        assert_eq!(
            filter_move_targets(&items, Change::Unarchive),
            vec!["m_archive", "m_custom"]
        );
        assert_eq!(
            filter_move_targets(&items, Change::Untrash),
            vec!["m_trash"]
        );
        assert_eq!(
            filter_move_targets(&items, Change::Trash),
            vec!["m_inbox", "m_sent", "m_archive", "m_custom"]
        );

        let xml = r#"<m:MoveItemResponse>
          <m:ResponseMessages>
            <m:MoveItemResponseMessage ResponseClass="Success">
              <m:ResponseCode>NoError</m:ResponseCode>
              <m:Items><t:Message><t:ItemId Id="NEW_1"/></t:Message></m:Items>
            </m:MoveItemResponseMessage>
            <m:MoveItemResponseMessage ResponseClass="Error">
              <m:ResponseCode>ErrorItemNotFound</m:ResponseCode>
              <m:MessageText>The specified object was not found.</m:MessageText>
            </m:MoveItemResponseMessage>
          </m:ResponseMessages>
        </m:MoveItemResponse>"#;
        let (moved, ok_count, not_found, err) = parse_move_item_responses(xml).unwrap();
        assert_eq!(moved, vec!["NEW_1"]);
        assert_eq!(ok_count, 1);
        assert_eq!(not_found, 1);
        assert!(err.is_none());
    }

    #[test]
    fn aggregate_summary_uses_real_folder_labels_instead_of_inbox() {
        let xml = r#"<Root>
          <Message>
            <ItemId Id="1"/>
            <ParentFolderId Id="arch_id"/>
            <Subject>Test</Subject>
            <DateTimeReceived>2026-12-20T10:00:00Z</DateTimeReceived>
            <IsRead>true</IsRead>
          </Message>
          <Message>
            <ItemId Id="2"/>
            <ParentFolderId Id="sent_id"/>
            <Subject>Re: Test</Subject>
            <DateTimeReceived>2026-12-20T11:00:00Z</DateTimeReceived>
            <IsRead>true</IsRead>
          </Message>
        </Root>"#;
        let doc = roxmltree::Document::parse(xml).unwrap();
        let nodes: Vec<_> = doc.descendants().filter(|n| is_mail_node(*n)).collect();
        let folders = vec![Some("ARCHIVE".to_string()), Some("SENT".to_string())];
        let sum = aggregate_conversation_summary("conv:X", &nodes, &folders, false).unwrap();
        assert_eq!(sum.labels, vec!["ARCHIVE", "SENT"]);
        assert!(!sum.labels.iter().any(|l| l == "INBOX"));
        assert_eq!(sum.message_labels.len(), 2);
        assert_eq!(sum.message_labels[0], vec!["ARCHIVE"]);
        assert_eq!(sum.message_labels[1], vec!["SENT"]);
    }
}
