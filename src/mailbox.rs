//! The open mailbox: listing it from Gmail and from the local store, checking for changes,
//! loading more, opening a thread and fetching its content, and watching for new mail.

use super::*;
use futures::StreamExt as _;
use nimbra_core::listing;

/// A thread to open as soon as the list has it (`Nimbra::open_when_listed`): one a
/// notification or a search result asked for.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Wanted {
    pub(super) account: String,
    pub(super) id: String,
    /// How many more listings may still bring it, the server's listing lagging behind
    /// what was just woken or arrived.
    pub(super) listings: u8,
}

impl Wanted {
    /// A notification's thread is looked for in this many listings.
    pub(super) const LISTINGS: u8 = 3;

    /// One listing came without it: whether to keep looking in the next ones.
    pub(super) fn missed(&mut self) -> bool {
        self.listings = self.listings.saturating_sub(1);
        self.listings > 0
    }
}

/// Gmail's inbox tabs (Split Inbox), each of which takes a thread by its labels.
const SPLIT_TABS: [View; 4] = [View::Primary, View::Updates, View::Promotions, View::Social];

/// Where a notification's thread (of `account`, with these labels) opens from `current`,
/// with `shown` the account on screen: `None` to stay, when `current` is an inbox that
/// lists it (All inboxes, a split tab that takes it, its account's Inbox); else its
/// account's Inbox, or All inboxes for another account's.
pub(super) fn notification_view(
    current: View,
    shown: &str,
    account: &str,
    labels: &[String],
) -> Option<View> {
    let lists = inbox_like(current)
        && (current.is_every() || account == shown)
        && current.base().holds(labels, None) == Some(true);
    if lists {
        None
    } else if account == shown {
        Some(View::Inbox)
    } else {
        Some(View::ALL_INBOXES)
    }
}

/// A mailbox clicked whose stored list is being read off the main thread. Kept by mailbox,
/// account and click, and checked when the list arrives.
pub(super) struct Opening {
    view: View,
    /// The mailbox on screen when it was clicked.
    from: View,
    account_gen: u64,
    serial: u64,
    /// It went on screen, loading, as the read took longer than a frame or two.
    shown: bool,
}

/// A stored list to read: the account to mark its rows with (every account's mailboxes),
/// its account's store and its record there, and its account's kept mail with the mailbox
/// and label it is kept under, when that keeps it (read first).
type StoredSource = (
    Option<String>,
    Arc<crate::store::Store>,
    String,
    Option<KeptSource>,
);

/// A mailbox in an account's kept mail: the database, the mailbox and its label.
type KeptSource = (Arc<nimbra_core::mailstore::MailStore>, View, Option<String>);

/// What was read of a mailbox on disk: its rows, and where each account's next page starts
/// (`None`: the account shown's).
type StoredRead = (Vec<Mail>, Vec<(Option<String>, String)>);

/// What to do with what was read for an `Opening`.
#[derive(Debug, PartialEq)]
enum Landing {
    /// Go to the mailbox and show it.
    Enter,
    /// It is on screen, loading: show it there.
    Fill,
    /// Not wanted any more.
    Stale,
}

impl Opening {
    /// Two frames at 60 Hz: a read that takes less shows no loading screen.
    const SKELETON_AFTER: Duration = Duration::from_millis(34);

    /// `waiting`: the screen is still empty and loading (nothing newer arrived).
    fn landing(&self, account_gen: u64, mailbox: View, waiting: bool) -> Landing {
        if account_gen != self.account_gen {
            Landing::Stale
        } else if !self.shown && mailbox == self.from {
            Landing::Enter
        } else if self.shown && mailbox == self.view && waiting {
            Landing::Fill
        } else {
            Landing::Stale
        }
    }
}

impl Nimbra {
    /// Saves the Inbox as soon as it empties or stops being empty. Waiting for the next
    /// check for mail would lose that when Nimbra quits first.
    pub(super) fn save_if_zero_changed(&mut self, cx: &mut Context<Self>) {
        self.save_inboxes_from_all();
        if self.mailbox == View::Inbox
            && self.status == Status::Ready
            // Not `visible`: with Unread on, read mail is still in the Inbox.
            && self.done.iter().all(|done| *done) != self.inbox_saved_empty
        {
            self.persist(cx);
        }
    }

    /// The same from All inboxes, for each account's Inbox. Only when it lists all of them
    /// whole: else what is not listed would be saved as gone.
    fn save_inboxes_from_all(&mut self) {
        if self.mailbox != View::ALL_INBOXES
            || self.status != Status::Ready
            || !self.all_inboxes_whole
        {
            return;
        }
        let accounts: Vec<String> = self
            .settings
            .accounts
            .iter()
            .map(|a| a.id.clone())
            .collect();
        for account in accounts {
            let left = |(mail, done): &(&Mail, &bool)| !**done && self.account_of(mail) == account;
            let empty = !self.mails.iter().zip(&self.done).any(|row| left(&row));
            // Not known yet: taken as changed, and saved, rather than asking the disk here.
            let saved = self
                .inboxes_saved_empty
                .get(&account)
                .copied()
                .or_else(|| (account == self.account_id).then_some(self.inbox_saved_empty))
                .unwrap_or(!empty);
            let Some(store) = self.store_of(&account).filter(|_| saved != empty) else {
                self.inboxes_saved_empty.insert(account, saved);
                continue;
            };
            let rows: Vec<Mail> = self
                .mails
                .iter()
                .zip(&self.done)
                .filter(left)
                .map(|(mail, _)| {
                    let mut mail = mail.clone();
                    mail.account = None; // as a store keeps its own account's
                    mail
                })
                .collect();
            if account == self.account_id {
                self.inbox_saved_empty = empty;
                self.cache.insert(View::Inbox, rows.clone());
                // It was listed whole: a page kept from before is none any more.
                self.next_pages.remove(&View::Inbox);
            }
            self.inboxes_saved_empty.insert(account, empty);
            store.save_soon(&record(View::Inbox), stored(&rows));
        }
    }

    /// The list as it is kept for the mailbox: without the threads cleared from it.
    pub(super) fn listed(&self) -> Vec<Mail> {
        self.mails
            .iter()
            .zip(&self.done)
            .filter(|(_, done)| !**done)
            .map(|(mail, _)| mail.clone())
            .collect()
    }

    /// `listed` as the cache keeps it: without the messages' text and HTML of threads the
    /// store on this Mac has (`in_store`), which can be large (an email's HTML), so opening
    /// one reads it from there (`load_body`). But for the open thread and those `prefetch`
    /// would otherwise download again on the way back.
    pub(super) fn listed_light(&self) -> Vec<Mail> {
        let keep: HashSet<usize> = self
            .visible()
            .into_iter()
            .take(PREFETCH_AHEAD)
            .chain([self.selected])
            .collect();
        // Only a mailbox the store lists has its threads there: not Snoozed, every
        // account's, a label not known yet.
        let listed_there = self.lists_kept(self.mailbox);
        let cutoff = kept::window_of(&self.settings, &self.account_id)
            .cutoff_ms(chrono::Utc::now().timestamp_millis());
        light(&self.mails, &self.done, &keep, |mail| {
            listed_there && in_store(mail, cutoff)
        })
    }

    /// Saves the current listing (minus threads cleared from it) for a later return.
    pub(super) fn remember_mailbox(&mut self) {
        if self.is_demo() || self.status != Status::Ready {
            return;
        }
        let kept = self.listed_light();
        if self.mailbox.base() != View::Search {
            self.cache.insert(self.mailbox, kept);
        }
    }

    /// Switches the list to another mailbox.
    pub(super) fn select_mailbox(&mut self, view: View, cx: &mut Context<Self>) {
        self.switch_mailbox(view, false, cx);
    }

    /// The same, on screen before this returns (loading while its stored list is read), for
    /// what goes on to act in it.
    fn select_mailbox_now(&mut self, view: View, cx: &mut Context<Self>) {
        self.switch_mailbox(view, true, cx);
    }

    fn switch_mailbox(&mut self, view: View, now: bool, cx: &mut Context<Self>) {
        self.leave_sidebar(cx);
        self.show_list(true, cx);
        if self.mailbox != view {
            self.attachments_only = false;
        }
        // Chosen now: where the window was last time no longer matters, nor a thread asked
        // for before (a notification's sets it again after switching).
        self.restore_place = None;
        self.open_when_listed = None;
        self.list_cursor = false;
        // A mailbox clicked before, whose list is still being read, is not wanted now.
        self.opening = None;
        if self.mailbox == view || matches!(self.status, Status::SignedOut | Status::SigningIn) {
            return;
        }
        if self.is_demo() {
            self.enter_mailbox(view);
            // The sample data only has an inbox; Done shows what was cleared from it.
            self.selected = self.visible().first().copied().unwrap_or(0);
            cx.notify();
            return;
        }
        // Listed from what is waiting here, at once.
        if view.base() == View::Scheduled {
            self.enter_mailbox(view);
            self.show_listed(view, Some(self.scheduled_rows()), cx);
            return;
        }
        // Show what we already have for this mailbox, then refresh it quietly.
        // A mailbox seen before (this session or on disk) shows at once, even when it
        // was empty: "Nothing in …" is known, so there is no loading screen for it.
        // An empty All inboxes is out of date once mail has been seen in an Inbox.
        if view.is_every() {
            self.refresh_every_labels();
        }
        if view == View::ALL_INBOXES
            && self.cache.get(&view).is_some_and(Vec::is_empty)
            && self.inbox_has_mail()
        {
            self.cache.remove(&view);
        }
        let sources = self.stored_sources(view);
        match self.cache.get(&view).cloned() {
            Some(mails) => {
                self.enter_mailbox(view);
                self.show_listed(view, Some(mails), cx);
            }
            // Not visited this session: start from what is stored on disk.
            None if !sources.is_empty() => {
                let serial = self.open_stored(view, sources, cx);
                if now {
                    self.stored_slow(serial, cx);
                }
            }
            None => {
                self.enter_mailbox(view);
                self.show_listed(view, None, cx);
            }
        }
    }

    /// Goes to a mailbox, leaving the list of the one before for a later return.
    fn enter_mailbox(&mut self, view: View) {
        self.remember_mailbox();
        self.page_failures = 0;
        self.picked.clear();
        self.mailbox = view;
        self.back.clear();
        self.forward.clear();
        self.palette = false;
    }

    /// Puts what is known of the mailbox entered on screen (`None`: nothing, it is loaded)
    /// and brings it up to date.
    fn show_listed(&mut self, view: View, known: Option<Vec<Mail>>, cx: &mut Context<Self>) {
        let mut known = known;
        // With what was changed here since it was kept (`pending`).
        if let Some(mails) = known.as_mut() {
            let shown = self.account_id.clone();
            self.pending.apply(
                view,
                &shown,
                mails,
                false,
                |_| false,
                |m| m.account.clone().unwrap_or_else(|| shown.clone()),
            );
            // Discarded drafts, until a listing no longer has them.
            if !self.hidden_drafts.is_empty() {
                mails.retain(|m| {
                    let account = m.account.clone().unwrap_or_else(|| shown.clone());
                    m.id.clone()
                        .is_none_or(|id| !self.hidden_drafts.contains_key(&(id, account)))
                });
            }
        }
        if let Some(mails) = &known {
            self.cache.insert(view, mails.clone());
        }
        let found = known.is_some();
        self.mails = known.unwrap_or_default();
        self.done = vec![false; self.mails.len()];
        self.history.clear();
        self.history_groups.clear();
        self.undo_in_place = None;
        self.selected = 0;
        if found {
            self.loaded();
            // A thread asked for (from a notification) that this list already has.
            if let Some(wanted) = self.open_when_listed.clone()
                && self.open_listed(&wanted.account, &wanted.id, cx)
            {
                self.open_when_listed = None;
            }
            self.load_selected(cx);
            self.look_again(cx);
        } else {
            self.refresh(cx);
        }
        cx.notify();
    }

    /// Where a mailbox's list is stored: the account shown's store, or for every account's
    /// mailbox (All inboxes, every account's Sent…), each account's own list of it, whose
    /// rows are then marked with their account. Empty when none is open.
    fn stored_sources(&self, view: View) -> Vec<StoredSource> {
        if !view.is_every() {
            let kept = self
                .kept_label(view)
                .zip(self.db_of(&self.account_id))
                .map(|(label, db)| (db, view, label));
            return self
                .store
                .clone()
                .map(|store| (None, store, self.record_for(view), kept))
                .into_iter()
                .collect();
        }
        self.settings
            .accounts
            .iter()
            .filter(|account| listing::takes_part(view, account.kind() != AccountKind::Gmail))
            .filter_map(|account| {
                let store = if account.id == self.account_id {
                    self.store.clone()
                } else {
                    self.other_stores.get(&account.id).cloned()
                }?;
                let (record, label) = match view.base() {
                    View::Label(index) => {
                        let label = self
                            .every_labels
                            .get(index)?
                            .ids
                            .iter()
                            .find(|(id, _)| *id == account.id)?
                            .1
                            .clone();
                        (listing::record(View::Label(0), Some(&label)), Some(label))
                    }
                    base => (listing::record(base, None), None),
                };
                let base = match view.base() {
                    View::Label(_) => View::Label(0),
                    base => base,
                };
                let kept = self
                    .db_of(&account.id)
                    .filter(|_| {
                        nimbra_core::mailstore::stored_name(base, label.as_deref()).is_some()
                    })
                    .map(|db| (db, base, label));
                Some((Some(account.id.clone()), store, record, kept))
            })
            .collect()
    }

