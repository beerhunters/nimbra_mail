//! Microsoft Exchange Web Services (EWS) provider for on-premise Exchange Server
//! (2013 SP1, 2016, 2019) over HTTPS with Basic authentication (`DOMAIN\user` or UPN).
//!
//! Security notes:
//! - Always connects over HTTPS (`tls::https_agent()`, strict certificate verification).
//! - Password is stored exclusively in the OS keychain (`secret_store`), never on disk or
//!   in logs/errors.
//! - All dynamic XML values are escaped via `xml_escape`; responses are parsed safely with
//!   `roxmltree` (no DTD/entity expansion).

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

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
    sync_state: Mutex<Option<String>>,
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
            sync_state: Mutex::new(None),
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

    /// Resolves or creates an Archive folder so `Change::Archive` works even on Exchange
    /// mailboxes that don't have a built-in `archive` distinguished folder.
    fn archive_folder_xml(&self) -> Result<String> {
        if let Ok(id) = self.distinguished_folder_id("archive") {
            return Ok(format!(r#"<t:FolderId Id="{}"/>"#, xml_escape(&id)));
        }
        // Fallback: look for a custom "Archive" folder or create one.
        let folders = self.user_folders()?;
        if let Some(f) = folders
            .iter()
            .find(|f| f.name.eq_ignore_ascii_case("Archive") || f.name == "Архив")
        {
            return Ok(format!(r#"<t:FolderId Id="{}"/>"#, xml_escape(&f.id)));
        }
        let created = self.create_label("Archive")?;
        Ok(format!(
            r#"<t:FolderId Id="{}"/>"#,
            xml_escape(&created.id)
        ))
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

        // Collect known system folder IDs so we don't duplicate standard mailboxes as labels.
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

    fn build_message_xml(&self, outgoing: &Outgoing) -> String {
        let subject = xml_escape(&outgoing.subject);
        let (body_type, body_content) = match &outgoing.html {
            Some(html) if !html.trim().is_empty() => ("HTML", html.as_str()),
            _ => ("Text", outgoing.body.as_str()),
        };
        let to_xml = recipients_xml("ToRecipients", &outgoing.to);
        let cc_xml = recipients_xml("CcRecipients", &outgoing.cc);
        let bcc_xml = recipients_xml("BccRecipients", &outgoing.bcc);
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
      {to_xml}
      {cc_xml}
      {bcc_xml}
      {in_reply_to}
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
        let state = self.sync_inbox(None)?.0;
        *self
            .sync_state
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(state.clone());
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
    }

    fn keep_rows_in(&self, _store: &Arc<Store>) {}

    fn history(&self, start: &str) -> Result<Changes> {
        let token = (!start.is_empty()).then_some(start);
        let (latest, threads, new_unread_inbox) = self.sync_inbox(token)?;
        *self
            .sync_state
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(latest.clone());
        Ok(Changes {
            latest,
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
        let (label_tag, folder_xml) = self.folder_xml_for(base, label_id)?;
        let effective_label = if label_tag == "LABEL" {
            label_id.unwrap_or("INBOX").to_string()
        } else {
            label_tag.to_string()
        };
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
        for node in doc.descendants().filter(|n| n.has_tag_name("Message")) {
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
        let xml = self.fetch_message_node(id, false)?;
        let doc = roxmltree::Document::parse(&xml).context("parsing Exchange GetItem XML")?;
        let node = doc
            .descendants()
            .find(|n| n.has_tag_name("Message"))
            .ok_or_else(|| anyhow!("message not found"))?;
        parse_summary(node, "INBOX", recipient)
            .ok_or_else(|| anyhow!("could not parse Exchange message summary"))
    }

    fn thread(&self, id: &str) -> Result<Vec<Message>> {
        let xml = self.fetch_message_node(id, false)?;
        let doc = roxmltree::Document::parse(&xml).context("parsing Exchange GetItem XML")?;
        let node = doc
            .descendants()
            .find(|n| n.has_tag_name("Message"))
            .ok_or_else(|| anyhow!("message not found"))?;
        Ok(vec![parse_message(node, id, &self.email)])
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
        let escaped_id = xml_escape(id);
        let body = match change {
            Change::MarkRead | Change::MarkUnread => {
                let val = if matches!(change, Change::MarkRead) {
                    "true"
                } else {
                    "false"
                };
                format!(
                    r#"<m:UpdateItem MessageDisposition="SaveOnly" ConflictResolution="AlwaysOverwrite">
  <m:ItemChanges>
    <t:ItemChange>
      <t:ItemId Id="{escaped_id}"/>
      <t:Updates>
        <t:SetItemField>
          <t:FieldURI FieldURI="message:IsRead"/>
          <t:Message><t:IsRead>{val}</t:IsRead></t:Message>
        </t:SetItemField>
      </t:Updates>
    </t:ItemChange>
  </m:ItemChanges>
</m:UpdateItem>"#
                )
            }
            Change::Star | Change::Unstar => {
                let status = if matches!(change, Change::Star) {
                    "Flagged"
                } else {
                    "NotFlagged"
                };
                format!(
                    r#"<m:UpdateItem MessageDisposition="SaveOnly" ConflictResolution="AlwaysOverwrite">
  <m:ItemChanges>
    <t:ItemChange>
      <t:ItemId Id="{escaped_id}"/>
      <t:Updates>
        <t:SetItemField>
          <t:FieldURI FieldURI="item:Flag"/>
          <t:Message><t:Flag><t:FlagStatus>{status}</t:FlagStatus></t:Flag></t:Message>
        </t:SetItemField>
      </t:Updates>
    </t:ItemChange>
  </m:ItemChanges>
</m:UpdateItem>"#
                )
            }
            Change::Archive => {
                let dest = self.archive_folder_xml()?;
                format!(
                    r#"<m:MoveItem>
  <m:ToFolderId>{dest}</m:ToFolderId>
  <m:ItemIds><t:ItemId Id="{escaped_id}"/></m:ItemIds>
</m:MoveItem>"#
                )
            }
            Change::Unarchive | Change::Untrash | Change::NotSpam => format!(
                r#"<m:MoveItem>
  <m:ToFolderId><t:DistinguishedFolderId Id="inbox"/></m:ToFolderId>
  <m:ItemIds><t:ItemId Id="{escaped_id}"/></m:ItemIds>
</m:MoveItem>"#
            ),
            Change::Trash => format!(
                r#"<m:MoveItem>
  <m:ToFolderId><t:DistinguishedFolderId Id="deleteditems"/></m:ToFolderId>
  <m:ItemIds><t:ItemId Id="{escaped_id}"/></m:ItemIds>
</m:MoveItem>"#
            ),
            Change::Spam => format!(
                r#"<m:MoveItem>
  <m:ToFolderId><t:DistinguishedFolderId Id="junkemail"/></m:ToFolderId>
  <m:ItemIds><t:ItemId Id="{escaped_id}"/></m:ItemIds>
</m:MoveItem>"#
            ),
        };
        let xml = self.soap(&body)?;
        check_soap_ok(&xml)?;
        self.bump_writes();
        Ok(())
    }

    fn draft_for_thread(&self, thread_id: &str) -> Result<Draft> {
        self.draft(thread_id)
    }

    fn draft(&self, id: &str) -> Result<Draft> {
        let xml = match self.fetch_message_node(id, false) {
            Ok(xml) => xml,
            Err(_) => return Err(DraftGone.into()),
        };
        let doc = roxmltree::Document::parse(&xml).map_err(|_| anyhow!(DraftGone))?;
        let node = doc
            .descendants()
            .find(|n| n.has_tag_name("Message"))
            .ok_or_else(|| anyhow!(DraftGone))?;
        let msg = parse_message(node, id, &self.email);
        let subject = child_text(node, "Subject").unwrap_or_default();
        let plain = msg
            .blocks
            .iter()
            .map(|b| b.text.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        let (body, quoted) = mail::split_quote(&plain);
        Ok(Draft {
            id: id.to_string(),
            thread_id: id.to_string(),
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
        self.delete_thread(id)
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
        Ok(())
    }

    fn add_label(&self, id: &str, label_id: &str) -> Result<()> {
        let body = format!(
            r#"<m:MoveItem>
  <m:ToFolderId><t:FolderId Id="{}"/></m:ToFolderId>
  <m:ItemIds><t:ItemId Id="{}"/></m:ItemIds>
</m:MoveItem>"#,
            xml_escape(label_id),
            xml_escape(id)
        );
        let xml = self.soap(&body)?;
        check_soap_ok(&xml)?;
        self.bump_writes();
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
            let body = format!(
                r#"<m:GetFolder>
  <m:FolderShape><t:BaseShape>Default</t:BaseShape></m:FolderShape>
  <m:FolderIds>{folder_xml}</m:FolderIds>
</m:GetFolder>"#
            );
            if let Ok(xml) = self.soap(&body)
                && let Ok(doc) = roxmltree::Document::parse(&xml)
                && let Some(folder) = doc.descendants().find(|n| n.has_tag_name("Folder"))
            {
                let total = child_text(folder, "TotalCount")
                    .and_then(|s| s.parse::<u32>().ok())
                    .unwrap_or(0);
                let unread = child_text(folder, "UnreadCount")
                    .and_then(|s| s.parse::<u32>().ok())
                    .unwrap_or(0);
                out.insert(label_id.clone(), (unread, total));
            }
        }
        out
    }

    fn unread_elsewhere(&self) -> Result<u32> {
        Ok(0)
    }

    fn resolve_names(&self, query: &str) -> Result<Vec<Person>> {
        let q = query.trim();
        if q.chars().count() < 2 {
            return Ok(Vec::new());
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
        Ok(out)
    }
}

impl Client {
    /// Incremental sync of Inbox via `SyncFolderItems`.
    fn sync_inbox(&self, state: Option<&str>) -> Result<(String, Vec<String>, Vec<String>)> {
        let sync_tag = state
            .map(|s| format!("<m:SyncState>{}</m:SyncState>", xml_escape(s)))
            .unwrap_or_default();
        let body = format!(
            r#"<m:SyncFolderItems>
  <m:ItemShape><t:BaseShape>IdOnly</t:BaseShape>
    <t:AdditionalProperties>
      <t:FieldURI FieldURI="message:IsRead"/>
    </t:AdditionalProperties>
  </m:ItemShape>
  <m:SyncFolderId><t:DistinguishedFolderId Id="inbox"/></m:SyncFolderId>
  {sync_tag}
  <m:MaxChangesReturned>100</m:MaxChangesReturned>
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
        if state.is_none() {
            return Ok((latest, Vec::new(), Vec::new()));
        }
        let mut threads = Vec::new();
        let mut new_unread = Vec::new();
        for change in doc.descendants() {
            if change.has_tag_name("Create") {
                if let Some(msg) = change.children().find(|c| c.has_tag_name("Message")) {
                    if let Some(id) = item_id(msg) {
                        let unread = child_text(msg, "IsRead")
                            .is_some_and(|v| v.eq_ignore_ascii_case("false"));
                        threads.push(id.clone());
                        if unread {
                            new_unread.push(id);
                        }
                    }
                }
            } else if change.has_tag_name("Update") || change.has_tag_name("ReadFlagChange") {
                if let Some(id) = change
                    .descendants()
                    .find(|c| c.has_tag_name("ItemId"))
                    .and_then(|c| c.attribute("Id"))
                {
                    threads.push(id.to_string());
                }
            } else if change.has_tag_name("Delete") {
                if let Some(id) = change
                    .descendants()
                    .find(|c| c.has_tag_name("ItemId"))
                    .and_then(|c| c.attribute("Id"))
                {
                    threads.push(id.to_string());
                }
            }
        }
        Ok((latest, threads, new_unread))
    }
}

// ---------------------------------------------------------------- XML helpers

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
        // Extract address from "Name <a@b.c>" or bare "a@b.c".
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
    let mut labels = vec![label.to_string()];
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

    let attachments = node
        .children()
        .find(|c| c.has_tag_name("Attachments"))
        .map(|list| {
            list.children()
                .filter(|c| c.has_tag_name("FileAttachment"))
                .filter_map(|att| {
                    let is_inline = child_text(att, "IsInline")
                        .is_some_and(|v| v.eq_ignore_ascii_case("true"));
                    if is_inline {
                        return None;
                    }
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

    Message {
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
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_exchange_host_and_endpoint() {
        let s = Server::new("https://Mailbox.Symmetron.ru/EWS/Exchange.asmx", "symmetron\\Georgii.Kovalev");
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
    fn parses_find_item_summary() {
        let xml = r#"<Message>
          <ItemId Id="AAMk123"/>
          <Subject>Quarterly Report</Subject>
          <DateTimeReceived>2026-12-15T09:00:00Z</DateTimeReceived>
          <HasAttachments>true</HasAttachments>
          <From><Mailbox><Name>Alice</Name><EmailAddress>alice@symmetron.ru</EmailAddress></Mailbox></From>
          <IsRead>false</IsRead>
          <Preview>Please find attached...</Preview>
        </Message>"#;
        let doc = roxmltree::Document::parse(xml).unwrap();
        let sum = parse_summary(doc.root_element(), "INBOX", false).unwrap();
        assert_eq!(sum.id, "AAMk123");
        assert_eq!(sum.sender, "Alice");
        assert_eq!(sum.sender_address, "alice@symmetron.ru");
        assert_eq!(sum.subject, "Quarterly Report");
        assert!(sum.unread);
        assert_eq!(sum.has_attachments, Some(true));
    }
}
