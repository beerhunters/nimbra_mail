//! Automatic mail rules (filters): matches incoming and existing messages by subject,
//! sender, recipient, preview snippet, exclusions, or attachment flag, and automatically
//! archives, moves to a folder/label, marks read, stars, or trashes them across all
//! providers (Exchange EWS, IMAP, Gmail, Microsoft, JMAP).

use std::collections::{HashMap, HashSet};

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
    /// Case-insensitive substring (comma-separated OR) match against the thread subject.
    pub subject_contains: String,
    /// Case-insensitive substring (comma-separated OR) match against sender name or email.
    pub from_contains: String,
    /// Case-insensitive substring (comma-separated OR) match against To/Cc recipients.
    pub to_contains: String,
    /// Case-insensitive substring (comma-separated OR) match against the snippet/preview text.
    pub snippet_contains: String,
    /// Case-insensitive exclusion terms (comma-separated): if any appears in subject/sender/snippet,
    /// the rule does NOT match.
    pub exclude_contains: String,
    /// When `Some(true)`, matches only threads with attachments.
    pub has_attachments: Option<bool>,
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
    /// When `true`, stop evaluating later rules after this rule matches.
    pub stop_processing: bool,
    /// How many times this rule has matched messages (persisted counter).
    pub hit_count: u64,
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
            to_contains: String::new(),
            snippet_contains: String::new(),
            exclude_contains: String::new(),
            has_attachments: None,
            archive: true,
            move_to_label: None,
            mark_read: false,
            star: false,
            trash: false,
            stop_processing: false,
            hit_count: 0,
        }
    }
}

/// Checks if any comma-separated term in `pattern` matches `haystack` (case-insensitive).
fn any_term_matches(pattern: &str, haystack: &str) -> bool {
    let h = haystack.to_lowercase();
    pattern
        .split(',')
        .map(|t| t.trim().to_lowercase())
        .filter(|t| !t.is_empty())
        .any(|term| h.contains(&term))
}

impl MailRule {
    pub fn has_condition(&self) -> bool {
        !self.subject_contains.trim().is_empty()
            || !self.from_contains.trim().is_empty()
            || !self.to_contains.trim().is_empty()
            || !self.snippet_contains.trim().is_empty()
            || self.has_attachments.is_some()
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
        if !self.subject_contains.trim().is_empty()
            && !any_term_matches(&self.subject_contains, &summary.subject)
        {
            return false;
        }
        if !self.from_contains.trim().is_empty() {
            let from_text = format!(
                "{} {} {}",
                summary.sender,
                summary.sender_address,
                summary.senders.join(" ")
            );
            if !any_term_matches(&self.from_contains, &from_text) {
                return false;
            }
        }
        if !self.to_contains.trim().is_empty() {
            let to_text = summary
                .people
                .iter()
                .flat_map(|m| m.to.iter().chain(m.cc.iter()))
                .map(|p| format!("{} {}", p.name, p.address))
                .collect::<Vec<_>>()
                .join(" ");
            if !any_term_matches(&self.to_contains, &to_text) {
                return false;
            }
        }
        if !self.snippet_contains.trim().is_empty()
            && !any_term_matches(&self.snippet_contains, &summary.snippet)
        {
            return false;
        }
        if let Some(want_att) = self.has_attachments
            && summary.has_attachments != Some(want_att)
        {
            return false;
        }
        if !self.exclude_contains.trim().is_empty() {
            let combined = format!(
                "{} {} {} {}",
                summary.subject, summary.sender, summary.sender_address, summary.snippet
            );
            if any_term_matches(&self.exclude_contains, &combined) {
                return false;
            }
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
        if !self.to_contains.trim().is_empty() {
            parts.push(format!("Кому: «{}»", self.to_contains.trim()));
        }
        if !self.subject_contains.trim().is_empty() {
            parts.push(format!("Тема: «{}»", self.subject_contains.trim()));
        }
        if !self.snippet_contains.trim().is_empty() {
            parts.push(format!("Текст: «{}»", self.snippet_contains.trim()));
        }
        if self.has_attachments == Some(true) {
            parts.push("С вложениями".to_string());
        }
        if !self.exclude_contains.trim().is_empty() {
            parts.push(format!("Кроме: «{}»", self.exclude_contains.trim()));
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
                parts.push("Пометить прочитанным".to_string());
            }
            if self.star {
                parts.push("Звезда".to_string());
            }
        }
        if self.stop_processing {
            parts.push("Стоп".to_string());
        }
        parts.join(" · ")
    }
}

