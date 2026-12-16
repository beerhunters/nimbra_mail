//! Automatic mail rules (filters): matches incoming inbox messages by subject, sender,
//! or preview snippet and automatically archives, moves to a folder/label, marks read,
//! stars, or trashes them across all providers (Exchange EWS, IMAP, Gmail, Microsoft, JMAP).

use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::mail::{self, Change, Summary, View};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct MailRule {
    pub id: String,
    pub name: String,
    pub enabled: bool,
    /// Optional account id (`None` = applies to all accounts).
    pub account_id: Option<String>,
    /// Case-insensitive substring match against the thread subject.
    pub subject_contains: String,
    /// Case-insensitive substring match against sender name or email address.
    pub from_contains: String,
    /// Case-insensitive substring match against the snippet/preview text.
    pub snippet_contains: String,
    /// Action: move out of inbox into Archive (Done).
    pub archive: bool,
    /// Action: move into a specific folder/label (matched by label id or name, created if absent).
    pub move_to_label: Option<String>,
    /// Action: mark as read.
    pub mark_read: bool,
    /// Action: star/flag.
    pub star: bool,
    /// Action: move to Trash.
    pub trash: bool,
}

impl Default for MailRule {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            enabled: true,
            account_id: None,
            subject_contains: String::new(),
            from_contains: String::new(),
            snippet_contains: String::new(),
            archive: true,
            move_to_label: None,
            mark_read: false,
            star: false,
            trash: false,
        }
    }
}

impl MailRule {
    pub fn has_condition(&self) -> bool {
        !self.subject_contains.trim().is_empty()
            || !self.from_contains.trim().is_empty()
            || !self.snippet_contains.trim().is_empty()
    }

    pub fn has_action(&self) -> bool {
        self.archive
            || self
                .move_to_label
                .as_deref()
                .is_some_and(|s| !s.trim().is_empty())
            || self.mark_read
            || self.star
            || self.trash
    }

    pub fn applies_to_account(&self, account_id: &str) -> bool {
        match self.account_id.as_deref() {
            None | Some("") => true,
            Some(target) => target == account_id,
        }
    }

    pub fn matches(&self, account_id: &str, summary: &Summary) -> bool {
        if !self.enabled || !self.has_condition() || !self.has_action() {
            return false;
        }
        if !self.applies_to_account(account_id) {
            return false;
        }
        let subj_q = self.subject_contains.trim().to_lowercase();
        if !subj_q.is_empty() && !summary.subject.to_lowercase().contains(&subj_q) {
            return false;
        }
        let from_q = self.from_contains.trim().to_lowercase();
        if !from_q.is_empty() {
            let in_name = summary.sender.to_lowercase().contains(&from_q);
            let in_addr = summary.sender_address.to_lowercase().contains(&from_q);
            if !in_name && !in_addr {
                return false;
            }
        }
        let snip_q = self.snippet_contains.trim().to_lowercase();
        if !snip_q.is_empty() && !summary.snippet.to_lowercase().contains(&snip_q) {
            return false;
        }
        true
    }

    /// Whether a match should suppress the desktop push notification for this message.
    pub fn suppresses_notification(&self) -> bool {
        self.archive
            || self.trash
            || self.mark_read
            || self
                .move_to_label
                .as_deref()
                .is_some_and(|s| !s.trim().is_empty())
    }

    pub fn describe_condition(&self) -> String {
        let mut parts = Vec::new();
        if !self.from_contains.trim().is_empty() {
            parts.push(format!("От: «{}»", self.from_contains.trim()));
        }
        if !self.subject_contains.trim().is_empty() {
            parts.push(format!("Тема: «{}»", self.subject_contains.trim()));
        }
        if !self.snippet_contains.trim().is_empty() {
            parts.push(format!("Текст: «{}»", self.snippet_contains.trim()));
        }
        parts.join(" и ")
    }

    pub fn describe_action(&self) -> String {
        let mut parts = Vec::new();
        if self.trash {
            parts.push("В корзину".to_string());
        } else {
            if let Some(folder) = self
                .move_to_label
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                parts.push(format!("В папку «{folder}»"));
            } else if self.archive {
                parts.push("В архив".to_string());
            }
            if self.mark_read {
                parts.push("Прочитано".to_string());
            }
            if self.star {
                parts.push("Звезда".to_string());
            }
        }
        parts.join(" · ")
    }
}

/// Resolves a label/folder name (or id) on `client`, creating it if it doesn't exist yet.
fn resolve_or_create_label(client: &mail::Client, target: &str) -> Result<String> {
    let target = target.trim();
    let labels = client.labels()?;
    if let Some(existing) = labels
        .iter()
        .find(|l| l.id == target || l.name.eq_ignore_ascii_case(target))
    {
        return Ok(existing.id.clone());
    }
    let created = client.create_label(target)?;
    Ok(created.id)
}