    /// Reads a mailbox's stored list off the main thread (from each account's store, for
    /// every account's mailbox, put together newest first). The list on screen stays until
    /// it is read, so a quick read shows no loading screen; a slow one shows it after a
    /// frame or two.
    fn open_stored(
        &mut self,
        view: View,
        sources: Vec<StoredSource>,
        cx: &mut Context<Self>,
    ) -> u64 {
        static SERIAL: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let serial = SERIAL.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
        self.opening = Some(Opening {
            view,
            from: self.mailbox,
            account_gen: self.account_gen,
            serial,
            shown: false,
        });
        cx.spawn(async move |this, cx| {
            let mails = cx
                .background_executor()
                .spawn(async move {
                    let mut found = false;
                    let mut mails: Vec<Mail> = Vec::new();
                    let mut pages = Vec::new();
                    for (account, store, record, kept) in sources {
                        // The kept mail first; a mailbox it has nothing of yet, its record.
                        let page = kept
                            .and_then(|(db, view, label)| {
                                db.page(view, label.as_deref(), None, listing::PAGE).ok()
                            })
                            .filter(|page| !page.rows.is_empty() || page.end);
                        if let Some(mut page) = page {
                            found = true;
                            if let Some(next) = kept::next_token(!page.end, page.cursor) {
                                pages.push((account.clone(), next));
                            }
                            screened(Some(&store), view, &mut page.rows);
                            mails.extend(
                                page.rows
                                    .into_iter()
                                    .map(|row| kept::kept_mail(row, account.as_deref())),
                            );
                            continue;
                        }
                        let Some(rows) = store.load(&record) else {
                            continue;
                        };
                        found = true;
                        let mut rows = loaded(rows);
                        screened(Some(&store), view, &mut rows);
                        for mut mail in rows {
                            mail.refresh_time();
                            if account.is_some() {
                                mail.account = account.clone();
                            }
                            mails.push(mail);
                        }
                    }
                    listing::sort_newest_first(&mut mails);
                    found.then_some((mails, pages))
                })
                .await;
            this.update(cx, |this, cx| this.stored_read(serial, mails, cx))
                .ok();
        })
        .detach();
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Opening::SKELETON_AFTER)
                .await;
            this.update(cx, |this, cx| this.stored_slow(serial, cx))
                .ok();
        })
        .detach();
        serial
    }

    fn opening_now(&self, serial: u64) -> Option<Landing> {
        let opening = self.opening.as_ref().filter(|o| o.serial == serial)?;
        Some(opening.landing(
            self.account_gen,
            self.mailbox,
            self.status == Status::Loading && self.mails.is_empty(),
        ))
    }

    /// The stored list is not read yet: the mailbox goes on screen, loading.
    fn stored_slow(&mut self, serial: u64, cx: &mut Context<Self>) {
        let Some(Landing::Enter) = self.opening_now(serial) else {
            return;
        };
        let Some(opening) = &mut self.opening else {
            return;
        };
        opening.shown = true;
        let view = opening.view;
        self.enter_mailbox(view);
        self.mails.clear();
        self.done.clear();
        self.history.clear();
        self.history_groups.clear();
        self.selected = 0;
        self.status = Status::Loading;
        cx.notify();
    }

    /// The stored list is read: shown, if that mailbox and account are still the ones asked
    /// for and nothing newer has arrived for it meanwhile.
    fn stored_read(&mut self, serial: u64, read: Option<StoredRead>, cx: &mut Context<Self>) {
        let Some(landing) = self.opening_now(serial) else {
            return;
        };
        let Some(view) = self.opening.take().map(|o| o.view) else {
            return;
        };
        let mails = read.map(|(mails, pages)| {
            if landing != Landing::Stale {
                self.kept_pages(view, pages);
            }
            mails
        });
        match landing {
            Landing::Enter => {
                self.enter_mailbox(view);
                self.show_listed(view, mails, cx);
            }
            Landing::Fill => self.show_listed(view, mails, cx),
            Landing::Stale => {}
        }
    }

    /// Where a mailbox read from the kept mail goes on, so "load more" works before it is
    /// checked: the account shown's cursor, or each account's in every account's mailbox.
    fn kept_pages(&mut self, view: View, pages: Vec<(Option<String>, String)>) {
        if view.is_every() {
            let pages: HashMap<String, String> = pages
                .into_iter()
                .filter_map(|(account, next)| Some((account?, next)))
                .collect();
            if !pages.is_empty() {
                self.set_all_pages(view, pages);
            }
        } else if let Some((_, next)) = pages.into_iter().find(|(account, _)| account.is_none()) {
            self.next_pages.insert(view, next);
        }
    }

    /// The mailbox on screen is being checked for mail.
    pub(super) fn fetching(&self) -> bool {
        self.checks.running_for(self.mailbox, &self.query)
    }

    /// A check has its answer, or ran out of time. False when that is no longer wanted.
    pub(super) fn finish_check(&mut self, check: u64, cx: &mut Context<Self>) -> bool {
        if !self.checks.finish(check, self.mailbox, &self.query) {
            return false;
        }
        // Whatever the answer, rows that are already here are not hidden behind the skeleton.
        if self.status == Status::Loading && !self.mails.is_empty() {
            self.loaded();
        }
        cx.notify();
        true
    }

    /// Where the open mailbox's next page starts, if it is to be loaded.
    pub(super) fn more(&self) -> Option<&String> {
        self.next_pages
            .get(&self.mailbox)
            .filter(|_| !self.more_failed.contains(&self.mailbox))
    }

    /// How much has been seen to change. It only grows while an account is shown.
    pub(super) fn changes_seen(&self) -> u64 {
        let connected = self.connection.iter().chain(self.others.values());
        self.feed_changes + connected.map(|client| client.writes()).sum::<u64>()
    }

    /// A mailbox that is already on screen from what is kept. Gmail is asked only if
    /// something changed since it was last checked, or that was a while ago, and the screen
    /// does not say so.
    fn look_again(&mut self, cx: &mut Context<Self>) {
        let changes = self.changes_seen();
        let checked = self.checked.get(&self.record_for(self.mailbox));
        if self.fetching() || checked.is_some_and(|asked| asked.stands(changes)) {
            return;
        }
        self.refresh(cx);
        if self.fetching() {
            self.checks.quiet();
        }
    }

    /// Forgets what was checked and when: the lists it was true of are gone.
    pub(super) fn forget_checked(&mut self) {
        self.checked.clear();
        self.counted = None;
        self.paged.clear();
        self.all_inboxes_whole = false;
        self.all_inboxes_reached = false;
        self.all_next.clear();
        self.every_reached.clear();
        self.shifted.clear();
    }

    /// The open mailbox is being checked, and says so.
    pub(super) fn shows_checking(&self) -> bool {
        self.checks.shows_for(self.mailbox, &self.query)
    }

    /// Brings the open mailbox up to date: only what changed since it was last synced when
    /// that is known, otherwise a full fetch of its newest threads.
    pub(super) fn refresh(&mut self, cx: &mut Context<Self>) {
        self.more_failed.remove(&self.mailbox);
        if self.in_scheduled() {
            self.reread_scheduled(cx);
            self.show_scheduled(cx);
            return;
        }
        if !self.sync_view(cx) {
            self.fetch_inbox(cx);
        }
    }

    /// Applies Gmail's change feed to the open mailbox. Returns false when it cannot (no
    /// starting point, nothing on screen, or a search-based mailbox) so the caller fetches.
    fn sync_view(&mut self, cx: &mut Context<Self>) -> bool {
        // A mailbox the kept mail has follows the account's whole feed there instead.
        if self.refresh_stored(cx) {
            return true;
        }
        let Some(client) = self.connection.clone() else {
            return false;
        };
        let view = self.mailbox;
        let label_id = match view {
            View::Label(index) => self.labels.get(index).map(|label| label.id.clone()),
            _ => None,
        };
        if !view.syncs(label_id.as_deref()) || self.mails.is_empty() {
            return false;
        }
        let Some(start) = self.synced_to.get(&self.record_for(view)).cloned() else {
            return false;
        };
        if self.fetching() {
            return true;
        }
        let check = self.checks.start(view, &self.query);
        let asked = Asked::now(self.changes_seen());
        let count_ids = listing::count_ids(self.labels.iter().map(|l| l.id.as_str()));
        // Recounted when the feed brings changes. Labels this connection has not counted
        // yet (or not for a while) are counted once the changes are in the list
        // (`count_shown`), not before: on IMAP that can take a while. JMAP's counts are one
        // request, and come with the feed.
        let jmap = self.kind_of(&self.account_id) == Some(AccountKind::Jmap);
        let due = !jmap && listing::counts_due(&*client, &count_ids);
        let count = !due;
        let count_after = due.then(|| count_ids.clone());
        // From this Mac, a list has no token for its next page.
        let (find_page, listed) = (!self.paged.contains(&view), self.mails.len());
        cx.notify();
        let generation = self.account_gen;
        let stamp = self.tally.stamp();
        let store = self.store.clone();
        cx.spawn(async move |this, cx| {
            let result = within(cx.background_executor(), async move {
                // Read before the feed: what it brings into an inbox is screened with it.
                let screen = inbox_like(view)
                    .then(|| store.as_deref().map(crate::blocking::Screen::load))
                    .flatten();
                let synced = listing::sync(
                    &*client,
                    &start,
                    view,
                    label_id.as_deref(),
                    find_page,
                    listed,
                    count,
                    &count_ids,
                )?;
                let listing::Synced {
                    latest,
                    updates,
                    counts,
                    page,
                } = synced;
                anyhow::Ok(((latest, updates, counts, page), label_id, screen))
            })
            .await;
            this.update(cx, |this, cx| {
                // A different account was opened meanwhile: this answer is not for it.
                if this.account_gen != generation {
                    return;
                }
                let shown = this.shows_checking();
                if !this.finish_check(check, cx) {
                    return;
                }
                match result {
                    Ok(((latest, updates, counts, page), label_id, screen)) => {
                        this.check_failures = 0;
                        this.synced_to.insert(this.record_for(view), latest);
                        this.checked.insert(this.record_for(view), asked);
                        if let Some(next) = page {
                            this.paged.insert(view);
                            if let Some(next) = next {
                                this.next_pages.insert(view, next);
                            }
                        }
                        if let Some(counts) = counts {
                            this.take_counts(counts, stamp, asked);
                        }
                        if let Some(ids) = count_after {
                            this.count_shown(ids, cx);
                        }
                        // Count only; never log subjects or addresses.
                        eprintln!(
                            "nimbra: {view:?} synced ({} changed threads)",
                            updates.len()
                        );
                        if updates.is_empty() {
                            this.persist(cx);
                            this.prefetch(cx);
                            cx.notify();
                            return;
                        }
                        let mut list: Vec<Mail> = this.mails.clone();
                        listing::apply_updates(&mut list, updates, view, label_id.as_deref());
                        // New mail from a blocked sender is screened (and moved away) by
                        // the notification check, which may run after this: never listed.
                        if let Some(screen) = &screen {
                            screen.drop_rows(view, &mut list);
                        }
                        this.install(list, cx);
                    }
                    Err(error) if error.is::<mail::HistoryExpired>() => this.fetch_inbox(cx),
                    Err(error) => this.check_failed(shown, error, cx),
                }
            })
            .ok();
        })
        .detach();
        true
    }

    /// Brings the open mailbox up to date from the shown account's change feed, if that is
    /// owed and can be done now. Not while a list is loading (its answer may be from before
    /// the change) or a message is being written; then it stays owed, and the next look
    /// does it.
    pub(super) fn keep_up(&mut self, cx: &mut Context<Self>) {
        if !self.sync_owed || self.compose.is_some() || self.fetching() {
            return;
        }
        self.sync_owed = false;
        // A search is not run again by itself, of one account or of every one.
        if self.mailbox.base() == View::Search {
            return;
        }
        // All inboxes cannot be patched from one feed: list it again.
        if self.mailbox.is_every() {
            self.fetch_every(cx);
            self.checks.quiet();
            return;
        }
        if self.sync_view(cx) {
            self.checks.quiet();
            return;
        }
        // An empty list (Inbox Zero) or one with no starting point is listed again, as long
        // as the feed can tell what is in it: a search is not run again by itself.
        let label_id = match self.mailbox {
            View::Label(index) => self.labels.get(index).map(|label| label.id.clone()),
            _ => None,
        };
        if self.connection.is_some() && self.mailbox.syncs(label_id.as_deref()) {
            self.fetch_inbox(cx);
            self.checks.quiet();
        }
    }

    /// Fetches, in the background, the content of the newest threads on screen that have not
    /// been downloaded yet, and saves it, so opening them is instant now and after a restart.
    pub(super) fn prefetch(&mut self, cx: &mut Context<Self>) {
        const WORKERS: usize = 4;
        if self.connection.is_none() {
            return;
        }
        if self.prefetching || self.status != Status::Ready {
            return;
        }
        // Each thread with its own account's connection (All inboxes mixes accounts).
        let mut ids = Vec::new();
        let mut accounts = Vec::new();
        let mut clients = Vec::new();
        // The top few only, not the next few that are missing: each check would fetch more.
        for i in self.visible().into_iter().take(PREFETCH_AHEAD) {
            if i == self.selected {
                continue; // the one on show is loaded by itself
            }
            if let Some(mail) = self.mails.get(i).filter(|mail| !mail.loaded)
                && let (Some(id), Some(client)) = (mail.id.clone(), self.client_at(i))
            {
                ids.push(id);
                accounts.push(self.account_of(mail).to_string());
                clients.push(client);
            }
        }
        if ids.is_empty() {
            return;
        }
        self.prefetching = true;
        let view = self.mailbox;
        let generation = self.account_gen;
        cx.spawn(async move |this, cx| {
            let fetched = within(cx.background_executor(), async move {
                let mut results: Vec<Option<anyhow::Result<Vec<mail::Message>>>> =
                    (0..ids.len()).map(|_| None).collect();
                let chunk = ids.len().div_ceil(WORKERS).max(1);
                std::thread::scope(|scope| {
                    for ((ids, clients), out) in ids
                        .chunks(chunk)
                        .zip(clients.chunks(chunk))
                        .zip(results.chunks_mut(chunk))
                    {
                        scope.spawn(move || {
                            for ((id, client), slot) in ids.iter().zip(clients).zip(out) {
                                // Ahead of being asked for: it gives way to the list.
                                *slot = Some(nimbra_core::quota::background(|| client.thread(id)));
                            }
                        });
                    }
                });
                Ok(ids
                    .into_iter()
                    .zip(accounts)
                    .zip(results.into_iter().flatten())
                    .collect::<Vec<_>>())
            })
            .await
            .unwrap_or_default();
            this.update(cx, |this, cx| {
                // A different account was opened meanwhile: this answer is not for it.
                if this.account_gen != generation {
                    return;
                }
                this.prefetching = false;
                let mut filled = 0;
                for ((id, account), result) in fetched {
                    match result {
                        Ok(messages) => {
                            if let Some(row) = this.row_of(&id, &account)
                                && !this.mails[row].loaded
                            {
                                this.mails[row].fill(messages);
                                this.keep_loaded(&account, this.mails[row].row.clone());
                                filled += 1;
                            }
                        }
                        Err(error) if error.is::<mail::SignedOut>() => {
                            this.fail(error, cx);
                            return;
                        }
                        // One thread failing (offline, deleted) does not stop the rest.
                        Err(_) => {}
                    }
                }
                if filled > 0 && this.mailbox == view {
                    // Count only; never log subjects or addresses.
                    eprintln!("nimbra: prefetched {filled} threads");
                    this.cache.insert(view, this.listed_light());
                    this.persist(cx);
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// Opens the encrypted mail store in the background and, if nothing has arrived from
    /// Gmail yet, shows what was saved last time straight away.
    pub(super) fn open_store(&mut self, cx: &mut Context<Self>) {
        // Ask once for permission to notify about new mail (macOS remembers the answer).
        static ASKED: std::sync::Once = std::sync::Once::new();
        ASKED.call_once(|| {
            crate::notify::show_while_active();
            let test = std::env::var_os("NIMBRA_NOTIFY_TEST").is_some();
            cx.spawn(async move |_, _| crate::notify::start_notifications(test).await)
                .detach();
        });
        self.connect_others(cx);
        if self.store.is_some() {
            self.refresh(cx);
            return;
        }
        // Where the window was left, when it is a mailbox of this account's own: opened
        // straight into, not by way of the Inbox.
        if self.mails.is_empty()
            && self.open_when_listed.is_none()
            && let Some(view) = self
                .restore_place
                .as_ref()
                .and_then(|place| first_view(place, &self.account_id))
        {
            self.restore_place = None;
            if view != self.mailbox {
                self.mailbox = view;
                self.arrival = None;
            }
        }
        let view = self.mailbox;
        let generation = self.account_gen;
        // Read at launch (`prefetch`), for this account, mailbox and connection: shown at
        // once, in the window's first frame.
        if let Some(opened) =
            prefetch::store(&self.account_id, view, self.connection.as_ref(), false)
        {
            self.store_opened(generation, opened, cx);
            return;
        }
        let prefetched = prefetch::running();
        let (account, client) = (self.account_id.clone(), self.connection.clone());
        let read = StoreRead {
            account: self.account_id.clone(),
            view,
            view_record: self.record_for(view),
            kept_label: self.kept_label(view),
            window: kept::window_of(&self.settings, &self.account_id),
            client: self.connection.clone(),
        };
        let reading = self.read_keychain(cx);
        // Started now, not when the main thread is next free (a launch keeps it busy).
        let opened = cx.background_executor().spawn(async move {
            // Still being read from launch: that, not the store a second time.
            match prefetched
                .then(|| prefetch::store(&account, view, client.as_ref(), true))
                .flatten()
            {
                Some(opened) => opened,
                None => read.run(Some(reading)),
            }
        });
        cx.spawn(async move |this, cx| {
            let opened = opened.await;
            this.update(cx, |this, cx| this.store_opened(generation, opened, cx))
                .ok();
        })
        .detach();
    }

    /// Keeps a picture of the open email in the account's store, for the next launch to
    /// open with (`mail_views::FirstLook`).
    pub(super) fn keep_first_look(&mut self) {
        let Some(store) = self.store.clone() else {
            return;
        };
        self.mail_views.keep_first_look(move |kept| {
            if store.save(crate::mail_views::KEPT_LOOK, &kept).is_err() {
                eprintln!("nimbra: could not keep the open email's look");
            }
        });
    }

    /// The store opened (`open_store`): what it kept is shown, and brought up to date.
    fn store_opened(
        &mut self,
        generation: u64,
        opened: anyhow::Result<StoreOpened>,
        cx: &mut Context<Self>,
    ) {
        if self.account_gen != generation {
            return;
        }
        let Ok(StoreOpened {
            view,
            store,
            saved,
            mails,
            next,
            db,
            unsent,
            later,
            snoozed,
            first_look,
            tally,
        }) = opened
        else {
            eprintln!("nimbra: mail store unavailable; continuing without it");
            self.inbox_saved_empty = false;
            self.tell(store_unavailable());
            if !self.outbox.changes.is_empty() {
                self.went_offline(cx);
            }
            self.fetch_inbox(cx);
            return;
        };
        // Read after what was handed to the writer until now, not above: a
        // catch-up from before a switch may just have taken what it sent out of it.
        // One that does so from here on is counted (`drop_caught_up`).
        let reading = store.read_soon::<Outbox>("outbox");
        self.outbox_pending = Some(0);
        cx.spawn(async move |this, cx| {
            let read = reading.await.ok().flatten();
            this.update(cx, |this, cx| this.outbox_read(generation, read, cx))
                .ok();
        })
        .detach();
        self.scheduled = later;
        self.snoozed = snoozed;
        if let Some(first) = first_look {
            self.mail_views.set_first_look(first);
        }
        self.store = Some(store);
        // The counts last known, until the first check: the sidebar, the account's row and
        // the badge show them from launch.
        if let Some(kept) = tally {
            self.restore_tally(&self.account_id.clone(), kept);
        }
        // Scheduled follows this account's list, and the others'.
        self.read_scheduled_away(cx);
        // Snoozes kept here for another account, or elsewhere for this one.
        self.refile_snoozes();
        if let Some(db) = db {
            self.db_opened(self.account_id.clone(), db, cx);
        }
        self.scan_contacts(self.account_id.clone(), cx);
        // Not only after a full listing: opening into what is saved often has none.
        self.load_photo(self.account_id.clone(), cx);
        if view == View::Inbox {
            self.inbox_saved_empty = mails.as_ref().is_some_and(Vec::is_empty);
        }
        for job in unsent {
            self.pick_up_send(job, cx);
        }
        if !self.outbox.changes.is_empty() || self.waiting_mail().next().is_some() {
            self.went_offline(cx);
        }
        if !self.scheduled.is_empty() || !self.snoozed.is_empty() {
            self.watch_schedule(cx);
        }
        // Something is already on screen (a sign-in in this session): just refresh.
        if !self.mails.is_empty() || self.mailbox != view {
            self.restore_place = None;
            self.refresh(cx);
            return;
        }
        // Kept in an older rows' format: listed afresh once (`Meta::current`).
        if let Some(saved) = saved.map(Saved::current) {
            if saved.account.contains('@') {
                let generation = self.account_gen;
                self.remember_account(&saved.account, cx);
                if self.account_gen != generation {
                    return;
                }
            }
            self.account = saved.account.into();
            self.me_initials = saved.initials.into();
            // What is saved only fills in: what was counted this session is newer,
            // here or while another account was shown.
            for (label, count) in saved.counts {
                self.counts.entry(label).or_insert(count);
            }
            if let Some(newer) = self.account_counts.get(&self.account_id) {
                self.counts.extend(newer.clone());
            }
            self.labels = saved.labels;
            self.synced_to = saved.synced_to;
        }
        // A fresh JMAP inbox already requests the folders with its sync point.
        if self.kind_of(&self.account_id) == Some(AccountKind::Jmap)
            && view == View::Inbox
            && self.labels.is_empty()
            && mails.as_ref().is_none_or(Vec::is_empty)
        {
            self.refresh_send_as(cx);
        } else {
            self.refresh_labels(true, cx);
        }
        if let Some(mut mails) = mails {
            let shown = self.account_id.clone();
            self.pending.apply(
                view,
                &shown,
                &mut mails,
                false,
                |_| false,
                |m| m.account.clone().unwrap_or_else(|| shown.clone()),
            );
            if mails.is_empty() {
                // Known to be empty, so checking it again needs no loading screen.
                self.cache.insert(view, Vec::new());
            }
            eprintln!("nimbra: opened {} stored threads", mails.len());
            // Where the kept list goes on: "load more" works before any check.
            if let Some(next) = next {
                self.next_pages.insert(view, next);
            }
            self.done = vec![false; mails.len()];
            self.mails = mails;
            self.selected = 0;
            self.loaded();
            self.load_selected(cx);
        }
        // Bring it up to date: only what changed, when the store knows from where.
        self.refresh(cx);
        self.go_back_to_place(false, cx);
        cx.notify();
    }

    /// Once the account's store is open at launch: the mailbox it was left in, if it was
    /// this account and nothing else was asked for meanwhile (a notification's message).
    /// Every account's mailbox waits for every account's store (what each kept, to show at
    /// once), up to `PLACE_WAIT`; `now` is that wait running out.
    pub(super) fn go_back_to_place(&mut self, now: bool, cx: &mut Context<Self>) {
        const PLACE_WAIT: Duration = Duration::from_secs(5);
        let Some(place) = self.restore_place.as_ref() else {
            return;
        };
        if self.store.is_none() {
            return;
        }
        if place.account != self.account_id || self.open_when_listed.is_some() {
            self.restore_place = None;
            return;
        }
        let every = place.every_label.is_some() || place.plain_view().is_some_and(View::is_every);
        let others_open = self
            .settings
            .accounts
            .iter()
            .all(|a| a.id == self.account_id || self.other_stores.contains_key(&a.id));
        if every && !others_open && !now {
            if !std::mem::replace(&mut self.place_waiting, true) {
                cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(PLACE_WAIT).await;
                    this.update(cx, |this, cx| this.go_back_to_place(true, cx))
                        .ok();
                })
                .detach();
            }
            return;
        }
        let Some(place) = self.restore_place.take() else {
            return;
        };
        let view = if let Some(view) = place.plain_view() {
            Some(view)
        } else if let Some(id) = &place.label {
            self.labels
                .iter()
                .position(|l| &l.id == id)
                .map(View::Label)
        } else if let Some(name) = &place.every_label {
            self.refresh_every_labels();
            self.every_labels
                .iter()
                .position(|l| l.name.eq_ignore_ascii_case(name))
                .map(|index| View::every(View::Label(index)))
        } else {
            None
        };
        if let Some(view) = view.filter(|view| *view != self.mailbox) {
            self.select_mailbox(view, cx);
        }
    }

    /// Keeps where the window is (`place.rs`) when it changed, in the background. Not
    /// while last time's place is still to be opened, which it would overwrite. (The first
    /// account's id is empty, so an empty one is an account too.)
    pub(super) fn save_place(&mut self, cx: &mut Context<Self>) {
        if self.restore_place.is_some() || self.status == Status::SignedOut {
            return;
        }
        let label = match self.mailbox {
            View::Label(index) => self.labels.get(index).map(|l| l.id.clone()),
            View::Every(_) => match self.mailbox.base() {
                View::Label(index) => self.every_labels.get(index).map(|l| l.name.clone()),
                _ => None,
            },
            _ => None,
        };
        let Some(place) = crate::place::Place::of(&self.account_id, self.mailbox, label) else {
            return;
        };
        if self.place_saved.as_ref() == Some(&place) {
            return;
        }
        self.place_saved = Some(place.clone());
        cx.background_spawn(async move { crate::place::save(place) })
            .detach();
    }

    /// Saves the open mailbox and the sidebar state, in the background. Search results are
    /// never stored.
    pub(super) fn persist(&mut self, _cx: &mut Context<Self>) {
        let Some(store) = self.store.clone() else {
            return;
        };
        // All inboxes mixes accounts: it is never saved in any one account's store.
        if matches!(self.mailbox, View::Search | View::Every(_)) || self.status != Status::Ready {
            return;
        }
        // Keep the store small: the newest threads of a mailbox, and the full text of the
        // newest of those (`listing::kept`).
        let rows = listing::kept(
            self.mails
                .iter()
                .zip(&self.done)
                .filter(|(_, done)| !**done)
                .filter(|(mail, _)| !mail.id.as_deref().is_some_and(super::composer::made_up))
                .map(|(mail, _)| &mail.row),
        );
        if self.mailbox == View::Inbox {
            self.inbox_saved_empty = rows.is_empty();
            self.inboxes_saved_empty
                .insert(self.account_id.clone(), rows.is_empty());
        }
        let saved = Saved {
            account: self.account.to_string(),
            initials: self.me_initials.to_string(),
            counts: self.counts.clone(),
            labels: self.labels.clone(),
            synced_to: self.synced_to.clone(),
            rows: nimbra_core::listing::ROWS,
        };
        // Written in turn on the store's thread, which also turns them into JSON. The list
        // first: a sync point ahead of its list would miss what changed. A mailbox the kept
        // mail has needs no record of its own (it is read from there), but for the Inbox,
        // whose record says at launch, before any store opens, whether it is empty.
        if !self.lists_kept(self.mailbox) || self.mailbox == View::Inbox {
            store.save_soon(&self.record_for(self.mailbox), rows);
        }
        store.save_soon("meta", saved);
    }

    /// Shows a thread from a notification ("acct:<account>:<thread>", or a bare id for the
    /// account shown): stays in the inbox on screen if that lists it (All inboxes, a split
    /// tab that takes it, its account's Inbox), else goes to its account's Inbox (All
    /// inboxes for another account's), and opens it. If the list does not have it yet, it
    /// is fetched by its id and put in, and it opens as soon as a listing has it.
    pub(super) fn open_thread(&mut self, id: String, cx: &mut Context<Self>) {
        if self.compose.is_some() {
            // Leave a message being written alone; just bring the app forward.
            return;
        }
        let (account, thread) = match id
            .strip_prefix("acct:")
            .and_then(|rest| rest.split_once(':'))
        {
            Some((account, thread)) => (account.to_string(), thread.to_string()),
            None => (self.account_id.clone(), id),
        };
        let shown = account == self.account_id;
        // "more" stands for several new threads: their inbox is the answer.
        let labels = if thread == "more" {
            vec!["INBOX".to_string()]
        } else {
            self.known_labels(&account, &thread)
                .unwrap_or_else(|| vec!["INBOX".to_string()])
        };
        let go = notification_view(self.mailbox, &self.account_id, &account, &labels);
        if let Some(view) = go {
            self.select_mailbox_now(view, cx);
        }
        self.unread_only = false;
        if thread == "more" {
            if go.is_none() {
                self.refresh(cx);
            }
            return;
        }
        if self.open_listed(&account, &thread, cx) {
            return;
        }
        self.open_when_listed = Some(Wanted {
            account,
            id: thread,
            listings: Wanted::LISTINGS,
        });
        self.fetch_wanted(cx);
        // Opened when it is listed, so it has to be listed again.
        if shown || !self.fetching() {
            self.refresh(cx);
        }
    }

    /// The labels of a thread as the app has it (on screen or in a mailbox kept in memory).
    fn known_labels(&self, account: &str, id: &str) -> Option<Vec<String>> {
        let shown = self.account_id.as_str();
        let on_screen = self.mails.iter().map(|m| (m, self.account_of(m)));
        // A row that names no account is the shown account's.
        let kept = self
            .cache
            .values()
            .flatten()
            .map(|m| (m, m.account.as_deref().unwrap_or(shown)));
        on_screen
            .chain(kept)
            .find(|(m, whose)| m.id.as_deref() == Some(id) && *whose == account)
            .map(|(m, _)| m.labels.clone())
    }

    /// The thread a notification asked for (`open_when_listed`), when the list does not
    /// have it yet (the server's listing lags, or the list is a stored copy): fetched by its
    /// id from its own account, put in its inbox as a new arrival is, and opened.
    fn fetch_wanted(&mut self, cx: &mut Context<Self>) {
        let Some(wanted) = self.open_when_listed.clone() else {
            return;
        };
        let Some(client) = self.client_for(Some(&wanted.account)) else {
            return;
        };
        cx.spawn(async move |this, cx| {
            let id = wanted.id.clone();
            let found = cx
                .background_executor()
                .spawn(async move { client.summary(&id, false) })
                .await;
            let Ok(summary) = found else {
                return; // offline, or gone: the listings may still have it
            };
            this.update(cx, |this, cx| {
                let still = this
                    .open_when_listed
                    .as_ref()
                    .is_some_and(|w| w.account == wanted.account && w.id == wanted.id);
                if !still || !summary.labels.iter().any(|l| l == "INBOX") {
                    return;
                }
                this.arrived(&wanted.account, vec![Mail::from_summary(summary)], cx);
                if this.open_listed(&wanted.account, &wanted.id, cx) {
                    this.open_when_listed = None;
                }
            })
            .ok();
        })
        .detach();
    }

    /// New threads in an account's inbox (`arrivals`), put in its Inbox, the split tabs
    /// that take them and All inboxes now, before their notifications show, rather than at
    /// the next listing: on screen if one of those is, and kept (`pending`) for when one is
    /// opened, from memory or the store.
    pub(super) fn arrived(&mut self, account: &str, rows: Vec<Mail>, cx: &mut Context<Self>) {
        if rows.is_empty() {
            return;
        }
        for mail in &rows {
            self.pending.add(View::Inbox, account, mail);
            for split in SPLIT_TABS {
                if split.holds(&mail.labels, None) == Some(true) {
                    self.pending.add(split, account, mail);
                }
            }
        }
        let shown = self.account_id.clone();
        // The lists kept in memory for a return, which a switch of account keeps too.
        let kept: Vec<View> = self
            .cache
            .keys()
            .copied()
            .filter(|view| {
                *view != self.mailbox && inbox_like(*view) && (view.is_every() || account == shown)
            })
            .collect();
        for view in kept {
            if let Some(list) = self.cache.get_mut(&view) {
                self.pending.apply(
                    view,
                    &shown,
                    list,
                    false,
                    |_| false,
                    |m| m.account.clone().unwrap_or_else(|| shown.clone()),
                );
            }
        }
        let here = inbox_like(self.mailbox) && (self.mailbox.is_every() || account == shown);
        if !here || self.status != Status::Ready {
            return;
        }
        let mut fresh = self.listed();
        self.pending.apply(
            self.mailbox,
            &shown,
            &mut fresh,
            false,
            |_| false,
            |m| m.account.clone().unwrap_or_else(|| shown.clone()),
        );
        // Put in as a listing would be, without counting as one: what is kept in `pending`
        // stays until Gmail's own listing agrees, and a notice on screen stays up. A
        // thread asked for stays asked for.
        let pending = std::mem::take(&mut self.pending);
        let notice = self.notice.clone();
        let wanted = self.open_when_listed.take();
        self.install(fresh, cx);
        self.pending = pending;
        self.notice = notice;
        if self.open_when_listed.is_none() {
            self.open_when_listed = wanted;
        }
        cx.notify();
    }

    /// A snoozed thread of `account` came back (`wake_due`, or another account's check):
    /// in its inbox now, unread, as a new arrival is (`arrived`); out of Snoozed and
    /// Reminders; and counted in its inbox's unread number, which was read before it woke.
    pub(super) fn woke(&mut self, account: &str, item: &Snooze, cx: &mut Context<Self>) {
        let shown = self.account_id.clone();
        let mut mail = Mail::from(item.mail.clone());
        mail.unread = true;
        for label in ["INBOX", "UNREAD"] {
            if !mail.labels.iter().any(|l| l == label) {
                mail.labels.push(label.into());
            }
        }
        // Not in Snoozed or Reminders any more, on screen or kept for a return.
        let gone = |m: &Mail| {
            m.id.as_deref() == Some(item.thread_id.as_str())
                && m.account.as_deref().unwrap_or(&shown) == account
        };
        for view in [View::Snoozed, View::Reminders] {
            for kept in [view, View::every(view)] {
                if kept != self.mailbox
                    && let Some(list) = self.cache.get_mut(&kept)
                {
                    list.retain(|m| !gone(m));
                }
            }
        }
        if matches!(self.mailbox.base(), View::Snoozed | View::Reminders) {
            for index in 0..self.mails.len() {
                if gone(&self.mails[index]) {
                    self.done[index] = true;
                    self.picked.remove(&index);
                }
            }
            if self.done.get(self.selected) == Some(&true) {
                self.selected = self.visible().first().copied().unwrap_or(0);
                self.load_selected(cx);
            }
        }
        // Its inbox has one more unread thread; its other labels too, unless it was unread
        // already (and so counted there).
        let was_unread = item.mail.unread;
        let counted = |counts: &mut HashMap<String, (u32, u32)>| {
            for label in mail.labels.iter().filter(|l| *l != "UNREAD") {
                if (label == "INBOX" || !was_unread)
                    && let Some((unread, _)) = counts.get_mut(label)
                {
                    *unread += 1;
                }
            }
        };
        // Still in the list, hidden since it was snoozed from here (kept for Undo): it is back,
        // so it shows again and is no longer the snooze's to undo.
        if !matches!(self.mailbox.base(), View::Snoozed | View::Reminders)
            && let Some(index) = self.mails.iter().position(&gone)
            && self.done.get(index) == Some(&true)
        {
            if let Some(position) = self.history.iter().position(|&row| row == index) {
                self.forget_cleared(position, cx);
            }
            self.removed_by.remove(&item.thread_id);
            self.done[index] = false;
            self.mails[index].unread = true;
            self.mails[index].labels = mail.labels.clone();
        }
        self.tally.touch(account);
        if account == shown {
            counted(&mut self.counts);
        } else {
            if let Some(unread) = self.account_unread.get_mut(account) {
                *unread += 1;
            }
            if let Some(counts) = self.account_counts.get_mut(account) {
                counted(counts);
            }
        }
        self.arrived(account, vec![mail], cx);
    }

    /// Opens the thread with this id of `account` if it is in the list. Returns whether it
    /// was. By both: two accounts' threads can have the same id.
    pub(super) fn open_listed(&mut self, account: &str, id: &str, cx: &mut Context<Self>) -> bool {
        let Some(index) = self
            .mails
            .iter()
            .position(|m| m.id.as_deref() == Some(id) && self.account_of(m) == account)
        else {
            return false;
        };
        if self.done.get(index) == Some(&true) {
            return false;
        }
        self.open(index);
        self.open_selected(cx);
        self.show_list(false, cx);
        cx.notify();
        true
    }

    /// Reads Gmail's change feed every 30 seconds while the app is open: shows a
    /// notification for each thread with a new unread message in the inbox, and applies
    /// any change to the open mailbox.
    pub(super) fn watch_for_mail(&mut self, cx: &mut Context<Self>) {
        const EVERY: Duration = Duration::from_secs(30);
        cx.spawn(async move |this, cx| {
            // The first look happens as soon as the account is ready, so it only takes stock
            // of what is already unread; anything arriving after that is announced.
            let mut first = true;
            let mut failed = false;
            loop {
                let ready = this
                    .update(cx, |this, _| this.connection.is_some())
                    .unwrap_or(false);
                let wait = if first && !ready {
                    Duration::from_secs(3)
                } else if first && failed {
                    // Without a pause a first look that fails is made again and again.
                    Duration::from_secs(15)
                } else if first {
                    Duration::ZERO
                } else {
                    this.update(cx, |this, _| {
                        nimbra_core::watching::check_interval(this.settings.check_every)
                    })
                    .unwrap_or(EVERY)
                };
                // An account a limit holds back is left alone until its cooldown is over.
                let wait = wait.max(
                    this.update(cx, |this, _| this.cooling_left(&this.account_id))
                        .ok()
                        .flatten()
                        .unwrap_or_default(),
                );
                // Until the next look, unless the server says sooner that something changed
                // (IMAP IDLE). Providers that cannot say return at once: the rest is waited.
                // In slices of at most half a minute, so that after a switch of account
                // it is the new account's server that is listened to, soon.
                let began = std::time::Instant::now();
                let start_gen = this.update(cx, |this, _| this.account_gen).ok();
                loop {
                    let left = wait.saturating_sub(began.elapsed());
                    if left.is_zero() {
                        break;
                    }
                    let slice = left.min(nimbra_core::watching::SLICE);
                    let current = this
                        .update(cx, |this, _| (this.account_gen, this.connection.clone()))
                        .ok();
                    let Some((generation, client)) = current else {
                        break;
                    };
                    if Some(generation) != start_gen {
                        break;
                    }
                    let sliced = std::time::Instant::now();
                    let woke = match client {
                        Some(client) => {
                            cx.background_executor()
                                .spawn(async move { client.wait_for_change(slice) })
                                .await
                        }
                        None => false,
                    };
                    if woke {
                        break;
                    }
                    // Cut short when the Mac wakes or the network is back.
                    if crate::integration::pause(
                        cx.background_executor()
                            .timer(slice.saturating_sub(sliced.elapsed())),
                    )
                    .await
                    {
                        break;
                    }
                }
                let Ok(client) = this.update(cx, |this, _| {
                    this.connection
                        .clone()
                        .map(|c| (c, this.account_gen, this.account_id.clone()))
                }) else {
                    break; // the window is gone
                };
                // The account checked, kept for its notifications: another may be shown by then.
                let Some((client, generation, account)) = client else {
                    continue; // not signed in
                };
                // The label list too, now and then: Gmail's change feed does not carry it.
                this.update(cx, |this, cx| this.refresh_labels(false, cx))
                    .ok();
                let from = this
                    .update(cx, |this, _| this.notify_from.clone())
                    .ok()
                    .flatten();
                // Its own folders looked at for new mail on every check, while it notifies.
                let watch = this
                    .update(cx, |this, _| this.notifies_filed())
                    .unwrap_or(false);
                client.watch_elsewhere(watch);
                let check = {
                    let client = client.clone();
                    cx.background_executor()
                        .spawn(async move {
                            match from {
                                // First look: just remember where the feed is now.
                                None => client.profile().map(|(_, at)| (at, None)),
                                Some(from) => match client.history(&from) {
                                    Ok(changes) => Ok((changes.latest.clone(), Some(changes))),
                                    Err(error) if error.is::<mail::HistoryExpired>() => {
                                        client.profile().map(|(_, at)| (at, None))
                                    }
                                    Err(error) => Err(error),
                                },
                            }
                        })
                        .await
                };
                failed = check.is_err();
                this.update(cx, |this, cx| {
                    this.feed_checked(&account, check.as_ref().err(), cx)
                })
                .ok();
                let Ok((at, changes)) = check else {
                    continue; // offline or signed out: try again next time
                };
                first = false;
                let (fresh, filed, store, notify_filed) = this
                    .update(cx, |this, cx| {
                        let store = this.store.clone();
                        let notify_filed = this.notifies_filed();
                        // Switched accounts meanwhile: this feed belongs to the other one.
                        if this.account_gen != generation {
                            return (Vec::new(), Vec::new(), store, notify_filed);
                        }
                        this.notify_from = Some(at);
                        // Its own folders' unread, for a badge that counts them.
                        this.count_elsewhere(Some(&account), cx);
                        let changed = changes.as_ref().is_some_and(|c| !c.threads.is_empty());
                        if changed {
                            this.feed_changes += 1;
                            this.sync_owed = true;
                        }
                        // First look, just after the account was opened: mail that arrived
                        // while its list was loading is behind this point, and no later look
                        // would bring it. All inboxes is listed afresh anyway.
                        if changes.is_none() && !this.mailbox.is_every() {
                            this.sync_owed = true;
                        }
                        this.keep_up(cx);
                        let Some(changes) = changes else {
                            // First look: what blocked senders left in the inbox meanwhile.
                            this.sweep_blocked(this.account_id.clone(), cx);
                            return (Vec::new(), Vec::new(), store, notify_filed);
                        };
                        // Mail filed in the account's own folders: screened, and with Notify
                        // about: All folders told about.
                        let filed = if this.screens_filed() {
                            changes.new_unread_elsewhere
                        } else {
                            Vec::new()
                        };
                        (changes.new_unread_inbox, filed, store, notify_filed)
                    })
                    .unwrap_or_default();
                if fresh.is_empty() && filed.is_empty() {
                    continue;
                }
                let (pictures, rules) = this
                    .update(cx, |this, _| {
                        (this.notification_pictures(), this.settings.rules.clone())
                    })
                    .unwrap_or_default();
                let account_for_rules = account.clone();
                // User rules and blocked senders' mail are moved away first, and never notify.
                let (fresh, summaries, rule_hits) = cx
                    .background_executor()
                    .spawn(async move {
                        let (fresh, rule_hits) = nimbra_core::rules::apply_to_incoming(
                            &*client,
                            &account_for_rules,
                            fresh,
                            &rules,
                        );
                        let matched_total: u64 = rule_hits.values().sum();
                        if matched_total > 0 {
                            eprintln!("nimbra: rules matched {matched_total} incoming hit(s)");
                        }
                        // Sender and subject for the first few; the rest are summed up.
                        let news = news_of(&*client, store.as_deref(), &fresh, filed, notify_filed);
                        let rows = arrivals(&*client, &news, &fresh);
                        let faces = faces_of(&news.named, pictures.as_ref());
                        (news.fresh, (news.named, rows, faces), rule_hits)
                    })
                    .await;
                if !rule_hits.is_empty() {
                    let _ = this.update(cx, |this, cx| {
                        this.record_rule_hits(rule_hits, cx);
                        this.sync_owed = true;
                        this.refresh(cx);
                    });
                }
                if fresh.is_empty() {
                    continue;
                }
                let (summaries, rows, faces) = summaries;
                let extra = fresh.len().saturating_sub(summaries.len());
                this.update(cx, |this, cx| {
                    // In the lists first, so the notification opens a thread that is there.
                    if this.account_gen == generation {
                        this.arrived(&account, rows, cx);
                    }
                    if !this.settings.notifications {
                        return;
                    }
                    for (mail, face) in summaries.iter().zip(&faces) {
                        let note_id = format!("acct:{account}:{}", mail.id);
                        crate::notify::show_from(
                            &note_id,
                            &mail.sender,
                            &mail.subject,
                            this.settings.notify_sound,
                            Some(crate::notify::Sender {
                                name: &mail.sender,
                                address: &mail.sender_address,
                                picture: face.as_deref(),
                            }),
                        );
                        if !crate::notify::alerts_allowed() {
                            crate::notify::show_mail_fallback(
                                note_id,
                                mail.sender.to_string(),
                                mail.subject.to_string(),
                                this.settings.notify_sound,
                                cx,
                            );
                        }
                    }
                    if extra > 0 {
                        crate::notify::show(
                            &format!("acct:{account}:more"),
                            "Nimbra",
                            &t!("app-mailbox-more-new", n = extra),
                            this.settings.notify_sound,
                        );
                    }
                    // Count only; never log senders or subjects.
                    eprintln!("nimbra: {} new unread threads", fresh.len());
                })
                .ok();
            }
        })
        .detach();
    }

    /// Records matched hit counters on rules and persists settings.
    pub(super) fn record_rule_hits(&mut self, hits: HashMap<String, u64>, cx: &mut Context<Self>) {
        if hits.is_empty() {
            return;
        }
        let mut changed = false;
        for rule in &mut self.settings.rules {
            if let Some(n) = hits.get(&rule.id) {
                rule.hit_count = rule.hit_count.saturating_add(*n);
                changed = true;
            }
        }
        if changed {
            self.save_settings(cx);
        }
    }

    /// Applies all active user rules across Inbox and Archive of every connected account.
    pub(super) fn apply_rules_now(&mut self, cx: &mut Context<Self>) {
        let rules = self.settings.rules.clone();
        if !rules
            .iter()
            .any(|r| r.enabled && r.has_condition() && r.has_action())
        {
            self.notice = Some("Нет активных правил для применения".into());
            cx.notify();
            return;
        }
        let mut clients: Vec<(String, Arc<mail::Client>)> = Vec::new();
        if let Some(client) = &self.connection {
            clients.push((self.account_id.clone(), client.clone()));
        }
        for (id, client) in &self.others {
            if !clients.iter().any(|(seen, _)| seen == id) {
                clients.push((id.clone(), client.clone()));
            }
        }
        if clients.is_empty() {
            self.notice = Some("Нет подключённых аккаунтов".into());
            cx.notify();
            return;
        }
        self.notice = Some("Применяю правила ко всем письмам…".into());
        cx.notify();
        cx.spawn(async move |this, cx| {
            let (total, all_hits) = cx
                .background_executor()
                .spawn(async move {
                    let mut total = 0usize;
                    let mut all_hits: HashMap<String, u64> = HashMap::new();
                    for (acc_id, client) in clients {
                        match nimbra_core::rules::apply_to_all_mail(&*client, &acc_id, &rules, 5) {
                            Ok((n, hits)) => {
                                total += n;
                                for (rid, cnt) in hits {
                                    *all_hits.entry(rid).or_insert(0) += cnt;
                                }
                            }
                            Err(err) => {
                                eprintln!("nimbra: apply rules for {acc_id} failed: {err}")
                            }
                        }
                    }
                    (total, all_hits)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.record_rule_hits(all_hits, cx);
                this.notice = Some(if total == 0 {
                    "Подходящих писем не найдено".into()
                } else {
                    format!("Правила применены: обработано {total} писем").into()
                });
                if total > 0 {
                    this.refresh(cx);
                } else {
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// The accounts that are not shown: their change feeds are read on the same schedule
    /// as the shown one's, for notifications, unread counts and All inboxes; and the
    /// snoozes and scheduled sends kept in their stores are carried out when due.
    pub(super) fn watch_other_accounts(&mut self, cx: &mut Context<Self>) {
        const EVERY: Duration = Duration::from_secs(30);
        cx.spawn(async move |this, cx| {
            // Where each account's feed was last read, by account id.
            let mut feeds: HashMap<String, String> = HashMap::new();
            loop {
                let wait = this
                    .update(cx, |this, _| {
                        let every =
                            nimbra_core::watching::check_interval(this.settings.check_every);
                        // Sooner while changes wait there for a connection.
                        let waiting = !this.away_waiting.is_empty();
                        if waiting {
                            crate::outbox::RETRY_EVERY
                        } else {
                            every
                        }
                    })
                    .unwrap_or(EVERY);
                crate::integration::pause(cx.background_executor().timer(wait)).await;
                let Ok((others, connected, writes)) = this.update(cx, |this, _| {
                    let others = this
                        .others
                        .iter()
                        .map(|(id, client)| (id.clone(), client.clone()))
                        .collect::<Vec<_>>();
                    // With the shown one's: a store can hold another account's threads.
                    let mut connected = this.others.clone();
                    if let Some(client) = &this.connection {
                        connected.insert(this.account_id.clone(), client.clone());
                    }
                    (others, connected, this.writes.clone())
                }) else {
                    break; // the window is gone
                };
                feeds.retain(|id, _| others.iter().any(|(other, _)| other == id));
                for (id, client) in others {
                    if this
                        .update(cx, |this, _| this.cooling_left(&id).is_some())
                        .unwrap_or(false)
                    {
                        continue; // held back by a limit: after its cooldown
                    }
                    // First, so that reading the account does not bring back what was cleared.
                    Self::catch_up_away(&this, cx, &id, &client).await;
                    let from = feeds.get(&id).cloned();
                    let account = id.clone();
                    let connected = connected.clone();
                    let writes = writes.clone();
                    // Opened when it was connected. Opening it here could wait on a question
                    // from the keychain, and hold up every account's checks with it.
                    let (store, db, labels) = this
                        .update(cx, |this, _| {
                            (
                                this.other_stores.get(&account).cloned(),
                                this.db_of(&account),
                                this.account_labels.get(&account).cloned(),
                            )
                        })
                        .unwrap_or_default();
                    let stamp = this.update(cx, |this, _| this.tally.stamp()).unwrap_or(0);
                    let pictures = this
                        .update(cx, |this, _| this.notification_pictures())
                        .ok()
                        .flatten();
                    let (screen_filed, notify_filed, rules) = this
                        .update(cx, |this, _| {
                            (
                                this.screens_filed(),
                                this.notifies_filed(),
                                this.settings.rules.clone(),
                            )
                        })
                        .unwrap_or_default();
                    let id_for_rules = id.clone();
                    client.watch_elsewhere(notify_filed);
                    let checked = cx
                        .background_executor()
                        .spawn(async move {
                            let swept = from.is_none();
                            let (at, fresh, filed, mut changed) = match from {
                                None => (client.profile()?.1, Vec::new(), Vec::new(), false),
                                Some(from) => match client.history(&from) {
                                    Ok(changes) => (
                                        changes.latest.clone(),
                                        changes.new_unread_inbox,
                                        if screen_filed {
                                            changes.new_unread_elsewhere
                                        } else {
                                            Vec::new()
                                        },
                                        !changes.threads.is_empty(),
                                    ),
                                    Err(error) if error.is::<mail::HistoryExpired>() => {
                                        (client.profile()?.1, Vec::new(), Vec::new(), true)
                                    }
                                    Err(error) => return Err(error),
                                },
                            };
                            let (fresh, rule_hits) = nimbra_core::rules::apply_to_incoming(
                                &*client,
                                &id_for_rules,
                                fresh,
                                &rules,
                            );
                            let matched_total: u64 = rule_hits.values().sum();
                            if matched_total > 0 {
                                changed = true;
                                eprintln!(
                                    "nimbra: rules matched {matched_total} incoming hit(s)"
                                );
                            }
                            // Its labels as its store last kept them, when not listed this
                            // session (`refresh_every_labels`).
                            let labels = labels.filter(|l| !l.is_empty()).unwrap_or_else(|| {
                                store
                                    .as_ref()
                                    .and_then(|store| store.load::<Saved>("meta"))
                                    .map(|saved| saved.labels)
                                    .unwrap_or_default()
                            });
                            let ids = listing::count_ids(labels.iter().map(|l| l.id.as_str()));
                            let counts = catch_up_other(&*client, db.as_deref(), &ids, changed);
                            // Blocked senders: moved away, and no notification.
                            if swept && let Some(store) = &store {
                                crate::blocking::sweep(&*client, store);
                            }
                            let news =
                                news_of(&*client, store.as_deref(), &fresh, filed, notify_filed);
                            let rows = arrivals(&*client, &news, &fresh);
                            // The inbox's, from the counts when they were just asked (not
                            // when blocked mail was just swept out of it).
                            let unread = counts
                                .as_ref()
                                .filter(|_| !swept)
                                .and_then(|counts| counts.get("INBOX"))
                                .map_or_else(|| listing::inbox_unread(&*client), |c| c.0);
                            let faces = faces_of(&news.named, pictures.as_ref());
                            let (summaries, extra) = (news.named, news.more);
                            // Snoozes and scheduled sends kept with this account.
                            let woken = store.as_ref().map_or_else(Vec::new, |store| {
                                nimbra_core::snooze::carry_out_due(
                                    &account,
                                    store,
                                    &connected,
                                    || writes.begin(),
                                )
                            });
                            anyhow::Ok((
                                at, summaries, extra, changed, unread, woken, rows, faces, counts,
                                rule_hits,
                            ))
                        })
                        .await;
                    this.update(cx, |this, cx| {
                        this.feed_checked(&id, checked.as_ref().err(), cx)
                    })
                    .ok();
                    let Ok((
                        at,
                        summaries,
                        extra,
                        changed,
                        unread,
                        woken,
                        rows,
                        faces,
                        counts,
                        rule_hits,
                    )) = checked
                    else {
                        continue; // offline or signed out: next time
                    };
                    feeds.insert(id.clone(), at);
                    this.update(cx, |this, cx| {
                        if !this.others.contains_key(&id) {
                            return;
                        }
                        if !rule_hits.is_empty() {
                            this.record_rule_hits(rule_hits, cx);
                        }
                        // Not over a change made here since it was asked.
                        if this.tally.fresh(&id, stamp) {
                            this.account_unread.insert(id.clone(), unread);
                            if let Some(counts) = counts {
                                crate::tally::keep(
                                    &this.account_id,
                                    &id,
                                    counts,
                                    &mut this.counts,
                                    &mut this.account_counts,
                                );
                            }
                            this.keep_tally(&id);
                        }
                        this.count_elsewhere(Some(&id), cx);
                        if !woken.is_empty() {
                            // Its store's list changed: the chips and Snoozed follow it.
                            this.reread_snoozed_of(id.clone(), cx);
                        }
                        // In its inbox (and All inboxes) now, not at the next check, and
                        // counted: the unread number above was read before it woke.
                        for item in &woken {
                            let whose = super::threads::owner_of(item, &id).to_string();
                            this.woke(&whose, item, cx);
                        }
                        if changed {
                            this.feed_changes += 1;
                        }
                        // In All inboxes first, so the notification opens a thread that is there.
                        this.arrived(&id, rows, cx);
                        if this.settings.notifications {
                            for (mail, face) in summaries.iter().zip(&faces) {
                                let note_id = format!("acct:{id}:{}", mail.id);
                                crate::notify::show_from(
                                    &note_id,
                                    &mail.sender,
                                    &mail.subject,
                                    this.settings.notify_sound,
                                    Some(crate::notify::Sender {
                                        name: &mail.sender,
                                        address: &mail.sender_address,
                                        picture: face.as_deref(),
                                    }),
                                );
                                if !crate::notify::alerts_allowed() {
                                    crate::notify::show_mail_fallback(
                                        note_id,
                                        mail.sender.to_string(),
                                        mail.subject.to_string(),
                                        this.settings.notify_sound,
                                        cx,
                                    );
                                }
                            }
                            // Back from a snooze, as when the account is the one shown.
                            for item in &woken {
                                let whose = item.mail.account.as_deref().unwrap_or(&id);
                                crate::notify::show(
                                    &format!("acct:{whose}:{}", item.thread_id),
                                    &if item.no_reply {
                                        t!("app-mailbox-no-reply-yet")
                                    } else {
                                        t!("app-mailbox-back-from-snooze")
                                    },
                                    &item.mail.subject,
                                    this.settings.notify_sound,
                                );
                            }
                            if extra > 0 {
                                crate::notify::show(
                                    &format!("acct:{id}:more"),
                                    "Nimbra",
                                    &t!("app-mailbox-more-new", n = extra),
                                    this.settings.notify_sound,
                                );
                            }
                        }
                        if changed
                            && this.mailbox.is_every()
                            && this.mailbox.base() != View::Search
                            && this.compose.is_none()
                            && !this.fetching()
                        {
                            this.fetch_every(cx);
                            this.checks.quiet();
                        }
                        cx.notify();
                    })
                    .ok();
                }
                // What the other accounts' stores sent meanwhile leaves Scheduled.
                this.update(cx, |this, cx| this.read_scheduled_away(cx))
                    .ok();
            }
        })
        .detach();
    }

    pub(super) fn fetch_inbox(&mut self, cx: &mut Context<Self>) {
        // Scheduled is listed from this Mac's lists: nothing to fetch.
        if self.in_scheduled() {
            self.show_scheduled(cx);
            return;
        }
        if self.mailbox.base() == View::Search && self.search_kept_only(cx) {
            return;
        }
        if self.mailbox.is_every() {
            self.fetch_every(cx);
            return;
        }
        // Listed from the kept mail (and kept, the first time), when it keeps the mailbox.
        if self.refresh_stored(cx) {
            return;
        }
        let Some(client) = self.connection.clone() else {
            return;
        };
        // The loading screen is only for a mailbox never listed before; one known to be
        // empty keeps showing as empty while it is checked again.
        if self.mails.is_empty() && !self.cache.contains_key(&self.mailbox) {
            self.status = Status::Loading;
        }
        let view = self.mailbox;
        let check = self.checks.start(view, &self.query);
        let asked = Asked::now(self.changes_seen());
        // A search lists what the kept mail has meanwhile.
        if view == View::Search {
            self.search_kept_first(check, cx);
        }
        cx.notify();
        let label_id = match view {
            View::Label(index) => self.labels.get(index).map(|label| label.id.clone()),
            View::Search => Some(self.query.clone()),
            _ => None,
        };
        let interactive = first_page_waited_on(
            view,
            self.kind_of(&self.account_id) == Some(AccountKind::Jmap),
            self.mails.is_empty() && self.status == Status::Loading,
        );
        let need_labels = self.needs_listing_labels();
        let known_labels: Vec<String> = self.labels.iter().map(|l| l.id.clone()).collect();
        let count = need_labels
            || self
                .counted
                .is_none_or(|at| !at.stands(self.changes_seen()));
        // A label is only known to hold by its id.
        let syncs = view.syncs(label_id.as_deref());
        let generation = self.account_gen;
        let stamp = self.tally.stamp();
        let store = self.store.clone();
        cx.spawn(async move |this, cx| {
            let result = within(cx.background_executor(), async move {
                let mut page = crate::checking::interactive_if(interactive, || {
                    listing::first_page(
                        &*client,
                        view,
                        label_id.as_deref(),
                        listing::PAGE,
                        need_labels,
                        &known_labels,
                        count,
                    )
                })?;
                if let Some(store) = &store {
                    crate::blocking::Screen::load(store).drop_threads(view, &mut page.threads);
                }
                // Rows are made here: each takes the local time and its formatting.
                let threads: Vec<Mail> = page
                    .threads
                    .into_iter()
                    .map(|summary| Mail::listed(summary, view))
                    .collect();
                anyhow::Ok((
                    page.email,
                    page.history_id,
                    threads,
                    page.labels,
                    page.counts,
                    page.next_page,
                ))
            })
            .await;
            this.update(cx, |this, cx| {
                // A different account was opened meanwhile: this answer is not for it.
                if this.account_gen != generation {
                    return;
                }
                // Ignore the answer if the user has moved to another mailbox or search
                // meanwhile, or a newer check is out.
                let shown = this.shows_checking();
                if !this.finish_check(check, cx) {
                    return;
                }
                match result {
                    Ok((email, history_id, threads, labels, counts, next_page)) => {
                        this.check_failures = 0;
                        this.checked.insert(this.record_for(view), asked);
                        this.paged.insert(view);
                        // Unless something was cleared while it was on its way.
                        if !this.writes.any() {
                            this.shifted.remove(&view);
                        }
                        match next_page {
                            Some(page) => this.next_pages.insert(view, page),
                            None => this.next_pages.remove(&view),
                        };
                        if syncs {
                            this.synced_to.insert(this.record_for(view), history_id);
                        }
                        this.take_counts(counts, stamp, asked);
                        if let Some(labels) = labels {
                            this.take_listing_labels(labels);
                        }
                        this.show_inbox(email, threads, cx);
                        // A change seen while this was loading may have come after it.
                        this.keep_up(cx);
                    }
                    Err(error) => this.check_failed(shown, error, cx),
                }
            })
            .ok();
        })
        .detach();
    }

    /// An account's labels: the one shown's, and another's as its store last kept them
    /// (`account_labels`, read when every account's mailboxes are).
    pub(super) fn labels_of(&self, account: &str) -> &[mail::Label] {
        if account == self.account_id {
            return &self.labels;
        }
        self.account_labels.get(account).map_or(&[], Vec::as_slice)
    }

    /// Adds a label just made in another account to what is known of its labels.
    pub(super) fn learn_label(&mut self, account: &str, label: mail::Label) {
        let labels = self.account_labels.entry(account.to_string()).or_default();
        if !labels.iter().any(|l| l.id == label.id) {
            labels.push(label);
            nimbra_core::listing::sort_labels(labels);
            self.merge_every_labels();
        }
    }

    /// Every account's labels by name (`every_labels`): the one shown's, and the others' as
    /// their stores last kept them. An open label of every account's stays open by name
    /// when the list moves under it. Disk, small.
    pub(super) fn refresh_every_labels(&mut self) {
        self.account_labels = self
            .settings
            .accounts
            .iter()
            .filter(|account| account.id != self.account_id)
            .map(|account| {
                let labels = self
                    .other_stores
                    .get(&account.id)
                    .and_then(|store| store.load::<Saved>("meta"))
                    .map(|saved| saved.labels)
                    .unwrap_or_default();
                (account.id.clone(), labels)
            })
            .collect();
        self.merge_every_labels();
    }

    /// Every account's labels by name again, from the lists in memory (the account shown's
    /// and `account_labels`), keeping a label of every account's open if it still exists.
    pub(super) fn merge_every_labels(&mut self) {
        let open = match self.mailbox.base() {
            View::Label(index) if self.mailbox.is_every() => {
                self.every_labels.get(index).map(|l| l.name.to_lowercase())
            }
            _ => None,
        };
        self.every_labels = listing::labels_by_name(
            self.settings
                .accounts
                .iter()
                .map(|account| (account.id.as_str(), self.labels_of(&account.id))),
        );
        if let Some(name) = open {
            match self
                .every_labels
                .iter()
                .position(|l| l.name.to_lowercase() == name)
            {
                Some(index) => self.mailbox = View::every(View::Label(index)),
                None => self.mailbox = View::ALL_INBOXES,
            }
        }
    }

    /// The accounts that take part in every account's `view`, with their connections and,
    /// for a label, their label of that name: Gmail's own mailboxes leave out the accounts
    /// with their own servers, and a label those without one by its name.
    pub(super) fn every_accounts(
        &self,
        view: View,
    ) -> Vec<(String, Arc<mail::Client>, Option<String>)> {
        self.settings
            .accounts
            .iter()
            .filter(|account| listing::takes_part(view, account.kind() != AccountKind::Gmail))
            // A search of one account (not the one shown) asks only it.
            .filter(|account| {
                view.base() != View::Search
                    || match &self.search_scope {
                        Scope::All => true,
                        Scope::Account(id) => account.id == *id,
                    }
            })
            .filter_map(|account| {
                let label = match view.base() {
                    View::Search => Some(self.query.clone()),
                    View::Label(index) => Some(
                        self.every_labels
                            .get(index)?
                            .ids
                            .iter()
                            .find(|(id, _)| *id == account.id)?
                            .1
                            .clone(),
                    ),
                    _ => None,
                };
                Some((
                    account.id.clone(),
                    self.client_for(Some(&account.id))?,
                    label,
                ))
            })
            .collect()
    }

    /// Every account's mailbox (All inboxes is every account's inbox): the first pages of
    /// each account's, fetched side by side, merged newest first, each row marked with its
    /// account. Also each account's count of it. An account that fails is left out (with a
    /// note); all failing is an error.
    fn fetch_every(&mut self, cx: &mut Context<Self>) {
        if self.connection.is_none() {
            return;
        }
        self.refresh_every_labels();
        let view = self.mailbox;
        // As far as it was scrolled: listing again must not drop the pages below the first.
        // Cleared rows do not count, or each listing after a Done would reach further.
        let accounts: Vec<_> = self
            .every_accounts(view)
            .into_iter()
            .map(|(id, client, label)| {
                let listed = self
                    .mails
                    .iter()
                    .zip(&self.done)
                    .filter(|(mail, done)| !**done && self.account_of(mail) == id)
                    .count();
                let db = self.db_of(&id);
                let store = self.store_of(&id);
                (
                    id,
                    client,
                    label,
                    listing::all_inboxes_count(listed),
                    db,
                    store,
                )
            })
            .collect();
        let inbox = view == View::ALL_INBOXES;
        if self.mails.is_empty() && !self.cache.contains_key(&view) {
            self.status = Status::Loading;
            // As when Nimbra opens: what was saved picks what to draw until Gmail answers.
            self.all_inboxes_saved_empty = inbox
                && !self.inbox_has_mail()
                && self.settings.accounts.iter().all(|account| {
                    crate::store::Store::saved_empty(&account.id, &record(View::Inbox))
                });
        }
        let check = self.checks.start(view, &self.query);
        let seen = Asked::now(self.changes_seen());
        // A search lists what the kept mail has meanwhile.
        if view.base() == View::Search {
            self.search_kept_first(check, cx);
        }
        cx.notify();
        let generation = self.account_gen;
        let counted = self.every_count_ids();
        let mut listing = EveryListing {
            view,
            check,
            seen,
            stamp: self.tally.stamp(),
            generation,
            asked: accounts.len(),
            answered: 0,
            failed: 0,
            first_error: None,
            listed: false,
            carried: HashSet::new(),
        };
        cx.spawn(async move |this, cx| {
            let executor = cx.background_executor().clone();
            // A deadline each, so that one account cannot hold up the others.
            let mut pending: futures::stream::FuturesUnordered<_> = accounts
                .into_iter()
                .enumerate()
                .map(|(order, (id, client, label, count, db, store))| {
                    let account = id.clone();
                    let ids = counted.clone();
                    let listing = within(&executor, async move {
                        let mut part = match db {
                            // Kept: the account's feed applied, then its kept rows.
                            Some(db)
                                if nimbra_core::mailstore::stored_name(
                                    view.base(),
                                    label.as_deref(),
                                )
                                .is_some() =>
                            {
                                every_kept(&*client, &db, &account, view, label.as_deref(), count)?
                            }
                            _ => crate::checking::searching(view, || {
                                listing::account_view::<Mail>(
                                    &*client,
                                    &account,
                                    view,
                                    label.as_deref(),
                                    count,
                                )
                            })?,
                        };
                        screened(store.as_deref(), view, &mut part.0);
                        // The sidebar's counts of every account's mailboxes, while here.
                        Ok((part, client.counts(&ids)))
                    });
                    async move { (order, id, listing.await) }
                })
                .collect();
            // What has come after a moment shows, and the slower accounts' rows go in as
            // they come: one account slow to answer never holds up the others.
            let grace = if view.base() == View::Search {
                crate::checking::SEARCH_GRACE
            } else {
                crate::checking::EVERY_GRACE
            };
            let mut answers =
                crate::checking::answered_within(&executor, &mut pending, grace).await;
            loop {
                // In the accounts' order, whatever order they answered in.
                answers.sort_by_key(|(order, _, _)| *order);
                let results = answers.into_iter().map(|(_, id, result)| (id, result));
                let more = this
                    .update(cx, |this, cx| {
                        this.every_answered(&mut listing, results, cx)
                    })
                    .unwrap_or(false);
                if !more {
                    return;
                }
                let Some(answer) = pending.next().await else {
                    return;
                };
                answers = vec![answer];
            }
        })
        .detach();
    }

    /// Some of every account's answers to `fetch_every` are in (all of them, but for a
    /// search): put on screen, the slower accounts' rows going in at their dates. Whether
    /// more are still wanted.
    fn every_answered(
        &mut self,
        listing: &mut EveryListing,
        results: impl Iterator<
            Item = (
                String,
                anyhow::Result<(EveryPart, HashMap<String, (u32, u32)>)>,
            ),
        >,
        cx: &mut Context<Self>,
    ) -> bool {
        let view = listing.view;
        if self.account_gen != listing.generation {
            return false;
        }
        let mut parts = Vec::new();
        if !listing.listed {
            self.every_reached.remove(&view);
        }
        // The accounts in this answer, and those of them that answered with their rows.
        let mut answering = HashSet::new();
        let mut fresh = HashSet::new();
        let mut counted = Vec::new();
        for (id, result) in results {
            listing.answered += 1;
            answering.insert(id.clone());
            if result.is_ok() {
                fresh.insert(id.clone());
                self.every_reached
                    .entry(view)
                    .or_default()
                    .insert(id.clone());
            }
            parts.push((
                id.clone(),
                result.map(|(part, counts)| {
                    // Not over a change made here since it was asked.
                    if self.tally.fresh(&id, listing.stamp) && !counts.is_empty() {
                        crate::tally::keep(
                            &self.account_id,
                            &id,
                            counts,
                            &mut self.counts,
                            &mut self.account_counts,
                        );
                        counted.push(id.clone());
                    }
                    part
                }),
            ));
        }
        for id in counted {
            self.keep_tally(&id);
        }
        // The check runs (and its line shows) until the last account has answered.
        let done = listing.answered >= listing.asked;
        let shown = self.shows_checking();
        if done {
            if !self.finish_check(listing.check, cx) {
                return false;
            }
        } else if !self
            .checks
            .is_current(listing.check, self.mailbox, &self.query)
        {
            return false;
        }
        let listing::AllInboxes {
            rows,
            pages,
            unread,
            failed,
            first_error,
        } = listing::all_inboxes(parts);
        listing.failed += failed;
        if listing.first_error.is_none() {
            listing.first_error = first_error;
        }
        // Nothing to show yet, and more to come: the list keeps loading.
        if !done && !listing.listed && rows.is_empty() {
            return true;
        }
        let inbox = view == View::ALL_INBOXES;
        if inbox {
            let stamp = listing.stamp;
            let fresh: Vec<_> = unread
                .into_iter()
                .filter(|(id, _)| self.tally.fresh(id, stamp))
                .collect();
            self.account_unread.extend(fresh);
            self.all_inboxes_reached =
                listing.failed == 0 && listing.asked >= self.settings.accounts.len();
        }
        // A late account's next page goes with the others'.
        let mut all_pages = if listing.listed {
            self.all_next.get(&view).cloned().unwrap_or_default()
        } else {
            HashMap::new()
        };
        all_pages.extend(pages);
        self.set_all_pages(view, all_pages);
        if !self.writes.any() {
            self.shifted.remove(&view);
        }
        if self.mailbox != view {
            return false;
        }
        let mut quiet = false;
        if done {
            // Some accounts asking to slow down, in the background: said like the rest only
            // once it keeps happening.
            let busy = listing.first_error.as_ref().is_some_and(kept::is_busy);
            if listing.failed == listing.asked
                && let Some(error) = listing.first_error.take()
            {
                self.check_failed(shown, error, cx);
                return false;
            }
            quiet = if listing.failed == 0 {
                self.check_failures = 0;
                false
            } else if busy {
                self.check_failures += 1;
                let quiet = kept::quiet_failure(true);
                if !quiet {
                    self.check_failures = 0;
                }
                quiet
            } else {
                false
            };
        }
        if !listing.listed {
            let mut rows = rows;
            if !done && view.base() != View::Search {
                // Some accounts are still to answer: their rows from before stay on screen
                // until they do, rather than leaving the list for a moment.
                let waiting: Vec<Mail> = self
                    .listed()
                    .into_iter()
                    .filter(|m| !answering.contains(self.account_of(m)))
                    .collect();
                listing.carried = waiting
                    .iter()
                    .map(|m| self.account_of(m).to_string())
                    .collect();
                crate::listing::insert_by_date(
                    &mut rows,
                    waiting,
                    |m| self.thread_key(m),
                    |m| m.timestamp_ms,
                );
            }
            self.install(rows, cx);
            listing.listed = true;
        } else {
            // A carried account's rows from before give way to what it answered.
            let replaced: HashSet<String> = listing.carried.intersection(&fresh).cloned().collect();
            listing.carried.retain(|id| !replaced.contains(id));
            if !rows.is_empty() || !replaced.is_empty() {
                // Late rows: in at their dates, with what is on screen held where it is.
                self.insert_late_rows(rows, &replaced, cx);
            }
        }
        if done && listing.failed == 0 {
            self.checked.insert(self.record_for(view), listing.seen);
        }
        // Checked: the background fills may start (they wait for a first check).
        self.fill_ready = true;
        self.tend_fills(cx);
        // After the listing, which clears the notice.
        if quiet {
            self.sync_owed = true;
        } else if done && listing.failed > 0 {
            self.notice = Some(t!("app-mailbox-not-checked", n = listing.failed));
        }
        // Count only; never addresses or subjects.
        eprintln!(
            "nimbra: every account's {:?} listed ({} threads, {} of {} accounts in)",
            view.base(),
            self.mails.len(),
            listing.answered,
            listing.asked
        );
        !done
    }

    /// A slower account's rows, put in at their dates (`fetch_every`), in place of its rows
    /// from before when it is one of `replaced`; the open thread, the
    /// picked ones and the undo history follow their threads, and the thread held in place
    /// (`list_anchor`) stays where it is on screen.
    fn insert_late_rows(
        &mut self,
        rows: Vec<Mail>,
        replaced: &HashSet<String>,
        cx: &mut Context<Self>,
    ) {
        let anchor = self.list_anchor();
        let mut list = self.listed();
        crate::listing::replace_late(
            &mut list,
            rows,
            |m| replaced.contains(self.account_of(m)),
            |m| self.thread_key(m),
            |m| m.timestamp_ms,
        );
        self.install(list, cx);
        if let Some(anchor) = anchor {
            self.hold_anchor(anchor);
        }
    }

    /// The account shown's sidebar counts as the server has them, asked for at `stamp`
    /// (`Tally::stamp`): dropped if a change made here since is not in them, so they are
    /// asked for again with the next check. Merged (`tally::keep`): a label the answer has
    /// no count for keeps the one it had.
    pub(super) fn take_counts(&mut self, counts: crate::tally::Counts, stamp: u64, asked: Asked) {
        if counts.is_empty() || !self.tally.fresh(&self.account_id, stamp) {
            return;
        }
        self.counts.extend(counts);
        self.counted = Some(asked);
        self.keep_tally(&self.account_id.clone());
        // A mailbox on screen listed whole says better than the server's count of it.
        self.count_listed();
    }

    /// Counts the shown account's labels `ids` for the sidebar in the background, once its
    /// list is on screen (`kept::Refreshed::count_after`): what this connection has not
    /// counted yet, or not for `listing::COUNT_EVERY`. On IMAP each folder is asked on its
    /// own, so a page or a change asked for meanwhile goes between two.
    pub(super) fn count_shown(&mut self, ids: Vec<String>, cx: &mut Context<Self>) {
        let Some(client) = self.connection.clone() else {
            return;
        };
        if ids.is_empty() || self.is_demo() {
            return;
        }
        let generation = self.account_gen;
        let stamp = self.tally.stamp();
        let asked = Asked::now(self.changes_seen());
        cx.spawn(async move |this, cx| {
            let counts = cx
                .background_executor()
                .spawn(async move { client.counts(&ids) })
                .await;
            this.update(cx, |this, cx| {
                // A different account was opened meanwhile: not its counts.
                if this.account_gen != generation {
                    return;
                }
                this.take_counts(counts, stamp, asked);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Keeps what `account`'s sidebar counts, inbox and own folders were last found to hold
    /// in its store (`tally::Kept`), for the next launch; nothing when it is what was kept
    /// last. Not blocking: the store writes it on its own thread.
    pub(super) fn keep_tally(&mut self, account: &str) {
        let shown = account == self.account_id;
        let store = if shown {
            self.store.as_ref()
        } else {
            self.other_stores.get(account)
        };
        let Some(store) = store.cloned() else {
            return;
        };
        let counts = if shown {
            self.counts.clone()
        } else {
            self.account_counts
                .get(account)
                .cloned()
                .unwrap_or_default()
        };
        let inbox = if shown {
            self.counts.get("INBOX").map(|(unread, _)| *unread)
        } else {
            self.account_unread.get(account).copied()
        };
        let kept = crate::tally::Kept {
            counts,
            inbox,
            elsewhere: self.unread_elsewhere.get(account).copied(),
        };
        if self.tallies_kept.get(account) == Some(&kept) {
            return;
        }
        self.tallies_kept.insert(account.to_string(), kept.clone());
        store.save_soon(crate::tally::RECORD, kept);
    }

    /// Fills in `account`'s counts from what its store kept (`tally::Kept`), where nothing
    /// newer was found this session: its sidebar counts, and for an account not shown its
    /// inbox's unread; its unread outside the inbox while the badge counts them.
    pub(super) fn restore_tally(&mut self, account: &str, kept: crate::tally::Kept) {
        self.tallies_kept.insert(account.to_string(), kept.clone());
        let mut elsewhere = self.unread_elsewhere.get(account).copied();
        let wants_elsewhere = self.wants_elsewhere();
        if account == self.account_id {
            kept.restore(
                &mut self.counts,
                None,
                wants_elsewhere.then_some(&mut elsewhere),
            );
        } else {
            let mut inbox = self.account_unread.get(account).copied();
            let counts = self.account_counts.entry(account.to_string()).or_default();
            kept.restore(
                counts,
                Some(&mut inbox),
                wants_elsewhere.then_some(&mut elsewhere),
            );
            if let Some(inbox) = inbox {
                self.account_unread.insert(account.to_string(), inbox);
            }
        }
        if let Some(elsewhere) = elsewhere {
            self.unread_elsewhere.insert(account.to_string(), elsewhere);
        }
    }

    /// The open mailbox, when it is listed whole (every row in, no next page), gives its
    /// own sidebar count: Drafts its rows, the inbox, its tabs and the labels their unread
    /// rows (a label's archived ones too). Under every account's mailbox, each account
    /// listed whole gives its own. The server's count is for what changed elsewhere, and
    /// comes later.
    pub(super) fn count_listed(&mut self) {
        let view = self.mailbox;
        if self.status != Status::Ready || !self.query.is_empty() || self.is_demo() {
            return;
        }
        let label_id = match view.base() {
            View::Label(index) if !view.is_every() => {
                self.labels.get(index).map(|label| label.id.clone())
            }
            _ => None,
        };
        let Some((label, total)) = listing::count_of(view, label_id.as_deref()) else {
            return;
        };
        // The accounts listed whole here.
        let whole: Vec<String> = if view.is_every() {
            let more = self.all_next.get(&view);
            self.every_reached
                .get(&view)
                .into_iter()
                .flatten()
                .filter(|account| more.is_none_or(|pages| !pages.contains_key(*account)))
                .cloned()
                .collect()
        } else if self.paged.contains(&view) && !self.next_pages.contains_key(&view) {
            vec![self.account_id.clone()]
        } else {
            Vec::new()
        };
        let visible = self.visible();
        let found: Vec<(String, u32)> = whole
            .into_iter()
            .map(|account| {
                let rows = visible
                    .iter()
                    .map(|&i| &self.mails[i])
                    .filter(|m| self.account_of(m) == account);
                let value = crate::tally::listed(rows, total);
                (account, value)
            })
            .collect();
        for (account, value) in found {
            let changed = if account == self.account_id {
                crate::tally::set(&mut self.counts, &label, total, value)
            } else if label == "INBOX" {
                self.account_unread.insert(account.clone(), value) != Some(value)
            } else {
                let counts = self.account_counts.entry(account.clone()).or_default();
                crate::tally::set(counts, &label, total, value)
            };
            if changed {
                self.tally.touch(&account);
            }
        }
    }

    /// The labels every account's mailboxes are counted by in the sidebar: the system ones
    /// with a count (see `listing::count_of`).
    fn every_count_ids(&self) -> Vec<String> {
        listing::count_ids(std::iter::empty())
    }

    /// Shows a freshly fetched listing, reusing thread contents already in memory and
    /// keeping the open thread and any just-cleared threads as they were.
    pub(super) fn show_inbox(&mut self, email: String, fresh: Vec<Mail>, cx: &mut Context<Self>) {
        // A different Google account than the one the store was saved for: start clean.
        if self.account.contains('@') && self.account.as_ref() != email.as_str() {
            if let Some(store) = &self.store {
                store.clear_soon();
            }
            if let Some(db) = self.db_of(&self.account_id) {
                db.clear_soon();
            }
            self.inboxes_saved_empty.remove(&self.account_id);
            self.cache.clear();
            self.outbox = Outbox::default();
            self.outbox_pending = None;
            self.counts.clear();
            self.labels.clear();
            self.forget_checked();
            if let Some(client) = &self.connection {
                client.forget_rows();
            }
        }
        self.me_initials = email
            .chars()
            .next()
            .map(|c| c.to_uppercase().to_string())
            .unwrap_or_default()
            .into();
        let generation = self.account_gen;
        self.remember_account(&email, cx);
        if self.account_gen != generation {
            return; // it was a second sign-in to an account already here
        }
        self.load_photo(self.account_id.clone(), cx);
        self.account = email.into();

        self.install(fresh, cx);
    }

    /// Fetches the messages of the open thread the first time it is shown.
    /// The user opened this thread themselves (clicked it, moved to it with the keyboard,
    /// or clicked its text): mark it read, here and in Gmail, and fetch its content.
    ///
    /// A thread that is only shown because a mailbox was just opened stays unread until
    /// then; see `load_selected`.
    pub(super) fn open_selected(&mut self, cx: &mut Context<Self>) {
        self.kept_unread = None;
        // One left before its content came is read now.
        if let Some((id, account)) = self.read_on_load.take()
            && let Some(row) = self.row_of(&id, &account)
        {
            self.set_unread(row, false, cx);
        }
        match self.settings.mark_read {
            // Once its content is here when it is not yet: which of its messages are unread
            // decides which come open (`listing::Earlier::expanded`).
            crate::settings::MarkRead::Open => match self.mails.get(self.selected) {
                Some(m) if !m.loaded && m.unread => self.read_on_load = Some(self.thread_key(m)),
                _ => self.set_unread(self.selected, false, cx),
            },
            crate::settings::MarkRead::Never => {}
            // Read once it has stayed open for two seconds.
            crate::settings::MarkRead::Delay => {
                let id = self.mails.get(self.selected).and_then(|m| m.id.clone());
                cx.spawn(async move |this, cx| {
                    cx.background_executor()
                        .timer(nimbra_core::notifying::MARK_READ_DELAY)
                        .await;
                    this.update(cx, |this, cx| {
                        let still = this.mails.get(this.selected).and_then(|m| m.id.clone());
                        if still.is_some() && still == id && this.kept_unread.is_none() {
                            this.set_unread(this.selected, false, cx);
                        }
                    })
                    .ok();
                })
                .detach();
            }
        }
        self.load_selected(cx);
    }

    /// Fetches the content of the thread on show, without marking it read.
    pub(super) fn load_selected(&mut self, cx: &mut Context<Self>) {
        self.pictures.new_view(std::time::Instant::now());
        // Edit draft waits on one row: another row opened, it waits no more.
        if let Some(((thread, account), _)) = &self.draft_wanted
            && self.mails.get(self.selected).is_none_or(|m| {
                message_window::key_of(m) != *thread || self.account_of(m) != account
            })
        {
            self.draft_wanted = None;
        }
        let Some(mail) = self.mails.get(self.selected) else {
            return;
        };
        // A draft being saved is not asked for until its save is answered
        // (`composer_saved` opens it then): what Gmail lists for it is about to change.
        if self.draft_saving(mail) {
            return;
        }
        if self.mailbox.base() == View::Drafts && !self.is_demo() {
            self.prefetch_draft(self.selected, cx);
        }
        let Some(thread) = self.mails.get(self.selected).map(|m| self.thread_key(m)) else {
            return;
        };
        // The one left opens as it first showed, next time.
        if self.opened.as_ref() != Some(&thread) {
            // Shown in its own formatting for a search's sake only (`open_found`): no more.
            if self.original_for_found.take_if(|k| *k != thread).is_some() {
                self.original = false;
            }
            if let Some(left) = self.opened.replace(thread) {
                self.first_look(&left);
            }
            // Already here (kept): opened where the search found its words.
            self.open_found(self.selected);
        }
        let mail = &self.mails[self.selected];
        let (false, Some(id)) = (mail.loaded, mail.id.clone()) else {
            return;
        };
        let account = self.account_of(mail).to_string();
        self.load_body(id, account, cx);
    }

    /// A conversation opened from a search opens the message the search found (the latest
    /// is open anyway), its quoted history too when only that has the words, and scrolls
    /// to them (`found_scroll`).
    fn open_found(&mut self, row: usize) {
        let found = (self.mailbox.base() == View::Search)
            .then(|| super::finder::found_place(&self.mails[row], &self.search_words))
            .flatten();
        self.found_scroll.set(found.is_some());
        let Some((k, quoted)) = found else {
            return;
        };
        if let Some(e) = k.checked_sub(1) {
            self.mails[row].earlier[e].expanded = true;
        }
        // Only its quoted history has them: shown, as its "•••" would.
        if quoted {
            let mail = &self.mails[row];
            let header = if k == 0 {
                &mail.header
            } else {
                &mail.earlier[k - 1].header
            };
            let key =
                crate::mail_views::message_key(&self.original_thread(mail), &header.message_id, k);
            self.history_shown.insert(key);
            // Gmail-style history is only in its HTML (the native reader leaves it out):
            // this conversation shows in its own formatting, until another is opened.
            let blocks = if k == 0 {
                &mail.body
            } else {
                &mail.earlier[k - 1].blocks
            };
            let in_blocks = blocks
                .iter()
                .any(|b| !super::finder::found_ranges(&b.text, &self.search_words).is_empty());
            if !in_blocks && !self.original {
                self.original = true;
                self.original_for_found = Some(self.thread_key(mail));
            }
        }
    }

    /// Fetches a thread's content.
    pub(super) fn load_body(&mut self, id: String, account: String, cx: &mut Context<Self>) {
        let key: ThreadKey = (id.clone(), account.clone());
        // A row made up for a new draft has what it shows already (or, kept from an
        // earlier run, nothing): never asked of the provider.
        if super::composer::made_up(&id) {
            if let Some(row) = self.row_of(&id, &account) {
                self.mails[row].loaded = true;
            }
            cx.notify();
            return;
        }
        let Some(client) = self.client_for(Some(&account)) else {
            // Another account's, which is not connected: nothing is on its way.
            if self.connection.is_some() {
                self.body_failed.insert(key);
                cx.notify();
            }
            return;
        };
        let generation = self.account_gen;
        self.body_failed.remove(&key);
        let opened = key.clone();
        cx.notify();
        // Kept on this Mac with the same snippet and message count: opened from there, at
        // once and offline too; else asked of the server, and kept.
        let db = self.db_of(&account);
        let listed = self.row_of(&id, &account).map(|row| {
            (
                self.mails[row].snippet.clone(),
                self.mails[row].thread.clone(),
            )
        });
        // A draft changes in place (same message count, often the same snippet): its kept
        // copy may be from before its last save, so it is asked of the server first.
        let draft = self
            .row_of(&id, &account)
            .is_some_and(|row| crate::data::has_draft(&self.mails[row]));
        let jmap = self.kind_of(&account) == Some(AccountKind::Jmap);
        cx.spawn(async move |this, cx| {
            let thread_id = id.clone();
            let result = within(cx.background_executor(), async move {
                let kept = || {
                    let (Some(db), Some((snippet, count))) = (&db, &listed) else {
                        return None;
                    };
                    db.thread(&thread_id)
                        .ok()
                        .flatten()
                        .filter(|row| row.loaded && row.snippet == *snippet && row.thread == *count)
                };
                if !draft && let Some(row) = kept() {
                    return Ok(Opened::Kept(Box::new(row)));
                }
                // A draft just saved has a new message: asked for once more if not found.
                let read = || crate::checking::interactive_if(jmap, || client.thread(&thread_id));
                let fetched = if draft {
                    super::composer::once_more(read, mail::is_gone, || {
                        std::thread::sleep(std::time::Duration::from_millis(1500))
                    })
                } else {
                    read()
                };
                match fetched {
                    Ok(messages) => Ok(Opened::Fetched(messages)),
                    // Offline: the kept copy is better than nothing.
                    Err(error) => match kept().filter(|_| draft) {
                        Some(row) => Ok(Opened::Kept(Box::new(row))),
                        None => Err(error),
                    },
                }
            })
            .await;
            this.update(cx, |this, cx| {
                // A different account was opened meanwhile: this answer is not for it.
                if this.account_gen != generation {
                    return;
                }
                // Unless marked unread meanwhile.
                if this.read_on_load.take_if(|k| *k == opened).is_some()
                    && this.kept_unread.as_ref() != Some(&opened.0)
                    && let Some(row) = this.row_of(&opened.0, &opened.1)
                {
                    this.set_unread(row, false, cx);
                }
                let result = match result {
                    Ok(Opened::Kept(row)) => {
                        let mut row = *row;
                        if let Some(at) = this.row_of(&id, &account) {
                            row.account = this.mails[at].account.clone();
                            let mut kept = Mail::from(row);
                            kept.refresh_time();
                            let now = this.mails[at].clone();
                            if let Some(merged) = crate::data::merge(&[kept], vec![now]).pop() {
                                this.mails[at] = merged;
                            }
                            this.open_found(at);
                            cx.notify();
                        }
                        return;
                    }
                    Ok(Opened::Fetched(messages)) => Ok(messages),
                    Err(error) => Err(error),
                };
                match result {
                    Ok(messages) => {
                        // The inbox may have been reloaded meanwhile, so look the thread up again.
                        if let Some(row) = this.row_of(&id, &account) {
                            this.mails[row].fill(messages);
                            this.open_found(row);
                            this.keep_loaded(&account, this.mails[row].row.clone());
                            this.persist(cx);
                        } else if let Some(mail) = this.cache.values_mut().flatten().find(|m| {
                            m.id.as_deref() == Some(id.as_str())
                                && m.account.as_deref().unwrap_or(&this.account_id) == account
                        }) {
                            // Its mailbox was left; its own window may still be waiting for it.
                            // Kept too, as on screen: that list keeps no text the store has
                            // when it is left again (`listed_light`).
                            mail.fill(messages);
                            let row = mail.row.clone();
                            this.keep_loaded(&account, row);
                        }
                        cx.notify();
                    }
                    Err(error) => {
                        this.body_failed.insert(key);
                        this.fail(error, cx);
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    /// Sends a change to Gmail. If it removed the thread from the list and Gmail refuses,
    /// the thread is put back.
    pub(super) fn sync(
        &mut self,
        index: usize,
        change: mail::Change,
        removed: bool,
        cx: &mut Context<Self>,
    ) {
        // Trashing a row made up for a new draft deletes that draft (`trash_made_up`).
        if change == mail::Change::Trash
            && let Some(id) = self.mails.get(index).and_then(|m| m.id.clone())
            && super::composer::made_up(&id)
        {
            let account = self.account_of(&self.mails[index]).to_string();
            self.pending.remove(View::Drafts, &account, &id);
            self.trash_made_up(&id, cx);
            return;
        }
        let (Some(client), Some(id)) = (
            self.client_at(index),
            self.mails.get(index).and_then(|m| m.id.clone()),
        ) else {
            return;
        };
        // In Drafts, deleting deletes the draft itself, for good once Undo is over, as
        // Gmail does; its conversation's other messages stay where they are.
        let key = (id.clone(), self.account_of(&self.mails[index]).to_string());
        if change == mail::Change::Untrash && self.discarding.remove(&key) {
            self.pending.forget(View::Drafts, &key.1, &id);
            return;
        }
        if change == mail::Change::Trash && removed && self.mailbox.base() == View::Drafts {
            self.pending.remove(View::Drafts, &key.1, &id);
            self.discarding.insert(key.clone());
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(UNDO_DELAY).await;
                this.update(cx, |this, cx| this.discard_listed(client, key, cx))
                    .ok();
            })
            .detach();
            return;
        }
        // Out of a label to the inbox: out of the label too (`label_to_leave`).
        if change == mail::Change::Unarchive
            && removed
            && let Some(label) = self.label_to_leave(index)
        {
            self.leave_label(index, label, cx);
            return;
        }
        let account = self.account_of(&self.mails[index]).to_string();
        let mail = self.mails[index].clone();
        self.reflect(&account, &mail, change);
        self.sync_thread(client, account, id, change, removed, cx);
    }

    /// Deletes the draft behind a row deleted in Drafts (`sync`), unless Undo took it back.
    fn discard_listed(
        &mut self,
        client: Arc<mail::Client>,
        key: ThreadKey,
        cx: &mut Context<Self>,
    ) {
        if !self.discarding.remove(&key) {
            return;
        }
        let (thread, account) = key;
        let working = self.writes.begin();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn({
                    let thread = thread.clone();
                    async move {
                        let _working = working;
                        client
                            .draft_for_thread(&thread)
                            .and_then(|draft| client.delete_draft(&draft.id))
                    }
                })
                .await;
            this.update(cx, |this, cx| {
                this.tally.touch(&account);
                if let Err(error) = result
                    && !mail::is_gone(&error)
                    && !error.is::<mail::DraftGone>()
                {
                    // Listed again in Drafts, where it still is.
                    this.pending.forget(View::Drafts, &account, &thread);
                    this.notice = Some(t!(
                        "app-mailbox-draft-not-deleted",
                        error = error_text(&error)
                    ));
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// What `change` to `mail` (of `account`) does to the other mailboxes, at once: the
    /// same thread kept in memory elsewhere shows its star and read state, and it shows in
    /// the mailbox it goes to and leaves the ones it goes from (`pending`), before they are
    /// listed again.
    pub(super) fn reflect(&mut self, account: &str, mail: &Mail, change: mail::Change) {
        use mail::Change::*;
        let Some(thread) = mail.id.clone() else {
            return;
        };
        let mut now = mail.clone();
        match change {
            Star => now.starred = true,
            Unstar => now.starred = false,
            MarkRead => now.unread = false,
            MarkUnread => now.unread = true,
            _ => {}
        }
        let shown = self.account_id.clone();
        for list in self.cache.values_mut() {
            for kept in list.iter_mut().filter(|m| {
                m.id.as_deref() == Some(thread.as_str())
                    && m.account.as_deref().unwrap_or(&shown) == account
            }) {
                kept.starred = now.starred;
                kept.unread = now.unread;
            }
        }
        let pending = &mut self.pending;
        let (into, out_of) = reflected(change);
        for &view in into {
            pending.add(view, account, &now);
        }
        for &view in out_of {
            pending.remove(view, account, &thread);
        }
        // Undone (or put back): no longer kept out of where the change it undoes took it
        // from, so those lists show it again as they list it.
        if let Some(undone) = change.inverse() {
            let (_, left) = reflected(undone);
            for &view in left.iter().filter(|view| !into.contains(view)) {
                pending.forget(view, account, &thread);
            }
        }
        // Out of the lists kept for a return at once, not only when one is shown: a listing
        // of one of them can agree with the change (and end it in `pending`) before another
        // is shown from memory. Undo puts it back in them.
        let key = (thread.clone(), account.to_string());
        if matches!(change, Untrash | NotSpam | Unarchive) {
            if let Some(taken) = self.pruned.remove(&key) {
                crate::pending::put_back(&mut self.cache, taken);
            }
        } else if !out_of.is_empty() {
            let taken = crate::pending::prune(
                &mut self.cache,
                out_of,
                self.mailbox,
                &shown,
                account,
                &thread,
            );
            if !taken.is_empty() {
                // Kept for Undo, which is soon or not at all.
                if self.pruned.len() >= 256 {
                    self.pruned.clear();
                }
                self.pruned.entry(key).or_default().extend(taken);
            }
        }
    }

    /// `sync` for a thread by its id and account, listed or not.
    pub(super) fn sync_thread(
        &mut self,
        client: Arc<mail::Client>,
        account: String,
        id: String,
        change: mail::Change,
        removed: bool,
        cx: &mut Context<Self>,
    ) {
        // In every kept mailbox of its account at once; the change feed confirms it.
        self.relabel_kept(&account, &id, change);
        // Read or gone from the inbox here: its notification goes too.
        if matches!(
            change,
            mail::Change::MarkRead
                | mail::Change::Archive
                | mail::Change::Trash
                | mail::Change::Spam
        ) {
            crate::notify::withdraw(&account, &id);
        }
        // It follows what waits for the connection, so it waits too.
        if account == self.account_id {
            if self.outbox.changes.iter().any(|(queued, _)| *queued == id) {
                self.outbox.changes.push((id, change));
                self.save_outbox();
                self.went_offline(cx);
                return;
            }
            // What waits in its store is not known until that is read (`outbox_read`).
            if self.outbox_pending.is_some()
                && let Some(store) = &self.store
            {
                let read = store.read_soon::<Outbox>("outbox");
                cx.spawn(async move |this, cx| {
                    read.await.ok();
                    this.update(cx, |this, cx| {
                        if this.outbox_pending.is_some() {
                            this.start_step(client, account, id, change, removed, cx);
                        } else {
                            this.sync_thread(client, account, id, change, removed, cx);
                        }
                    })
                    .ok();
                })
                .detach();
                return;
            }
        } else if self.away_waiting.contains(&account)
            && let Some(store) = self.other_stores.get(&account).cloned()
        {
            // Queued after what waits for this thread there, if anything does. Asked on the
            // store's writer, which adds it in the same step.
            let queued = {
                let id = id.clone();
                store.update_soon("outbox", move |outbox: &mut Outbox| {
                    let waiting = outbox.changes.iter().any(|(queued, _)| *queued == id);
                    if waiting {
                        outbox.changes.push((id, change));
                    }
                    waiting
                })
            };
            self.away_queued += 1;
            cx.spawn(async move |this, cx| {
                let queued = matches!(queued.await, Ok(Ok(true)));
                this.update(cx, |this, cx| {
                    if !queued {
                        this.start_step(client, account, id, change, removed, cx);
                    }
                })
                .ok();
            })
            .detach();
            return;
        }
        self.start_step(client, account, id, change, removed, cx);
    }

    /// Makes a change to a thread with its account's connection. While a selection is
    /// acted on (`gathering`), kept to go out with the others (`start_steps`).
    fn start_step(
        &mut self,
        client: Arc<mail::Client>,
        account: String,
        id: String,
        change: mail::Change,
        removed: bool,
        cx: &mut Context<Self>,
    ) {
        if let Some(gathered) = &mut self.gathering {
            gathered.push(Gathered {
                client,
                account,
                id,
                change,
                removed,
            });
            return;
        }
        self.start_steps(
            vec![Gathered {
                client,
                account,
                id,
                change,
                removed,
            }],
            None,
            cx,
        );
    }

    /// Acts on a selection: what `f` starts with `start_step` goes out together, a batch
    /// of each account's threads at a time (`start_steps`), rather than a request each.
    pub(super) fn gather(
        &mut self,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut Self, &mut Context<Self>),
    ) {
        self.gather_after(None, cx, f);
    }

    /// `gather`, with the changes going out only once `after` is over (a move: its label
    /// first). They are in line for their threads at once, so an Undo still follows them.
    pub(super) fn gather_after(
        &mut self,
        after: Option<Over>,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut Self, &mut Context<Self>),
    ) {
        let outer = self.gathering.replace(Vec::new());
        f(self, cx);
        let gathered = std::mem::replace(&mut self.gathering, outer).unwrap_or_default();
        match &mut self.gathering {
            // Inside another gathering: that one starts them.
            Some(outer) if after.is_none() => outer.extend(gathered),
            _ => self.start_steps(gathered, after, cx),
        }
    }

    /// Makes changes with their accounts' connections: those of one account and one change
    /// together, `BATCH` at a time, in the order they were made (`Step::run_all`).
    fn start_steps(
        &mut self,
        gathered: Vec<Gathered>,
        after: Option<Over>,
        cx: &mut Context<Self>,
    ) {
        for batch in batches(gathered) {
            let first = &batch[0];
            let (client, account, change) =
                (first.client.clone(), first.account.clone(), first.change);
            if batch.iter().any(|g| g.removed) {
                self.shifted.insert(self.mailbox);
            }
            let ids: Vec<(String, bool)> =
                batch.iter().map(|g| (g.id.clone(), g.removed)).collect();
            let steps: Vec<_> = batch
                .into_iter()
                .map(|g| self.steps.start(g.account, g.id, g.change))
                .collect();
            let working = self.changing.begin();
            // In line now, behind the changes made before it (`turns.rs`), so what is made
            // after it (an Undo, which waits for it) never takes its place. What it waits
            // for (`after`) is ahead of it in line.
            let turn = self.turns.wait();
            let after = after.clone();
            cx.spawn(async move |this, cx| {
                let turn = turn.await;
                if let Some(after) = after {
                    after.await.ok();
                }
                let results = cx
                    .background_executor()
                    .spawn(async move {
                        let _working = working;
                        leaving::Step::run_all(&steps, &*client)
                    })
                    .await;
                drop(turn);
                this.update(cx, |this, cx| {
                    for ((id, removed), result) in ids.into_iter().zip(results) {
                        this.step_ended(account.clone(), id, change, removed, result, cx);
                    }
                })
                .ok();
            })
            .detach();
        }
    }

    /// A change to a thread came back from the server: settled in order, kept for the
    /// connection if it could not go out, or undone here if it was refused.
    fn step_ended(
        &mut self,
        account: String,
        id: String,
        change: mail::Change,
        removed: bool,
        result: anyhow::Result<()>,
        cx: &mut Context<Self>,
    ) {
        let settled = self.steps.settle(&account, &id);
        // A count asked for while it was on its way may not have it yet.
        if !matches!(change, mail::Change::Star | mail::Change::Unstar) {
            self.tally.touch(&account);
        }
        // Offline: keep the change in its account's queue and send it when the
        // connection is back. Asked now, not when it was made: the account shown may
        // have changed.
        let shown = account == self.account_id;
        let waiting: Vec<_> = settled
            .into_iter()
            .filter(|(_, end)| *end == End::Offline)
            .map(|(step, _)| (step.id.clone(), step.change))
            .collect();
        // An account with no store has nowhere to keep it: undone, and said.
        let mut kept = shown || self.other_stores.contains_key(&account);
        if !waiting.is_empty() {
            if shown {
                self.outbox.changes.extend(waiting);
                self.save_outbox();
                self.went_offline(cx);
            } else if self.queue_away(&account, waiting) {
                self.notice = Some(t!("app-mailbox-account-offline"));
                cx.notify();
            } else {
                kept = false;
            }
        }
        let Err(error) = result else {
            return;
        };
        if kept && error.is::<mail::Offline>() {
            return;
        }
        // Taken out of a list but no longer there at all (deleted elsewhere): it stays
        // out here too, and out of the lists kept for a return.
        if removed && mail::is_gone(&error) {
            self.forget_kept(&account, &id, cx);
            for list in self.cache.values_mut() {
                list.retain(|m| {
                    m.id.as_deref() != Some(id.as_str())
                        || m.account.as_deref().unwrap_or(&self.account_id) != account
                });
            }
            self.persist(cx);
            return;
        }
        // Refused: the kept mail goes back as it was.
        if let Some(undo) = change.inverse() {
            self.relabel_kept(&account, &id, undo);
        }
        // Put back wherever the thread is by now.
        if removed && let Some(row) = self.row_of(&id, &account) {
            self.done[row] = false;
            if let Some(position) = self.history.iter().rposition(|i| *i == row) {
                self.forget_cleared(position, cx);
            }
        }
        self.fail(error, cx);
    }

    /// "Load more" at the end of the list: the next page of the mailbox.
    /// Where each account's next page in every account's `view` starts.
    pub(super) fn set_all_pages(&mut self, view: View, pages: HashMap<String, String>) {
        if view == View::ALL_INBOXES {
            self.all_inboxes_whole = self.all_inboxes_reached && pages.is_empty();
        }
        if pages.is_empty() {
            self.next_pages.remove(&view);
            self.all_next.remove(&view);
        } else {
            // That there is a next page. The accounts' tokens are in `all_next`.
            self.next_pages.insert(view, String::new());
            self.all_next.insert(view, pages);
        }
    }

    /// The next page of every account that has one, merged into every account's mailbox.
    fn load_more_of_all(&mut self, from_top: bool, cx: &mut Context<Self>) {
        // A check here lists every account again as deep as it was when it started: a page
        // landing first would be cut away by it. This one waits, and starts as soon as the
        // check is in (its answer redraws the list, which asks again).
        if self.loading_more || self.fetching() {
            return;
        }
        let view = self.mailbox;
        let pages = self.all_next.get(&view).cloned().unwrap_or_default();
        let labels: HashMap<String, Option<String>> = self
            .every_accounts(view)
            .into_iter()
            .map(|(id, _, label)| (id, label))
            .collect();
        let asked: Vec<_> = pages
            .iter()
            .filter_map(|(id, page)| {
                Some((
                    id.clone(),
                    self.client_for(Some(id))?,
                    labels.get(id)?.clone(),
                    page.clone(),
                    self.db_of(id),
                    self.store_of(id),
                ))
            })
            .collect();
        if asked.is_empty() {
            // Theirs are accounts that are not connected.
            self.more_failed.insert(view);
            return;
        }
        self.loading_more = true;
        self.pause_fills();
        cx.notify();
        let generation = self.account_gen;
        let count = if from_top { self.mails.len() + 30 } else { 30 };
        let query = self.query.clone();
        let started = pages.clone();
        cx.spawn(async move |this, cx| {
            let executor = cx.background_executor();
            let results = futures::future::join_all(asked.into_iter().map(
                |(id, client, label, page, db, store)| {
                    let from = (!from_top).then(|| page.clone());
                    let account = id.clone();
                    let listing = within(executor, async move {
                        more_of_account(
                            &*client,
                            db.as_deref(),
                            store.as_deref(),
                            &account,
                            view.base(),
                            label.as_deref(),
                            count,
                            from.as_deref(),
                        )
                    });
                    async move { (id, page, listing.await) }
                },
            ))
            .await;
            this.update(cx, |this, cx| {
                if this.account_gen != generation {
                    return;
                }
                this.loading_more = false;
                this.tend_fills(cx);
                // Another search was run meanwhile: these are not its results.
                if this.mailbox != view || (view.base() == View::Search && this.query != query) {
                    cx.notify();
                    return;
                }
                // A check listed the mailbox again meanwhile, and its pages start elsewhere:
                // these would leave a gap. Drawing asks again from where they start now.
                if this.all_next.get(&view) != Some(&started) {
                    cx.notify();
                    return;
                }
                let mut pages = this.all_next.get(&view).cloned().unwrap_or_default();
                let mut list = this.listed();
                let before = list.len();
                // A listing made meanwhile has other pages: what is not from them is left.
                let known: HashSet<ThreadKey> = this
                    .mails
                    .iter()
                    .map(|mail| this.thread_key(mail))
                    .collect();
                let first_error = kept::more_of_every(&mut list, &known, &mut pages, results);
                if from_top && list.len() == before && !pages.is_empty() {
                    this.more_failed.insert(view); // or it would ask without end
                }
                this.set_all_pages(view, pages);
                this.install(list, cx);
                match first_error {
                    Some(error) => this.page_failed(view, error, cx),
                    None => this.page_failures = 0,
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Waits a moment with the next page: changes are still on their way.
    fn ask_again_soon(&mut self, cx: &mut Context<Self>) {
        self.loading_more = true;
        let generation = self.account_gen;
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(300))
                .await;
            this.update(cx, |this, cx| {
                if this.account_gen == generation {
                    this.loading_more = false;
                    cx.notify(); // drawing it asks again
                }
            })
            .ok();
        })
        .detach();
    }

    /// The next page is due: what is left below the list's view is less than a few of its
    /// heights. In points, so it holds at any interface zoom. Never before the list has
    /// been laid out (its height is not known yet).
    pub(super) fn near_list_end(&self) -> bool {
        let left =
            from_screen(self.list_scroll.max_offset().y) + from_screen(self.list_scroll.offset().y);
        page_due(left, from_screen(self.list_scroll.bounds().size.height))
    }

    /// Whether the list has a height yet (it is laid out once drawn).
    pub(super) fn list_laid_out(&self) -> bool {
        from_screen(self.list_scroll.bounds().size.height) > 0.
    }

    pub(super) fn load_more(&mut self, cx: &mut Context<Self>) {
        if self.loading_more || self.more().is_none() {
            return;
        }
        // From the kept mail's cursor: clearing threads moves nothing there.
        if !self.mailbox.is_every()
            && let Some(token) = self.more().cloned()
            && kept::as_kept(&token).is_some()
        {
            if !self.load_more_kept(token, cx) {
                self.more_failed.insert(self.mailbox);
            }
            return;
        }
        // With threads cleared from the list, what follows moved up, and a page token from
        // before could start past it: ask from the top, once the clearing is through, for
        // as many as are listed and a page. Rows already read cost nothing.
        let from_top = self.shifted.contains(&self.mailbox) && self.mails.len() + 30 <= 500;
        if from_top && self.writes.any() {
            self.ask_again_soon(cx);
            return;
        }
        if self.mailbox.is_every() {
            self.load_more_of_all(from_top, cx);
            return;
        }
        let count = if from_top { self.mails.len() + 30 } else { 30 };
        let (Some(client), Some(page)) = (self.connection.clone(), self.more().cloned()) else {
            return;
        };
        if self.loading_more {
            return;
        }
        self.loading_more = true;
        self.pause_fills();
        cx.notify();
        let view = self.mailbox;
        let label_id = match view {
            View::Label(index) => self.labels.get(index).map(|label| label.id.clone()),
            View::Search => Some(self.query.clone()),
            _ => None,
        };
        let generation = self.account_gen;
        let query = self.query.clone();
        let asked = page.clone();
        let interactive = view.base() == View::Search
            || self.kind_of(&self.account_id) == Some(AccountKind::Jmap);
        let store = self.store.clone();
        cx.spawn(async move |this, cx| {
            let result = within(cx.background_executor(), async move {
                let page = (!from_top).then_some(page.as_str());
                let (mut threads, next) = crate::checking::interactive_if(interactive, || {
                    client.threads_page(view, label_id.as_deref(), count, page)
                })?;
                if let Some(store) = &store {
                    crate::blocking::Screen::load(store).drop_threads(view, &mut threads);
                }
                anyhow::Ok((threads, next))
            })
            .await;
            this.update(cx, |this, cx| {
                // A different account was opened meanwhile: this answer is not for it.
                if this.account_gen != generation {
                    return;
                }
                this.loading_more = false;
                this.tend_fills(cx);
                if this.mailbox != view || (view == View::Search && this.query != query) {
                    cx.notify();
                    return;
                }
                if !page_still_next(this.next_pages.get(&view), &asked) {
                    cx.notify(); // drawing asks again, from where the next page starts now
                    return;
                }
                match result {
                    Ok((threads, next)) => {
                        this.page_failures = 0;
                        match next {
                            Some(page) => this.next_pages.insert(view, page),
                            None => this.next_pages.remove(&view),
                        };
                        let known: HashSet<String> =
                            this.mails.iter().filter_map(|m| m.id.clone()).collect();
                        let fresh: Vec<Mail> = threads
                            .into_iter()
                            .filter(|s| !known.contains(&s.id))
                            .map(|summary| Mail::listed(summary, view))
                            .collect();
                        if from_top && fresh.is_empty() && this.next_pages.contains_key(&view) {
                            this.more_failed.insert(view); // or it would ask without end
                        }
                        if from_top {
                            // Mail that came meanwhile is in it too, and belongs on top.
                            let mut list = this.listed();
                            list.extend(fresh);
                            list.sort_by_key(|mail| std::cmp::Reverse(mail.timestamp_ms));
                            this.install(list, cx);
                        } else {
                            this.done.extend(std::iter::repeat_n(false, fresh.len()));
                            this.mails.extend(fresh);
                            this.cache.insert(this.mailbox, this.listed_light());
                            this.persist(cx);
                        }
                    }
                    Err(error) => this.page_failed(view, error, cx),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Checks for mail. With the sample data, everything that was cleared arrives again.
    pub(super) fn reload(&mut self, cx: &mut Context<Self>) {
        self.reload_gen += 1;
        if !self.is_demo() {
            self.counted = None;
            self.refresh_labels(true, cx);
            self.refresh(cx);
            // One that was running quietly is what was asked for now.
            self.checks.show();
            return;
        }
        self.done.fill(false);
        self.history.clear();
        self.picked.clear();
        self.history_groups.clear();
        self.back.clear();
        self.forward.clear();
        self.selected = 0;
        self.palette = false;
        cx.notify();
    }
}

/// A thread's messages, as `load_body` found them.
enum Opened {
    /// Kept on this Mac, still current.
    Kept(Box<crate::data::Row>),
    /// From the server.
    Fetched(Vec<mail::Message>),
}

/// One account's part of every account's mailbox: its rows, where its next page starts,
/// and its count (`listing::AccountInbox`).
type EveryPart = listing::AccountInbox<Mail>;

/// A listing of every account's mailbox (`fetch_every`) while its answers come in.
/// The mailboxes a change to a thread puts it in, and the ones it takes it out of, before
/// their listings show it (`Nimbra::reflect`). Trash and Spam take it out of every mailbox
/// that does not list them, Drafts too.
fn reflected(change: mail::Change) -> (&'static [View], &'static [View]) {
    use mail::Change::*;
    const LEFT: &[View] = &[
        View::Inbox,
        View::Primary,
        View::Updates,
        View::Promotions,
        View::Social,
        View::Starred,
        View::Important,
        View::Drafts,
        View::Sent,
        View::Done,
        View::AllMail,
    ];
    match change {
        Star => (&[View::Starred], &[]),
        Unstar => (&[], &[View::Starred]),
        Archive => (&[View::Done], &[View::Inbox]),
        Unarchive => (&[View::Inbox], &[View::Done]),
        Trash => (&[View::Trash], LEFT),
        Untrash => (&[], &[View::Trash]),
        Spam => (&[View::Spam], LEFT),
        NotSpam => (&[View::Inbox], &[View::Spam]),
        MarkRead | MarkUnread => (&[], &[]),
    }
}

struct EveryListing {
    view: View,
    check: u64,
    seen: Asked,
    /// When the counts were asked for (`Tally::stamp`).
    stamp: u64,
    generation: u64,
    /// How many accounts were asked, and how many have answered.
    asked: usize,
    answered: usize,
    /// How many of them failed, and the first error.
    failed: usize,
    first_error: Option<anyhow::Error>,
    /// Whether some of it is on screen.
    listed: bool,
    /// The accounts whose rows from before stayed on screen when the first answers went
    /// in, as they had not answered yet: replaced by what they answer, kept if they fail.
    carried: HashSet<String>,
}

/// One account's part of every account's `view` from its kept mail: its change feed
/// applied, then its newest `count` kept rows (listed from the server the first time),
/// where its next page starts, and its count. Blocking (network).
fn every_kept(
    client: &mail::Client,
    db: &nimbra_core::mailstore::MailStore,
    account: &str,
    view: View,
    label_id: Option<&str>,
    count: usize,
) -> anyhow::Result<EveryPart> {
    let view = view.base();
    nimbra_core::mailstore::sync(client, db, &[])?;
    let page = nimbra_core::mailstore::page(client, db, view, label_id, None, count)?;
    let unread = listing::mailbox_count(client, view, label_id);
    let rows = page
        .rows
        .into_iter()
        .map(|row| kept::kept_mail(row, Some(account)))
        .collect();
    Ok((rows, kept::next_token(page.more, page.cursor), unread))
}

/// One account's next page in every account's `view`, from `from` (the top when `None`):
/// from its kept mail when the token is the store's, else from the server. Rows marked with
/// the account. Blocking (network).
#[allow(clippy::too_many_arguments)]
fn more_of_account(
    client: &mail::Client,
    db: Option<&nimbra_core::mailstore::MailStore>,
    store: Option<&crate::store::Store>,
    account: &str,
    view: View,
    label_id: Option<&str>,
    count: usize,
    from: Option<&str>,
) -> anyhow::Result<(Vec<Mail>, Option<String>)> {
    let kept = from.map_or(Some(None), |from| kept::as_kept(from).map(Some));
    if let (Some(db), Some(cursor)) = (db, kept)
        && nimbra_core::mailstore::stored_name(view, label_id).is_some()
    {
        let mut page = nimbra_core::mailstore::page(client, db, view, label_id, cursor, count)?;
        screened(store, view, &mut page.rows);
        let rows = page
            .rows
            .into_iter()
            .map(|row| kept::kept_mail(row, Some(account)))
            .collect();
        return Ok((rows, kept::next_token(page.more, page.cursor)));
    }
    // A cursor of kept mail that is not open any more: never sent to the server.
    if from.is_some_and(|from| kept::as_kept(from).is_some()) {
        anyhow::bail!("the kept mail is not open");
    }
    let (threads, next) = client.threads_page(view, label_id, count, from)?;
    let mut rows = threads
        .into_iter()
        .map(|summary| listing::of_account::<Mail>(summary, account))
        .collect();
    screened(store, view, &mut rows);
    Ok((rows, next))
}

/// Where notification pictures are looked up, and the sources to ask.
pub(super) type NotificationPictures = (
    std::sync::Arc<dyn super::pictures::Lookup>,
    Vec<nimbra_core::avatars::Source>,
);

/// How long new-mail notifications wait for their senders' pictures, all together. Past it
/// they show without one; a picture still on its way is kept for the list all the same.
const FACE_WAIT: std::time::Duration = std::time::Duration::from_secs(1);

/// The sender's picture for each mail to notify about, in order, or none for those not
/// found within `FACE_WAIT`. Each is looked up on a thread of its own, at once. Blocking (up
/// to `FACE_WAIT`): off the main thread.
fn faces_of(
    named: &[mail::Summary],
    pictures: Option<&NotificationPictures>,
) -> Vec<Option<Vec<u8>>> {
    let Some((lookup, sources)) = pictures else {
        return vec![None; named.len()];
    };
    let deadline = std::time::Instant::now() + FACE_WAIT;
    let waiting: Vec<_> = named
        .iter()
        .map(|mail| {
            let (sent, face) = std::sync::mpsc::sync_channel(1);
            let (lookup, sources) = (lookup.clone(), sources.clone());
            let (address, authenticity) = (mail.sender_address.clone(), mail.authenticity);
            std::thread::spawn(move || {
                let _ = sent.send(super::pictures::for_notification(
                    lookup.as_ref(),
                    &sources,
                    &address,
                    authenticity,
                ));
            });
            face
        })
        .collect();
    waiting
        .into_iter()
        .map(|face| {
            let left = deadline.saturating_duration_since(std::time::Instant::now());
            face.recv_timeout(left).ok().flatten()
        })
        .collect()
}

/// New mail to tell about (`notifying::new_mail`): the inbox's (`inbox`), and with
/// `notify_filed` the mail filed in the account's own folders (`filed`,
/// `Changes::new_unread_elsewhere`). Blocked senders' are put away wherever they came, so
/// filed mail is screened even when it does not notify (the badge may count it). Blocking
/// (network).
fn news_of(
    client: &mail::Client,
    store: Option<&nimbra_core::store::Store>,
    inbox: &[String],
    filed: Vec<String>,
    notify_filed: bool,
) -> nimbra_core::notifying::NewMail {
    let filed: Vec<String> = filed.into_iter().filter(|t| !inbox.contains(t)).collect();
    if notify_filed {
        let all = inbox.iter().cloned().chain(filed).collect();
        return nimbra_core::notifying::new_mail(client, store, all);
    }
    if let Some(store) = store
        && !filed.is_empty()
    {
        crate::blocking::screen(client, store, filed);
    }
    nimbra_core::notifying::new_mail(client, store, inbox.to_vec())
}

/// The rows of new mail that go in the lists: those `news` has of the inbox's (`inbox`),
/// never mail filed in a folder, which is not in the inbox or All inboxes.
fn arrivals(
    client: &mail::Client,
    news: &nimbra_core::notifying::NewMail,
    inbox: &[String],
) -> Vec<Mail> {
    const LISTED: usize = 20;
    let mut rows: Vec<Mail> = news
        .named
        .iter()
        .filter(|summary| inbox.contains(&summary.id))
        // A notification only needs the row. Opening the conversation (or the
        // normal prefetch policy) decides when to read its messages.
        .cloned()
        .map(Mail::from_summary)
        .collect();
    let unnamed = news
        .fresh
        .iter()
        .filter(|id| inbox.contains(id))
        .filter(|id| !news.named.iter().any(|named| &named.id == *id))
        .take(LISTED.saturating_sub(rows.len()));
    for id in unnamed {
        if let Ok(summary) = client.summary(id, false) {
            rows.push(Mail::from_summary(summary));
        }
    }
    rows
}

pub(super) fn stored(mails: &[Mail]) -> Vec<crate::data::Row> {
    mails.iter().map(|mail| mail.row.clone()).collect()
}

/// The mailbox to open first at launch, from where the window was left (`place`), when
/// that is one of `account`'s own plain mailboxes (not a label, nor every account's).
pub(super) fn first_view(place: &crate::place::Place, account: &str) -> Option<View> {
    (place.account == account)
        .then(|| place.plain_view())
        .flatten()
        .filter(|view| !view.is_every())
}

/// What the mail store is opened with (`Nimbra::open_store`, `prefetch`): the account, the
/// mailbox shown first and where its rows are kept, and the account's connection.
pub(super) struct StoreRead {
    pub(super) account: String,
    pub(super) view: View,
    pub(super) view_record: String,
    pub(super) kept_label: Option<Option<String>>,
    pub(super) window: nimbra_core::mailstore::Window,
    pub(super) client: Option<Arc<mail::Client>>,
}

/// The store, opened, and what the mailbox shown first has in it.
pub(super) struct StoreOpened {
    pub(super) view: View,
    store: Arc<crate::store::Store>,
    saved: Option<Saved>,
    mails: Option<Vec<Mail>>,
    next: Option<String>,
    db: Option<Arc<nimbra_core::mailstore::MailStore>>,
    unsent: Vec<Arc<Job>>,
    later: Vec<Scheduled>,
    snoozed: Vec<Snooze>,
    /// The open email as it was last drawn (`mail_views::FirstLook`).
    first_look: Option<crate::mail_views::FirstLook>,
    /// The counts last known (`tally::Kept`).
    tally: Option<crate::tally::Kept>,
}

impl StoreRead {
    /// Opens the store and reads the first mailbox's page. Blocking. `reading` (the
    /// keychain being read, `Nimbra::read_keychain`) ends once the store is open.
    pub(super) fn run(self, reading: Option<leaving::Working>) -> anyhow::Result<StoreOpened> {
        let StoreRead {
            account,
            view,
            view_record,
            kept_label,
            window,
            client,
        } = self;
        let opened = crate::store::Store::open(&account);
        drop(reading);
        let store = Arc::new(opened?);
        let saved: Option<Saved> = store.load("meta");
        // The mail kept on this Mac, where the mailbox lists from; else (no
        // database, or a mailbox it does not keep) its record.
        let db = Nimbra::open_db(&store, window);
        let kept = match (&db, &kept_label) {
            (Some(db), Some(label)) => db.page(view, label.as_deref(), None, listing::PAGE).ok(),
            _ => None,
        }
        .filter(|page| !page.rows.is_empty() || page.end);
        let (mut mails, next) = match kept {
            Some(page) => (
                Some(
                    page.rows
                        .into_iter()
                        .map(|row| kept::kept_mail(row, None))
                        .collect::<Vec<Mail>>(),
                ),
                kept::next_token(!page.end, page.cursor),
            ),
            None => (store.load(&view_record).map(loaded), None),
        };
        for mail in mails.iter_mut().flatten() {
            mail.refresh_time();
        }
        if let Some(mails) = &mut mails {
            screened(Some(&store), view, mails);
        }
        let later = scheduled::list(&store);
        let snoozed: Vec<Snooze> = store.load(nimbra_core::snooze::LIST).unwrap_or_default();
        if let Some(client) = &client {
            client.keep_rows_in(&store);
        }
        let unsent = client.map_or_else(Vec::new, |client| {
            if let Some(mut older) = store.load::<Outbox>("outbox")
                && !older.mail.is_empty()
            {
                older.mail.retain(|mail| {
                    !Job::queued(&account, &client, &store, mail.clone())
                        .is_ok_and(|job| job.keep())
                });
                // Only the mail: the changes may have moved on meanwhile.
                let left = older.mail;
                let moved = store.update("outbox", |outbox: &mut Outbox| outbox.mail = left);
                if moved.is_err() {
                    eprintln!("nimbra: could not move the offline queue over");
                }
            }
            Job::left_behind(&account, &client, &store)
        });
        let first_look = store
            .load::<crate::mail_views::Kept>(crate::mail_views::KEPT_LOOK)
            .and_then(crate::mail_views::Kept::read);
        let tally = store.load::<crate::tally::Kept>(crate::tally::RECORD);
        Ok(StoreOpened {
            view,
            store,
            saved,
            mails,
            next,
            db,
            unsent,
            later,
            snoozed,
            first_look,
            tally,
        })
    }
}

/// An account not shown, after a look at its change feed (`changed`: it named threads):
/// what changed brought into every mailbox its kept mail has (`db`: moved, read, deleted
/// elsewhere), and its sidebar counts of `ids`. They are counted when the feed changed, and
/// otherwise when due (`listing::counts_due`: once a session, then every
/// `listing::COUNT_EVERY`), so every account's labels have counts, not only the shown
/// one's. `None`: none were counted. Failing to bring the kept mail up to date only waits
/// for the next look. Blocking (network).
pub(super) fn catch_up_other(
    client: &mail::Client,
    db: Option<&nimbra_core::mailstore::MailStore>,
    ids: &[String],
    changed: bool,
) -> Option<crate::tally::Counts> {
    let mut counts = None;
    if changed && let Some(db) = db {
        match nimbra_core::mailstore::sync(client, db, ids) {
            Ok(synced) => counts = synced.counts,
            Err(_) => eprintln!("nimbra: could not bring an account's kept mail up to date"),
        }
    }
    if counts.is_none() && !ids.is_empty() && (changed || listing::counts_due(client, ids)) {
        counts = Some(client.counts(ids)).filter(|counts| !counts.is_empty());
    }
    counts
}

/// A list as it was kept, as rows to draw.
pub(super) fn loaded(rows: Vec<crate::data::Row>) -> Vec<Mail> {
    rows.into_iter().map(Mail::from).collect()
}

/// `mails` minus those `done`, the messages' text and HTML dropped (`without_text`) from
/// those `held` says the store has, but for the rows in `keep` (`Nimbra::listed_light`).
fn light(
    mails: &[Mail],
    done: &[bool],
    keep: &HashSet<usize>,
    held: impl Fn(&Mail) -> bool,
) -> Vec<Mail> {
    mails
        .iter()
        .enumerate()
        .zip(done)
        .filter(|(_, done)| !**done)
        .map(|((i, mail), _)| {
            let mut mail = mail.clone();
            if mail.loaded && !keep.contains(&i) && held(&mail) {
                without_text(&mut mail.row);
            }
            mail
        })
        .collect()
}

/// Whether the store has a thread's messages for `load_body` to open again, in a mailbox
/// it lists: a thread inside its window (a draft whatever its age). Never a row made up for
/// a new draft, whose messages are only in memory.
fn in_store(mail: &Mail, cutoff: Option<i64>) -> bool {
    mail.id
        .as_deref()
        .is_some_and(|id| !super::composer::made_up(id))
        && (cutoff.is_none_or(|cutoff| mail.timestamp_ms >= cutoff) || crate::data::has_draft(mail))
}

/// A thread without its messages' text and HTML, to be read again (`loaded` false). Every
/// message's headers stay, folded: what reads them from a list kept for a return (address
/// search, `vouched`, the composer's suggestions) still finds them, and it shows each
/// earlier message's line while it loads.
fn without_text(row: &mut crate::data::Row) {
    let headers: Vec<crate::data::Earlier> = row
        .earlier
        .iter()
        .map(|e| crate::data::Earlier {
            sender: e.sender.clone(),
            snippet: e.snippet.clone(),
            blocks: Vec::new(),
            expanded: false,
            header: e.header.clone(),
            html: None,
        })
        .collect();
    row.earlier = headers.into();
    row.body = Default::default();
    row.aside = Default::default();
    row.showing_aside = false;
    row.html = None;
    row.loaded = false;
}

#[cfg(test)]
mod light_tests {
    use super::*;

    /// The sample inbox with real-looking ids (`merge` goes by them), its first thread
    /// the one with earlier messages.
    fn threads() -> Vec<Mail> {
        let mut mails = crate::data::inbox();
        let with_earlier = mails
            .iter()
            .position(|m| !m.earlier.is_empty())
            .expect("a sample thread with earlier messages");
        mails.swap(0, with_earlier);
        for (i, m) in mails.iter_mut().enumerate() {
            m.id = Some(format!("t{i}"));
        }
        assert!(mails.len() >= 3 && mails.iter().all(|m| m.loaded));
        mails
    }

    #[test]
    fn a_cached_list_keeps_no_text_but_where_asked() {
        let mails = threads();
        let mut done = vec![false; mails.len()];
        done[2] = true;
        let kept = light(&mails, &done, &HashSet::from([1]), |_| true);
        assert_eq!(kept.len(), mails.len() - 1, "a thread done is left out");
        assert!(!kept[0].loaded && kept[0].html.is_none());
        assert!(kept[0].body.is_empty() && !kept[0].has_html());
        assert!(kept[0].earlier.iter().all(|e| e.blocks.is_empty()));
        assert_eq!(kept[0].subject, mails[0].subject, "the row itself stays");
        assert!(
            kept[1].loaded && kept[1].body.len() == mails[1].body.len(),
            "kept whole"
        );
        // What a message window does with its own copy (`with_content`): it comes back.
        let back = crate::data::merge(&mails[..1], vec![kept[0].clone()]).remove(0);
        assert!(back.loaded && back.html == mails[0].html);
        assert_eq!(
            back.earlier[0].blocks.len(),
            mails[0].earlier[0].blocks.len()
        );
    }

    #[test]
    fn a_cached_list_keeps_every_message_s_headers() {
        let mails = threads();
        let kept = light(&mails, &vec![false; mails.len()], &HashSet::new(), |_| true);
        let headers = |m: &Mail| -> Vec<crate::data::Header> {
            m.earlier.iter().map(|e| e.header.clone()).collect()
        };
        let addresses = |m: &Mail| -> Vec<String> {
            headers(m)
                .iter()
                .flat_map(|h| std::iter::once(&h.from).chain(&h.to).chain(&h.cc))
                .map(|p| p.address.clone())
                .collect()
        };
        // What address search and `vouched` read of a list kept for a return.
        assert!(!kept[0].loaded);
        assert_eq!(kept[0].earlier.len(), mails[0].earlier.len());
        assert!(!addresses(&kept[0]).is_empty());
        assert_eq!(addresses(&kept[0]), addresses(&mails[0]));
        assert!(
            kept[0]
                .earlier
                .iter()
                .zip(mails[0].earlier.iter())
                .all(|(k, m)| k.header.authenticity == m.header.authenticity
                    && k.sender == m.sender
                    && k.snippet == m.snippet)
        );
        assert!(
            kept[0]
                .earlier
                .iter()
                .all(|e| !e.expanded && e.html.is_none())
        );
    }

    #[test]
    fn a_draft_made_up_here_keeps_its_text() {
        let mut mails = threads();
        let id = "nimbra-draft-1";
        assert!(super::super::composer::made_up(id));
        mails[0].id = Some(id.into());
        mails[0].labels = vec!["DRAFT".into()];
        assert!(!in_store(&mails[0], None), "only in memory");
        let kept = light(&mails, &vec![false; mails.len()], &HashSet::new(), |m| {
            in_store(m, None)
        });
        assert!(kept[0].loaded && kept[0].body.len() == mails[0].body.len());
        assert!(!kept[1].loaded, "a thread the store has is still light");
    }

    #[test]
    fn a_thread_the_store_has_not_keeps_its_text() {
        let mut mails = threads();
        let cutoff = 1_000;
        mails[0].timestamp_ms = cutoff - 1; // past the window: a later page's
        mails[1].timestamp_ms = cutoff - 1;
        mails[1].labels = vec!["DRAFT".into()]; // kept whatever its age
        mails[2].timestamp_ms = cutoff;
        mails[3].id = None; // the sample data's
        assert!(!in_store(&mails[0], Some(cutoff)));
        assert!(in_store(&mails[1], Some(cutoff)));
        assert!(in_store(&mails[2], Some(cutoff)));
        assert!(in_store(&mails[0], None), "a window of everything");
        assert!(!in_store(&mails[3], None));
        let all = vec![false; mails.len()];
        let kept = light(&mails, &all, &HashSet::new(), |m| in_store(m, Some(cutoff)));
        assert!(kept[0].loaded && kept[0].html == mails[0].html);
        assert!(!kept[1].loaded && !kept[2].loaded);
        assert!(kept[3].loaded);
        // A mailbox the store does not list (Snoozed, a label not known yet): all whole.
        let kept = light(&mails, &all, &HashSet::new(), |_| false);
        assert!(kept.iter().zip(&mails).all(|(k, m)| k.loaded == m.loaded
            && k.body.len() == m.body.len()
            && k.html == m.html));
    }
}

/// The threads at the top of a list `prefetch` downloads: a thread in full is 120 units of
/// the 6,000 a minute, so not the whole screen.
const PREFETCH_AHEAD: usize = 3;

/// How many of the list's own heights before its end the next page starts loading: far
/// enough ahead that a page is there before a steady scroll reaches the end.
const LOOKAHEAD_SCREENS: f32 = 2.5;

/// Drops what an account blocks from a page of an inbox (`crate::blocking::Screen`: the Blocked
/// label and the blocked senders, from its store), so blocked mail never shows in one, not
/// even for the moment before it is moved away. Any other mailbox, or no store, is left as
/// it is. A page may come back shorter, even empty: where the next one starts is unchanged,
/// and an empty list with more to come asks for it (`next_page_coming`). Blocking (disk).
pub(super) fn screened<T: listing::Listed>(
    store: Option<&crate::store::Store>,
    view: View,
    rows: &mut Vec<T>,
) {
    if let Some(store) = store
        && inbox_like(view)
        && !rows.is_empty()
    {
        crate::blocking::Screen::load(store).drop_rows(view, rows);
    }
}

/// Whether the next page is due, with `left` points of list below its view and a view
/// `view_h` points tall. Not before the list has a height: it would always look due.
fn page_due(left: f32, view_h: f32) -> bool {
    view_h > 0. && left < view_h * LOOKAHEAD_SCREENS
}

/// Whether a page asked for from `asked` still follows the list: a check that listed the
/// mailbox again meanwhile starts its next page elsewhere (or has none), and appending this
/// one would leave a gap above it, or rows twice.
fn page_still_next(next: Option<&String>, asked: &str) -> bool {
    next.is_some_and(|next| next == asked)
}

/// Whether a mailbox's first page goes ahead of the account's other requests
/// (`quota::interactive`): a search, which someone is waiting on as they type, or a JMAP
/// mailbox's first load, its loading screen up (`first_load`: nothing listed, `Loading`).
/// A check of a mailbox already shown, even an empty one, waits its turn.
fn first_page_waited_on(view: View, jmap: bool, first_load: bool) -> bool {
    view.base() == View::Search || (jmap && first_load)
}

#[cfg(test)]
mod filed_mail_tests {
    use super::*;
    use nimbra_core::testing::Fake;

    fn ids(list: &[String]) -> Vec<&str> {
        list.iter().map(String::as_str).collect()
    }

    #[test]
    fn filed_mail_notifies_only_when_wanted_and_never_joins_the_lists() {
        let fake = Fake::new("me@example.com");
        *fake.labels.lock().unwrap() = vec![mail::Label::new("Label_1", "Work")];
        fake.add(Fake::thread("in", &["INBOX", "UNREAD"], 2));
        fake.add(Fake::thread("filed", &["Label_1", "UNREAD"], 1));
        let client: Arc<mail::Client> = fake.clone();
        let store = crate::store::Store::temp();
        let inbox = vec!["in".to_string()];
        let filed = || vec!["filed".to_string()];

        // Notify about: Inbox. The filed thread is screened but never told about.
        let news = news_of(&*client, Some(&store), &inbox, filed(), false);
        assert_eq!(ids(&news.fresh), ["in"]);
        // All folders: both are told about, but only the inbox's goes in the lists.
        let news = news_of(&*client, Some(&store), &inbox, filed(), true);
        assert_eq!(ids(&news.fresh), ["in", "filed"]);
        let rows = arrivals(&*client, &news, &inbox);
        let listed: Vec<String> = rows.iter().filter_map(|m| m.id.clone()).collect();
        assert_eq!(ids(&listed), ["in"]);
        assert!(!rows[0].loaded, "arrival only needs the summary");
    }

    #[test]
    fn a_blocked_sender_filed_in_a_folder_never_notifies() {
        let fake = Fake::new("me@example.com");
        *fake.labels.lock().unwrap() = vec![mail::Label::new("Label_1", "Work")];
        fake.add(Fake::thread("filed", &["Label_1", "UNREAD"], 1));
        let client: Arc<mail::Client> = fake.clone();
        let store = crate::store::Store::temp();
        nimbra_core::blocking::set(&store, "filed@example.com", true).unwrap();
        for notify_filed in [true, false] {
            let news = news_of(
                &*client,
                Some(&store),
                &[],
                vec!["filed".into()],
                notify_filed,
            );
            assert!(news.fresh.is_empty(), "{notify_filed}");
            assert!(news.named.is_empty());
        }
    }
}

#[cfg(test)]
mod paging_tests {
    use super::*;

    #[test]
    fn trash_and_spam_take_a_thread_out_of_drafts_as_well() {
        let (into, left) = reflected(mail::Change::Trash);
        assert_eq!(into, &[View::Trash]);
        assert!(left.contains(&View::Drafts) && left.contains(&View::Inbox));
        assert!(!left.contains(&View::Trash));
        assert!(reflected(mail::Change::Spam).1.contains(&View::Drafts));
        // Undone, it only leaves Trash: what Trash took it out of is forgotten instead.
        assert_eq!(reflected(mail::Change::Untrash).1, &[View::Trash]);
        assert!(reflected(mail::Change::MarkRead).1.is_empty());
    }

    fn row(id: &str, sender: &str) -> crate::data::Row {
        crate::data::Row {
            id: Some(id.into()),
            sender_address: sender.into(),
            labels: vec!["INBOX".into()],
            ..Default::default()
        }
    }

    #[test]
    fn an_inbox_page_comes_without_blocked_senders_threads() {
        let store = crate::store::Store::temp();
        assert!(crate::blocking::set(&store, "Spam@Ads.example", true).unwrap());
        let page = || {
            vec![
                row("a", "friend@example.com"),
                row("b", "spam@ads.example"),
                row("c", "Spam <spam@ads.example>"),
            ]
        };
        let ids = |rows: &[crate::data::Row]| {
            rows.iter().filter_map(|r| r.id.clone()).collect::<Vec<_>>()
        };
        for view in [View::Inbox, View::Primary, View::ALL_INBOXES] {
            let mut rows = page();
            screened(Some(&store), view, &mut rows);
            assert_eq!(ids(&rows), ["a"], "{view:?}");
        }
        // Every page may be all blocked: it comes back empty, and paging goes on.
        let mut rows = vec![row("b", "spam@ads.example")];
        screened(Some(&store), View::Inbox, &mut rows);
        assert!(rows.is_empty());
        // Any other mailbox keeps them, and so does a list with no store.
        let mut rows = page();
        screened(Some(&store), View::AllMail, &mut rows);
        assert_eq!(rows.len(), 3);
        let mut rows = page();
        screened(None, View::Inbox, &mut rows);
        assert_eq!(rows.len(), 3);
        // Unblocked, they are listed again.
        assert!(crate::blocking::set(&store, "spam@ads.example", false).unwrap());
        let mut rows = page();
        screened(Some(&store), View::Inbox, &mut rows);
        assert_eq!(rows.len(), 3);
    }

    #[test]
    fn the_next_page_starts_two_and_a_half_screens_before_the_end() {
        assert!(page_due(1999., 800.));
        assert!(!page_due(2000., 800.));
        assert!(page_due(0., 800.));
    }

    #[test]
    fn the_reach_grows_with_the_list() {
        assert!(!page_due(1500., 500.));
        assert!(page_due(1500., 1000.));
    }

    #[test]
    fn a_list_not_laid_out_yet_asks_for_nothing() {
        assert!(!page_due(0., 0.));
        assert!(!page_due(-10., 0.));
    }

    #[test]
    fn only_a_first_load_or_a_search_goes_ahead() {
        // A JMAP mailbox's loading screen: someone is waiting on it.
        assert!(first_page_waited_on(View::Inbox, true, true));
        // An empty JMAP mailbox checked again: in the background, like the rest.
        assert!(!first_page_waited_on(View::Inbox, true, false));
        // Other accounts' first loads keep their place, as before.
        assert!(!first_page_waited_on(View::Inbox, false, true));
        // A search always goes ahead.
        assert!(first_page_waited_on(View::Search, false, false));
        assert!(first_page_waited_on(View::Search, true, false));
    }

    #[test]
    fn a_page_lands_only_where_the_list_still_ends() {
        let next = "t2".to_string();
        assert!(page_still_next(Some(&next), "t2"));
        // Listed again meanwhile: the next page is another one, or there is none.
        assert!(!page_still_next(Some(&next), "t5"));
        assert!(!page_still_next(None, "t5"));
    }
}

#[cfg(test)]
mod opening_tests {
    use super::*;

    fn opening(shown: bool) -> Opening {
        Opening {
            view: View::Sent,
            from: View::Inbox,
            account_gen: 3,
            serial: 1,
            shown,
        }
    }

    #[test]
    fn a_quick_read_goes_to_the_mailbox_from_the_one_it_was_clicked_in() {
        assert_eq!(
            opening(false).landing(3, View::Inbox, false),
            Landing::Enter
        );
    }

    #[test]
    fn a_read_for_another_account_is_dropped() {
        assert_eq!(
            opening(false).landing(4, View::Inbox, false),
            Landing::Stale
        );
        assert_eq!(opening(true).landing(4, View::Sent, true), Landing::Stale);
    }

    #[test]
    fn a_read_is_dropped_once_another_mailbox_is_on_screen() {
        assert_eq!(
            opening(false).landing(3, View::Drafts, false),
            Landing::Stale
        );
        assert_eq!(opening(true).landing(3, View::Inbox, true), Landing::Stale);
    }

    #[test]
    fn a_slow_read_fills_the_loading_mailbox_unless_newer_mail_came_first() {
        assert_eq!(opening(true).landing(3, View::Sent, true), Landing::Fill);
        assert_eq!(opening(true).landing(3, View::Sent, false), Landing::Stale);
    }
}

#[cfg(test)]
mod first_view_tests {
    use super::*;

    fn place(account: &str, view: View) -> crate::place::Place {
        crate::place::Place {
            account: account.into(),
            view: Some(view.number()),
            label: None,
            every_label: None,
        }
    }

    #[test]
    fn a_launch_opens_straight_into_the_mailbox_it_was_left_in() {
        assert_eq!(first_view(&place("a1", View::Spam), "a1"), Some(View::Spam));
        assert_eq!(
            first_view(&place("a1", View::Inbox), "a1"),
            Some(View::Inbox)
        );
    }

    #[test]
    fn not_another_accounts_mailbox_nor_every_accounts() {
        assert_eq!(first_view(&place("a2", View::Spam), "a1"), None);
        assert_eq!(
            first_view(&place("a1", View::every(View::Inbox)), "a1"),
            None
        );
        let label = crate::place::Place {
            account: "a1".into(),
            view: None,
            label: Some("Label_1".into()),
            every_label: None,
        };
        assert_eq!(first_view(&label, "a1"), None);
    }
}

#[cfg(test)]
mod notification_tests {
    use super::*;

    fn labels(list: &[&str]) -> Vec<String> {
        list.iter().map(|l| l.to_string()).collect()
    }

    #[test]
    fn a_notification_opens_in_the_inbox_on_screen_when_that_lists_the_thread() {
        let inbox = labels(&["INBOX", "UNREAD", "CATEGORY_PERSONAL"]);
        // The shown account's thread: All inboxes, its Inbox and the split tab that takes
        // it stay; another tab or mailbox goes to its Inbox.
        assert_eq!(notification_view(View::ALL_INBOXES, "a", "a", &inbox), None);
        assert_eq!(notification_view(View::Inbox, "a", "a", &inbox), None);
        assert_eq!(notification_view(View::Primary, "a", "a", &inbox), None);
        assert_eq!(
            notification_view(View::Updates, "a", "a", &inbox),
            Some(View::Inbox)
        );
        assert_eq!(
            notification_view(View::Starred, "a", "a", &inbox),
            Some(View::Inbox)
        );
        assert_eq!(
            notification_view(View::every(View::Starred), "a", "a", &inbox),
            Some(View::Inbox)
        );
        // Another account's: All inboxes (or every account's tab that takes it) stays;
        // the shown account's Inbox or tabs do not list it.
        assert_eq!(notification_view(View::ALL_INBOXES, "a", "b", &inbox), None);
        assert_eq!(
            notification_view(View::every(View::Primary), "a", "b", &inbox),
            None
        );
        assert_eq!(
            notification_view(View::Inbox, "a", "b", &inbox),
            Some(View::ALL_INBOXES)
        );
        assert_eq!(
            notification_view(View::Primary, "a", "b", &inbox),
            Some(View::ALL_INBOXES)
        );
        // Out of the inbox already: no inbox lists it.
        assert_eq!(
            notification_view(View::ALL_INBOXES, "a", "b", &labels(&["UNREAD"])),
            Some(View::ALL_INBOXES)
        );
    }

    #[test]
    fn a_thread_asked_for_is_looked_for_in_a_few_listings() {
        let mut wanted = Wanted {
            account: "a".into(),
            id: "t".into(),
            listings: Wanted::LISTINGS,
        };
        let kept = std::iter::from_fn(|| Some(wanted.missed()))
            .take(5)
            .collect::<Vec<_>>();
        assert_eq!(kept, [true, true, false, false, false]);
        // A search result's: the first listing only.
        let mut once = Wanted {
            listings: 1,
            ..wanted.clone()
        };
        assert!(!once.missed());
    }
}

/// A change `start_step` was asked for while a selection was acted on (`gather`).
pub(super) struct Gathered {
    client: Arc<mail::Client>,
    account: String,
    id: String,
    change: mail::Change,
    removed: bool,
}

/// Changes sent together at most: enough that a selection of hundreds takes a few
/// requests, few enough that each batch answers quickly and the list moves as they land.
pub(super) const BATCH: usize = 100;

/// The gathered changes in batches for `Step::run_all`, in order: each a run of one
/// account's same change, a thread at most once, `BATCH` at most.
fn batches(gathered: Vec<Gathered>) -> Vec<Vec<Gathered>> {
    let mut batches: Vec<Vec<Gathered>> = Vec::new();
    for g in gathered {
        let joins = batches.last().is_some_and(|batch| {
            batch.len() < BATCH
                && batch[0].account == g.account
                && batch[0].change == g.change
                && !batch.iter().any(|b| b.id == g.id)
        });
        match batches.last_mut() {
            Some(batch) if joins => batch.push(g),
            _ => batches.push(vec![g]),
        }
    }
    batches
}

/// Work that other work waits for (`gather_after`): over when its sender is used or dropped.
pub(super) type Over = futures::future::Shared<futures::channel::oneshot::Receiver<()>>;

#[cfg(test)]
mod batch_tests {
    use super::*;
    use nimbra_core::testing::Fake;

    #[test]
    fn a_selection_goes_in_batches_of_one_account_and_change_each_thread_once_in_order() {
        let client: Arc<mail::Client> = Fake::new("me@example.com");
        let g = |account: &str, id: &str, change| Gathered {
            client: client.clone(),
            account: account.to_string(),
            id: id.to_string(),
            change,
            removed: true,
        };
        use mail::Change::{Archive, Unarchive};
        let mut gathered: Vec<Gathered> = (0..BATCH + 3)
            .map(|n| g("a", &format!("t{n}"), Archive))
            .collect();
        gathered.push(g("b", "t0", Archive));
        gathered.push(g("b", "t0", Unarchive));
        gathered.push(g("b", "t1", Unarchive));
        gathered.push(g("b", "t1", Unarchive));
        let order: Vec<(String, String)> = gathered
            .iter()
            .map(|g| (g.account.clone(), g.id.clone()))
            .collect();
        let batches = batches(gathered);
        let shape: Vec<(&str, usize, mail::Change)> = batches
            .iter()
            .map(|b| (b[0].account.as_str(), b.len(), b[0].change))
            .collect();
        assert_eq!(
            shape,
            [
                ("a", BATCH, Archive),
                ("a", 3, Archive),
                ("b", 1, Archive),
                ("b", 2, Unarchive),
                ("b", 1, Unarchive)
            ]
        );
        let after: Vec<(String, String)> = batches
            .iter()
            .flatten()
            .map(|g| (g.account.clone(), g.id.clone()))
            .collect();
        assert_eq!(after, order, "nothing reordered");
    }
}

#[cfg(test)]
mod other_account_tests {
    use super::*;
    use nimbra_core::mailstore::MailStore;
    use nimbra_core::testing::Fake;
    use std::sync::atomic::Ordering;

    #[test]
    fn an_account_not_shown_gets_its_labels_counted_once_a_session_and_on_changes() {
        let fake = Fake::new("me@example.com");
        fake.add(Fake::thread("a", &["INBOX", "UNREAD"], 2));
        fake.add(Fake::thread("b", &["Label_1", "UNREAD"], 1));
        let client: Arc<mail::Client> = fake.clone();
        let ids = listing::count_ids(["Label_1"]);
        // Nothing changed and nothing kept: counted all the same, the labels too.
        let counts = catch_up_other(&*client, None, &ids, false).expect("counted");
        assert_eq!(counts["Label_1"], (1, 1));
        assert_eq!(counts["INBOX"], (1, 1));
        // Counted: a quiet look asks nothing more.
        let asked = fake.counts_asked.load(Ordering::SeqCst);
        assert!(catch_up_other(&*client, None, &ids, false).is_none());
        assert_eq!(fake.counts_asked.load(Ordering::SeqCst), asked);
        // A change counts again, through its kept mail or without.
        assert!(catch_up_other(&*client, None, &ids, true).is_some());
        let db = MailStore::temp();
        assert!(catch_up_other(&*client, Some(&db), &ids, true).is_some());
        // No labels known: nothing to count.
        assert!(catch_up_other(&*client, None, &[], true).is_none());
    }
}