/// Caches folder/label lookups for the duration of a rule run to avoid N+1 `client.labels()` calls.
struct LabelCache {
    loaded: bool,
    by_lower_name: HashMap<String, String>,
    by_id: HashSet<String>,
}

impl LabelCache {
    fn new() -> Self {
        Self {
            loaded: false,
            by_lower_name: HashMap::new(),
            by_id: HashSet::new(),
        }
    }

    fn resolve_or_create(&mut self, client: &mail::Client, target: &str) -> Result<String> {
        let target = target.trim();
        if !self.loaded {
            for label in client.labels()? {
                self.by_lower_name
                    .insert(label.name.to_lowercase(), label.id.clone());
                self.by_id.insert(label.id);
            }
            self.loaded = true;
        }
        if self.by_id.contains(target) {
            return Ok(target.to_string());
        }
        if let Some(id) = self.by_lower_name.get(&target.to_lowercase()) {
            return Ok(id.clone());
        }
        let created = client.create_label(target)?;
        self.by_lower_name
            .insert(created.name.to_lowercase(), created.id.clone());
        self.by_id.insert(created.id.clone());
        Ok(created.id)
    }
}

/// Applies all matching `rules` to a single thread `summary`.
/// Returns `(matched_rule_ids, suppress_notification)`.
fn apply_to_summary_cached(
    client: &mail::Client,
    account_id: &str,
    summary: &Summary,
    rules: &[MailRule],
    label_cache: &mut LabelCache,
) -> (Vec<String>, bool) {
    let mut matched_ids = Vec::new();
    let mut suppress = false;
    let mut trashed = false;
    let mut moved = false;

    for rule in rules {
        if !rule.matches(account_id, summary) {
            continue;
        }
        matched_ids.push(rule.id.clone());
        if rule.suppresses_notification() {
            suppress = true;
        }
        if rule.trash && !trashed {
            if let Err(err) = client.change(&summary.id, Change::Trash) {
                eprintln!("nimbra: rule {:?} trash failed: {err}", rule.name);
            } else {
                trashed = true;
            }
            if rule.stop_processing {
                break;
            }
            continue;
        }
        if trashed {
            if rule.stop_processing {
                break;
            }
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
                match label_cache.resolve_or_create(client, folder) {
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
        if rule.stop_processing {
            break;
        }
    }
    (matched_ids, suppress)
}

/// Applies all matching `rules` to a single thread `summary`.
/// Returns `(matched_any, suppress_notification)`.
#[allow(dead_code)]
pub fn apply_to_summary(
    client: &mail::Client,
    account_id: &str,
    summary: &Summary,
    rules: &[MailRule],
) -> (bool, bool) {
    let mut cache = LabelCache::new();
    let (ids, suppress) = apply_to_summary_cached(client, account_id, summary, rules, &mut cache);
    (!ids.is_empty(), suppress)
}

/// Applies active rules to newly arrived thread IDs before notifications are shown.
/// Returns `(remaining_ids_to_notify, hits_by_rule_id)`.
pub fn apply_to_incoming(
    client: &mail::Client,
    account_id: &str,
    fresh: Vec<String>,
    rules: &[MailRule],
) -> (Vec<String>, HashMap<String, u64>) {
    let active: Vec<MailRule> = rules
        .iter()
        .filter(|r| {
            r.enabled && r.has_condition() && r.has_action() && r.applies_to_account(account_id)
        })
        .cloned()
        .collect();
    if active.is_empty() || fresh.is_empty() {
        return (fresh, HashMap::new());
    }
    let mut cache = LabelCache::new();
    let mut kept = Vec::with_capacity(fresh.len());
    let mut hits: HashMap<String, u64> = HashMap::new();
    for id in fresh {
        match client.summary(&id, false) {
            Ok(summary) => {
                let (matched, suppress) =
                    apply_to_summary_cached(client, account_id, &summary, &active, &mut cache);
                for rid in matched {
                    *hits.entry(rid).or_insert(0) += 1;
                }
                if !suppress {
                    kept.push(id);
                }
            }
            Err(_) => kept.push(id),
        }
    }
    (kept, hits)
}

/// Applies active rules across Inbox and Archive (Done) threads with pagination
/// (for the manual "Apply to all mail" action). Returns `(matched_threads, hits_by_rule_id)`.
pub fn apply_to_all_mail(
    client: &mail::Client,
    account_id: &str,
    rules: &[MailRule],
    max_pages: usize,
) -> Result<(usize, HashMap<String, u64>)> {
    let active: Vec<MailRule> = rules
        .iter()
        .filter(|r| {
            r.enabled && r.has_condition() && r.has_action() && r.applies_to_account(account_id)
        })
        .cloned()
        .collect();
    if active.is_empty() {
        return Ok((0, HashMap::new()));
    }
    let mut cache = LabelCache::new();
    let mut seen = HashSet::new();
    let mut matched = 0usize;
    let mut hits: HashMap<String, u64> = HashMap::new();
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
                let (matched_ids, _) =
                    apply_to_summary_cached(client, account_id, summary, &active, &mut cache);
                if !matched_ids.is_empty() {
                    matched += 1;
                    for rid in matched_ids {
                        *hits.entry(rid).or_insert(0) += 1;
                    }
                }
            }
            if next.is_none() {
                break;
            }
            page = next;
        }
    }
    Ok((matched, hits))
}