/// Applies all matching `rules` to a single thread `summary`.
/// Returns `(matched_any, suppress_notification)`.
pub fn apply_to_summary(
    client: &mail::Client,
    account_id: &str,
    summary: &Summary,
    rules: &[MailRule],
) -> (bool, bool) {
    let mut matched_any = false;
    let mut suppress = false;
    let mut trashed = false;
    let mut moved = false;

    for rule in rules {
        if !rule.matches(account_id, summary) {
            continue;
        }
        matched_any = true;
        if rule.suppresses_notification() {
            suppress = true;
        }
        if rule.trash && !trashed {
            if let Err(err) = client.change(&summary.id, Change::Trash) {
                eprintln!("nimbra: rule {:?} trash failed: {err}", rule.name);
            } else {
                trashed = true;
            }
            continue;
        }
        if trashed {
            continue;
        }
        if rule.mark_read && summary.unread {
            if let Err(err) = client.change(&summary.id, Change::MarkRead) {
                eprintln!("nimbra: rule {:?} mark_read failed: {err}", rule.name);
            }
        }
        if rule.star && !summary.starred {
            if let Err(err) = client.change(&summary.id, Change::Star) {
                eprintln!("nimbra: rule {:?} star failed: {err}", rule.name);
            }
        }
        if !moved {
            if let Some(folder) = rule
                .move_to_label
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                match resolve_or_create_label(client, folder) {
                    Ok(label_id) => {
                        let already_there = summary
                            .labels
                            .iter()
                            .any(|l| l == &label_id || l.eq_ignore_ascii_case(folder));
                        let in_inbox = summary
                            .labels
                            .iter()
                            .any(|l| l.eq_ignore_ascii_case("INBOX"));
                        if !already_there || in_inbox {
                            match client.relabel(&summary.id, &[label_id.as_str()], &["INBOX"]) {
                                Ok(()) => moved = true,
                                Err(err) => {
                                    eprintln!(
                                        "nimbra: rule {:?} move to {folder:?} failed: {err}",
                                        rule.name
                                    )
                                }
                            }
                        }
                    }
                    Err(err) => {
                        eprintln!("nimbra: rule {:?} resolve {folder:?} failed: {err}", rule.name)
                    }
                }
            } else if rule.archive
                && summary
                    .labels
                    .iter()
                    .any(|l| l.eq_ignore_ascii_case("INBOX"))
            {
                if let Err(err) = client.change(&summary.id, Change::Archive) {
                    eprintln!("nimbra: rule {:?} archive failed: {err}", rule.name);
                } else {
                    moved = true;
                }
            }
        }
    }
    (matched_any, suppress)
}

/// Applies active rules to newly arrived thread IDs before notifications are shown.
/// Returns `(remaining_ids_to_notify, matched_count)`.
pub fn apply_to_incoming(
    client: &mail::Client,
    account_id: &str,
    fresh: Vec<String>,
    rules: &[MailRule],
) -> (Vec<String>, usize) {
    let active: Vec<&MailRule> = rules
        .iter()
        .filter(|r| r.enabled && r.has_condition() && r.has_action() && r.applies_to_account(account_id))
        .collect();
    if active.is_empty() || fresh.is_empty() {
        return (fresh, 0);
    }
    let active_owned: Vec<MailRule> = active.into_iter().cloned().collect();
    let mut kept = Vec::with_capacity(fresh.len());
    let mut matched = 0usize;
    for id in fresh {
        match client.summary(&id, false) {
            Ok(summary) => {
                let (hit, suppress) = apply_to_summary(client, account_id, &summary, &active_owned);
                if hit {
                    matched += 1;
                }
                if !suppress {
                    kept.push(id);
                }
            }
            Err(_) => kept.push(id),
        }
    }
    (kept, matched)
}

/// Applies active rules across Inbox and Archive (Done) threads with pagination
/// (for the manual "Apply to all mail" action). Returns the number of threads matched.
pub fn apply_to_all_mail(
    client: &mail::Client,
    account_id: &str,
    rules: &[MailRule],
    max_pages: usize,
) -> Result<usize> {
    let active: Vec<MailRule> = rules
        .iter()
        .filter(|r| {
            r.enabled && r.has_condition() && r.has_action() && r.applies_to_account(account_id)
        })
        .cloned()
        .collect();
    if active.is_empty() {
        return Ok(0);
    }
    let mut seen = std::collections::HashSet::new();
    let mut matched = 0usize;
    let pages = max_pages.clamp(1, 10);
    for view in [View::Inbox, View::Done] {
        let mut page: Option<String> = None;
        for _ in 0..pages {
            let Ok((threads, next)) = client.threads_page(view, None, 100, page.as_deref()) else {
                break;
            };
            if threads.is_empty() {
                break;
            }
            for summary in &threads {
                if !seen.insert(summary.id.clone()) {
                    continue;
                }
                let (hit, _) = apply_to_summary(client, account_id, summary, &active);
                if hit {
                    matched += 1;
                }
            }
            if next.is_none() {
                break;
            }
            page = next;
        }
    }
    Ok(matched)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(subject: &str, sender: &str, addr: &str, snippet: &str) -> Summary {
        Summary {
            id: "t1".into(),
            sender: sender.into(),
            sender_address: addr.into(),
            subject: subject.into(),
            snippet: snippet.into(),
            date_ms: 0,
            unread: true,
            starred: false,
            has_attachments: None,
            count: 1,
            labels: vec!["INBOX".into()],
            draft: None,
            brand_domain: None,
            sender_verified: false,
        }
    }

    #[test]
    fn matches_case_insensitive_russian_and_english() {
        let rule = MailRule {
            id: "r1".into(),
            name: "Отчёты".into(),
            enabled: true,
            account_id: None,
            subject_contains: "отчёт".into(),
            from_contains: "@jira".into(),
            snippet_contains: String::new(),
            archive: true,
            ..Default::default()
        };
        let hit = sample("Ежедневный ОТЧЁТ по задачам", "Jira Bot", "bot@jira.local", "");
        let miss = sample("Ежедневный ОТЧЁТ", "Иван", "ivan@company.ru", "");
        assert!(rule.matches("acc1", &hit));
        assert!(!rule.matches("acc1", &miss));
    }
}