/// Dry-run preview: returns `(total_matches, sample_subjects)` without modifying any mail.
pub fn preview_rule(
    client: &mail::Client,
    account_id: &str,
    rule: &MailRule,
    max_pages: usize,
) -> Result<(usize, Vec<String>)> {
    if !rule.has_condition() || !rule.has_action() || !rule.applies_to_account(account_id) {
        return Ok((0, Vec::new()));
    }
    let mut seen = HashSet::new();
    let mut count = 0usize;
    let mut samples = Vec::new();
    let pages = max_pages.clamp(1, 3);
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
                let mut probe = rule.clone();
                probe.enabled = true;
                if probe.matches(account_id, summary) {
                    count += 1;
                    if samples.len() < 5 {
                        let subj = if summary.subject.trim().is_empty() {
                            "(без темы)".to_string()
                        } else {
                            summary.subject.clone()
                        };
                        samples.push(subj);
                    }
                }
            }
            if next.is_none() {
                break;
            }
            page = next;
        }
    }
    Ok((count, samples))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(subject: &str, sender: &str, addr: &str, snippet: &str, att: Option<bool>) -> Summary {
        Summary {
            id: "t1".into(),
            sender: sender.into(),
            sender_address: addr.into(),
            brand_domain: None,
            authenticity: mail::Authenticity::Unknown,
            subject: subject.into(),
            snippet: snippet.into(),
            timestamp_ms: 0,
            message_count: 1,
            unread: true,
            starred: false,
            labels: vec!["INBOX".into()],
            message_labels: vec![vec!["INBOX".into()]],
            senders: vec![addr.to_lowercase()],
            has_attachments: att,
            people: Vec::new(),
        }
    }

    #[test]
    fn matches_case_insensitive_or_terms_and_exclusions() {
        let rule = MailRule {
            id: "r1".into(),
            name: "Отчёты".into(),
            enabled: true,
            account_id: None,
            subject_contains: "отчёт, сводка".into(),
            from_contains: "@jira, @confluence".into(),
            exclude_contains: "срочно".into(),
            has_attachments: Some(true),
            archive: true,
            ..Default::default()
        };
        let hit = sample(
            "Ежедневная сводка по задачам",
            "Jira Bot",
            "bot@jira.local",
            "",
            Some(true),
        );
        let excluded = sample(
            "СРОЧНО: сводка по задачам",
            "Jira Bot",
            "bot@jira.local",
            "",
            Some(true),
        );
        let no_att = sample(
            "Ежедневная сводка",
            "Jira Bot",
            "bot@jira.local",
            "",
            Some(false),
        );
        assert!(rule.matches("acc1", &hit));
        assert!(!rule.matches("acc1", &excluded));
        assert!(!rule.matches("acc1", &no_att));
    }
}
