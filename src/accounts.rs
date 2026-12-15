//! Accounts: signing in and out, connecting each one to its mail (Gmail with Google's
//! sign-in, IMAP and SMTP with a password or Microsoft's sign-in, or JMAP with an API
//! token: the keychain, its store, its connection), switching between them, and their
//! profile photos.

use super::*;
use crate::imap_mail::Credential;
use crate::settings::AccountRef;

// How an account with its own servers signs in, from the keychain: the engine's.
use nimbra_core::accounts::stored_credential;

/// Shown for a Microsoft account when Microsoft's sign-in is not set up on this Mac.
fn no_microsoft() -> SharedString {
    t!("accounts-no-microsoft")
}

/// A browser can finish after the account has been removed. The empty ID is
/// also a valid legacy Gmail account, so comparing account IDs alone is unsafe.
struct BrowserLogin {
    id: String,
    generation: u64,
    listed: bool,
}

impl BrowserLogin {
    fn new(app: &Nimbra) -> Self {
        Self {
            id: app.account_id.clone(),
            generation: app.account_gen,
            listed: app.account_ref(&app.account_id).is_some(),
        }
    }

    fn current(&self, shown: &str, generation: u64, listed: bool) -> bool {
        self.id == shown && self.generation == generation && (!self.listed || listed)
    }

    /// Gmail's exchange stores the token before returning. A switched-away
    /// account keeps it, but a removed one must not regain it: the token is
    /// revoked at Google, as signing out does, then forgotten, off the UI thread.
    /// Whether the sign-in that finished (`saved`: its token is in the keychain) belongs
    /// to an account removed meanwhile (`listed`: whether it is listed now), whose token must
    /// not stay.
    fn must_revoke(&self, saved: bool, listed: bool) -> bool {
        saved && self.listed && !listed
    }

    fn accept_google(&self, app: &Nimbra, saved: bool) -> bool {
        let listed = app.account_ref(&self.id).is_some();
        if self.must_revoke(saved, listed) {
            let removed = self.id.clone();
            std::thread::spawn(move || {
                gmail::revoke_refresh_token(&removed);
                gmail::forget_refresh_token(&removed);
            });
        }
        self.current(&app.account_id, app.account_gen, listed)
    }
}

impl Nimbra {
    /// Opens Google's consent page in the browser and waits for it in the background. For
    /// an account with its own servers, asks for its password again instead, and for a
    /// JMAP account its API token.
    pub(super) fn sign_in(&mut self, cx: &mut Context<Self>) {
        if self.is_microsoft(&self.account_id) {
            self.sign_in_to_microsoft_again(cx);
            return;
        }
        if matches!(
            self.kind_of(&self.account_id),
            Some(AccountKind::Imap | AccountKind::Jmap)
        ) {
            let account = self.account_id.clone();
            self.open_account_sheet(Some(account), cx);
            return;
        }
        let Some(config) = self.config.clone() else {
            return;
        };
        let login = BrowserLogin::new(self);
        let account = login.id.clone();
        let expected = self.email_of(&account);
        match gmail::SignIn::start(&config, false, expected.as_deref()) {
            Ok((pending, url)) => {
                cx.open_url(&url);
                self.status = Status::SigningIn;
                self.notice = None;
                cx.spawn(async move |this, cx| {
                    let result = cx
                        .background_executor()
                        .spawn(async move { pending.finish(&config, &account) })
                        .await;
                    this.update(cx, |this, cx| {
                        if !login.accept_google(this, result.is_ok()) {
                            return;
                        }
                        match result {
                            Ok(client) => {
                                this.connection = Some(this.signed_in_again(client));
                                this.open_store(cx);
                            }
                            // Given up on meanwhile (Use an app password, while it waited):
                            // nothing to say when Google's page times out.
                            Err(_) if this.status != Status::SigningIn => {}
                            Err(error) => {
                                this.status = Status::Failed(error_text(&error).into());
                                cx.notify();
                            }
                        }
                    })
                    .ok();
                })
                .detach();
            }
            Err(error) => self.status = Status::Failed(error_text(&error).into()),
        }
        cx.notify();
    }

    /// Sign in again for a Microsoft account whose sign-in ended: Microsoft in the browser,
    /// pointed at its address, which is the only one accepted. Nothing is saved until it
    /// comes back.
    fn sign_in_to_microsoft_again(&mut self, cx: &mut Context<Self>) {
        let Some(config) = self.microsoft.clone() else {
            self.status = Status::Failed(no_microsoft());
            cx.notify();
            return;
        };
        let login = BrowserLogin::new(self);
        let account = login.id.clone();
        let expected = self.email_of(&account);
        match crate::microsoft::SignIn::start(&config, expected.as_deref()) {
            Ok((pending, url)) => {
                cx.open_url(&url);
                self.status = Status::SigningIn;
                self.notice = None;
                cx.spawn(async move |this, cx| {
                    let result = cx
                        .background_executor()
                        .spawn(async move {
                            let (email, tokens) = pending.finish(&config)?;
                            if let Some(expected) = &expected {
                                crate::microsoft::check_same_account(expected, &email)?;
                            }
                            anyhow::Ok((email, tokens))
                        })
                        .await;
                    this.update(cx, |this, cx| {
                        // Another account was switched to meanwhile: nothing is kept.
                        if !login.current(
                            &this.account_id,
                            this.account_gen,
                            this.account_ref(&account).is_some(),
                        ) {
                            return;
                        }
                        let kept = match result {
                            Ok((email, tokens)) => this.keep_imap_account(
                                Some(account),
                                email.clone(),
                                Credential::Microsoft(Arc::new(tokens)),
                                crate::microsoft::servers(&email),
                                false,
                                cx,
                            ),
                            Err(error) => Err(error_text(&error).into()),
                        };
                        if let Err(error) = kept {
                            this.status = Status::SignedOut;
                            this.notice = Some(error);
                        }
                        cx.notify();
                    })
                    .ok();
                })
                .detach();
            }
            Err(error) => self.status = Status::Failed(error_text(&error).into()),
        }
        cx.notify();
    }

    /// The account shown is not Gmail's API: it has its own servers (IMAP and SMTP) or a
    /// JMAP server, and none of Gmail's categories or its Important.
    pub(super) fn own_servers(&self) -> bool {
        self.not_gmail(&self.account_id)
    }

    /// Which kind an account is: `None` when it is not listed (yet: a Gmail sign-in being
    /// added is listed once its address is known).
    pub(super) fn kind_of(&self, id: &str) -> Option<AccountKind> {
        self.settings
            .accounts
            .iter()
            .find(|a| a.id == id)
            .map(AccountRef::kind)
    }

    /// A JMAP account that signs in with its password, not an API token (most servers
    /// other than Fastmail).
    pub(super) fn jmap_password(&self, id: &str) -> bool {
        self.settings
            .accounts
            .iter()
            .find(|a| a.id == id)
            .and_then(|a| a.jmap.as_ref())
            .is_some_and(|server| server.uses_password())
    }

    /// The account keeps mail in folders (IMAP, Microsoft): a message is in one, so it is
    /// a folder the app names, not a label. Gmail's labels and JMAP's mailboxes can be
    /// several on a message.
    pub(super) fn has_folders(&self, id: &str) -> bool {
        matches!(
            self.kind_of(id),
            Some(AccountKind::Imap | AccountKind::Microsoft)
        )
    }

    /// The account is listed and is not Gmail's API (IMAP, Microsoft or JMAP): it connects
    /// with what the keychain holds for it, without Google's sign-in.
    pub(super) fn not_gmail(&self, id: &str) -> bool {
        self.kind_of(id)
            .is_some_and(|kind| kind != AccountKind::Gmail)
    }

    /// An account's servers, if it is not Gmail.
    pub(super) fn servers_of(&self, id: &str) -> Option<crate::servers::Servers> {
        self.settings
            .accounts
            .iter()
            .find(|a| a.id == id)
            .and_then(|a| a.servers.clone())
    }

    /// The account signs in with Microsoft (its servers are Microsoft's).
    pub(super) fn is_microsoft(&self, id: &str) -> bool {
        self.settings
            .accounts
            .iter()
            .any(|a| a.id == id && nimbra_core::accounts::is_microsoft(a))
    }

    /// What reading an account's credential needs (see `stored_credential`): Microsoft's
    /// setup for a Microsoft account. `Err` when it is one and that is not set up here.
    fn credential_setup(&self, id: &str) -> Result<Option<crate::microsoft::Config>, ()> {
        if !self.is_microsoft(id) {
            return Ok(None);
        }
        self.microsoft.clone().map(Some).ok_or(())
    }

    /// Signs in to another Gmail account in the browser, then switches to it. The account
    /// shown stays as it is until that sign-in finishes.
    pub(super) fn add_google_account(&mut self, cx: &mut Context<Self>) {
        let Some(config) = self.config.clone() else {
            self.notice = Some(t!("accounts-google-not-set-up"));
            cx.notify();
            return;
        };
        let Ok(account) = mail::new_account_id() else {
            return;
        };
        match gmail::SignIn::start(&config, false, None) {
            Ok((pending, url)) => {
                cx.open_url(&url);
                self.notice = Some(t!("accounts-sign-in-other"));
                cx.spawn(async move |this, cx| {
                    let id = account.clone();
                    let result = cx
                        .background_executor()
                        .spawn(async move { pending.finish(&config, &id) })
                        .await;
                    this.update(cx, |this, cx| match result {
                        Ok(client) => {
                            this.reset_account(account, cx);
                            // A new account: its address is known once its profile is read.
                            this.connection = Some(crate::contacts::wrap(client, ""));
                            this.open_store(cx);
                        }
                        Err(error) => {
                            this.notice =
                                Some(t!("accounts-not-added", error = error_text(&error)));
                            cx.notify();
                        }
                    })
                    .ok();
                })
                .detach();
            }
            Err(error) => self.notice = Some(error_text(&error).into()),
        }
        cx.notify();
    }

    /// Shows another of the accounts signed in on this Mac.
    pub(super) fn switch_account(&mut self, id: String, cx: &mut Context<Self>) {
        self.leave_sidebar(cx);
        let reachable = self.config.is_some() || self.not_gmail(&id);
        if !reachable || id == self.account_id || !mail::is_account_id(&id) {
            return;
        }
        self.reset_account(id, cx);
        self.connect(false, cx);
    }

    /// Connects the account shown with its saved sign-in. `sign_in` is for when there is
    /// none: whether to go on to Google, as the button that asked for it says.
    pub(super) fn connect(&mut self, sign_in: bool, cx: &mut Context<Self>) {
        let id = self.account_id.clone();
        let generation = self.account_gen;
        // Read at launch, while the window was made: in its first frame.
        if let Some(read) = prefetch::connection(&id, false) {
            self.connected(generation, &id, read, sign_in, cx);
            return;
        }
        let read: Box<dyn FnOnce() -> anyhow::Result<Option<Arc<mail::Client>>> + Send> = if self
            .not_gmail(&id)
        {
            let Some(account) = self.settings.accounts.iter().find(|a| a.id == id).cloned() else {
                return;
            };
            let Ok(microsoft) = self.credential_setup(&id) else {
                self.status = Status::Failed(no_microsoft());
                cx.notify();
                return;
            };
            Box::new(move || stored_connection(&account, microsoft.as_ref()))
        } else {
            let Some(config) = self.config.clone() else {
                return;
            };
            let (key, email) = (id.clone(), self.email_of(&id).unwrap_or_default());
            Box::new(move || {
                Ok(gmail::stored_refresh_token(&key)?.map(|token| {
                    crate::contacts::wrap(gmail::Client::new(config, token, key), &email)
                }))
            })
        };
        let prefetched = prefetch::reading(&id);
        let reading = self.read_keychain(cx);
        // Started now, not when the main thread is next free (a launch keeps it busy).
        let key = id.clone();
        let connection = cx.background_executor().spawn(async move {
            let _reading = reading;
            // Still being read from launch: that, not the keychain a second time.
            match prefetched
                .then(|| prefetch::connection(&key, true))
                .flatten()
            {
                Some(read) => read,
                None => read(),
            }
        });
        cx.spawn(async move |this, cx| {
            let connection = connection.await;
            this.update(cx, |this, cx| {
                this.connected(generation, &id, connection, sign_in, cx);
            })
            .ok();
        })
        .detach();
    }

    /// The keychain read for `connect`: signed in (the store opens), or not.
    fn connected(
        &mut self,
        generation: u64,
        id: &str,
        connection: anyhow::Result<Option<Arc<mail::Client>>>,
        sign_in: bool,
        cx: &mut Context<Self>,
    ) {
        if self.account_gen != generation || self.account_id != id || self.connection.is_some() {
            return;
        }
        match after_keychain(&connection, sign_in) {
            Keychain::Found => {
                self.connection = connection.ok().flatten();
                self.open_store(cx);
            }
            Keychain::SignIn => self.sign_in(cx),
            Keychain::SignedOut => self.status = Status::SignedOut,
            Keychain::Refused => {
                if let Err(error) = &connection {
                    eprintln!("nimbra: {error:#}");
                }
                self.status = Status::Failed(keychain_refused());
            }
        }
        cx.notify();
    }

    /// Counts a read of the keychain. One with no answer is never given up on, as macOS
    /// can be asking for the password, but after a while the screen says what is waited for.
    pub(super) fn read_keychain(&mut self, cx: &mut Context<Self>) -> leaving::Working {
        self.keychain_slow = false;
        let generation = self.account_gen;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(KEYCHAIN_WAIT).await;
            this.update(cx, |this, cx| {
                if this.account_gen == generation && this.keychain.any() {
                    this.keychain_slow = true;
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
        self.keychain.begin()
    }

    pub(super) fn waiting_for_keychain(&self) -> bool {
        self.status == Status::Loading
            && self.store.is_none()
            && self.keychain_slow
            && self.keychain.any()
    }

    /// The status screen's Try again.
    pub(super) fn try_again(&mut self, cx: &mut Context<Self>) {
        if self.connection.is_none() {
            self.status = Status::Loading;
            self.connect(true, cx);
        } else if self.store.is_none() {
            // Asks the keychain again.
            self.open_store(cx);
        } else {
            self.fetch_inbox(cx);
        }
        cx.notify();
    }

    /// Opens a connection to every signed-in account that is not shown (their sign-ins are
    /// in the keychain). Accounts already connected are left as they are.
    pub(super) fn connect_others(&mut self, cx: &mut Context<Self>) {
        let config = self.config.clone();
        let missing = to_connect(&self.settings.accounts, &self.account_id, |id| {
            self.others.contains_key(id)
        });
        if missing.is_empty() {
            return;
        }
        // Accounts with their own servers sign in with a password or Microsoft, and JMAP
        // ones with an API token; Gmail ones with Google.
        let (own, missing): (Vec<String>, Vec<String>) =
            missing.into_iter().partition(|id| self.not_gmail(id));
        // A Microsoft account without Microsoft's setup here waits until it is shown.
        let own: Vec<(AccountRef, Option<crate::microsoft::Config>)> = own
            .into_iter()
            .filter_map(|id| {
                let account = self.settings.accounts.iter().find(|a| a.id == id)?;
                Some((account.clone(), self.credential_setup(&id).ok()?))
            })
            .collect();
        if !own.is_empty() {
            cx.spawn(async move |this, cx| {
                let found = cx
                    .background_executor()
                    .spawn(async move {
                        own.into_iter()
                            .filter_map(|(account, microsoft)| {
                                let connection =
                                    stored_connection(&account, microsoft.as_ref()).ok()??;
                                Some((connection, account.id))
                            })
                            .collect::<Vec<_>>()
                    })
                    .await;
                this.update(cx, |this, cx| {
                    for (connection, id) in found {
                        if id != this.account_id
                            && !this.others.contains_key(&id)
                            && this.not_gmail(&id)
                        {
                            this.others.insert(id.clone(), connection);
                            this.open_other_store(id, cx);
                        }
                    }
                    cx.notify();
                })
                .ok();
            })
            .detach();
        }
        let Some(config) = config else {
            return;
        };
        if missing.is_empty() {
            return;
        }
        cx.spawn(async move |this, cx| {
            let found = cx
                .background_executor()
                .spawn(async move {
                    missing
                        .into_iter()
                        .filter_map(|id| Some((gmail::stored_refresh_token(&id).ok()??, id)))
                        .map(|(token, id)| (id, token))
                        .collect::<Vec<_>>()
                })
                .await;
            this.update(cx, |this, cx| {
                for (id, token) in found {
                    if id != this.account_id && this.settings.accounts.iter().any(|a| a.id == id) {
                        let client = gmail::Client::new(config.clone(), token, id.clone());
                        let email = this.email_of(&id).unwrap_or_default();
                        this.others
                            .insert(id.clone(), crate::contacts::wrap(client, &email));
                        this.open_other_store(id, cx);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Opens the store of a connected account that is not shown.
    fn open_other_store(&self, account: String, cx: &mut Context<Self>) {
        let Some(client) = self.others.get(&account).cloned() else {
            return;
        };
        let window = super::kept::window_of(&self.settings, &account);
        cx.spawn(async move |this, cx| {
            let key = account.clone();
            let opened = cx
                .background_executor()
                .spawn(async move {
                    let store = Arc::new(crate::store::Store::open_quietly(&key)?);
                    client.keep_rows_in(&store);
                    let waiting = store
                        .load::<Outbox>("outbox")
                        .is_some_and(|outbox| !outbox.changes.is_empty());
                    let snoozed: Vec<Snooze> =
                        store.load(nimbra_core::snooze::LIST).unwrap_or_default();
                    let inbox_empty = crate::store::Store::saved_empty(&key, &record(View::Inbox));
                    let db = Self::open_db(&store, window);
                    let tally = store.load::<crate::tally::Kept>(crate::tally::RECORD);
                    anyhow::Ok((store, waiting, snoozed, inbox_empty, db, tally))
                })
                .await;
            let Ok((store, waiting, snoozed, inbox_empty, db, tally)) = opened else {
                return;
            };
            this.update(cx, |this, cx| {
                // Not if it was opened or signed out meanwhile.
                if account != this.account_id && this.others.contains_key(&account) {
                    if waiting {
                        this.away_waiting.insert(account.clone());
                    }
                    this.other_stores.insert(account.clone(), store);
                    // Its counts last known, until its first check: in the sidebar, its
                    // row and the badge from launch.
                    if let Some(kept) = tally {
                        this.restore_tally(&account, kept);
                        cx.notify();
                    }
                    if let Some(db) = db {
                        this.db_opened(account.clone(), db, cx);
                    }
                    // What this app saved since, if anything, knows better.
                    this.inboxes_saved_empty
                        .entry(account.clone())
                        .or_insert(inbox_empty);
                    this.snoozed_away.insert(account.clone(), (0, snoozed));
                    this.read_snoozed_elsewhere();
                    // Snoozes kept elsewhere for this account move to its own list.
                    this.refile_snoozes();
                    this.scan_contacts(account.clone(), cx);
                    this.load_photo(account, cx);
                    // Every account's mailbox to open again may have waited for this one.
                    this.go_back_to_place(false, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// The connection for an account: the shown one, or another signed-in one.
    /// Reads the people of the account's newest sent and received mail for address
    /// suggestions, once per account and session, a page every `SCAN_PAUSE` (Gmail's
    /// quota is the user's). It carries on from where it got to before, and stops for the
    /// session at the first failure (offline: the next launch tries again), or once the
    /// account's connection is not this one any more (signed out, removed).
    pub(super) fn scan_contacts(&mut self, account: String, cx: &mut Context<Self>) {
        let Some(client) = self.client_for(Some(&account)) else {
            return;
        };
        if client.contacts().is_none() || !self.contacts_scans.insert(account.clone()) {
            return;
        }
        cx.spawn(async move |this, cx| {
            loop {
                // Also before the first page: the mailbox loading at launch goes first.
                cx.background_executor()
                    .timer(crate::contacts::SCAN_PAUSE)
                    .await;
                let same = this
                    .update(cx, |this, _| {
                        this.client_for(Some(&account)).is_some_and(|now| {
                            std::ptr::addr_eq(Arc::as_ptr(&now), Arc::as_ptr(&client))
                        })
                    })
                    .unwrap_or(false);
                if !same {
                    break;
                }
                let step = {
                    let client = client.clone();
                    cx.background_executor()
                        .spawn(async move {
                            match client.contacts() {
                                Some(contacts) => contacts.scan_step(&*client),
                                None => Ok(false),
                            }
                        })
                        .await
                };
                match step {
                    Ok(true) => {}
                    Ok(false) => break,
                    Err(error) => {
                        eprintln!("nimbra: could not read the people of past mail: {error:#}");
                        break;
                    }
                }
            }
            this.update(cx, |this, _| this.contacts_scans.remove(&account))
                .ok();
        })
        .detach();
    }

    /// A new Gmail sign-in to the account shown, as the connection to keep: it carries on
    /// with the people the one it replaces learnt (`contacts.rs`).
    fn signed_in_again(&self, client: gmail::Client) -> Arc<mail::Client> {
        match self.connection.as_ref().and_then(|c| c.contacts()) {
            Some(contacts) => crate::contacts::wrap_sharing(client, contacts.clone()),
            None => {
                crate::contacts::wrap(client, &self.email_of(&self.account_id).unwrap_or_default())
            }
        }
    }

    pub(super) fn client_for(&self, account: Option<&str>) -> Option<Arc<mail::Client>> {
        match account {
            Some(id) if id != self.account_id => self.others.get(id).cloned(),
            _ => self.connection.clone(),
        }
    }

    /// The connection for the thread in row `index` (its own account in All inboxes).
    pub(super) fn client_at(&self, index: usize) -> Option<Arc<mail::Client>> {
        let mail = self.mails.get(index)?;
        // A row made up for a new draft is not in the provider: nothing to ask it.
        // Nor is a scheduled message's row (`scheduled_view`).
        if mail
            .id
            .as_deref()
            .is_some_and(|id| super::composer::made_up(id) || super::scheduled_row(id))
        {
            return None;
        }
        self.client_for(mail.account.as_deref())
    }

    /// Clears everything that belongs to the account shown, and makes `id` the account shown.
    pub(super) fn reset_account(&mut self, id: String, cx: &mut Context<Self>) {
        self.close_menu_window(cx);
        self.close_undo(cx);
        // What is being written is saved to its account's Drafts.
        self.close_compose(cx);
        // What is still finishing in the background stays with the account it is from.
        for (_, composer) in &mut self.parked {
            let from = composer
                .account
                .take()
                .unwrap_or_else(|| self.account_id.clone());
            composer.account = (from != id).then_some(from);
        }
        // Every account's mailboxes (All inboxes, and every account's Sent, Trash…) are the
        // same whichever account is shown: they outlive a switch, so that they do not load
        // again each time. Not for an account being added (its mail is not in them), and
        // without the mail of one signed out.
        self.remember_mailbox();
        let listed = |account: &str| self.settings.accounts.iter().any(|a| a.id == account);
        let every: Vec<(View, Vec<Mail>)> = if listed(&id) {
            self.cache
                .iter()
                .filter(|(view, _)| view.is_every())
                .map(|(view, mails)| {
                    let kept = mails
                        .iter()
                        .filter(|mail| mail.account.as_deref().is_some_and(listed))
                        .cloned()
                        .collect();
                    (*view, kept)
                })
                .collect()
        } else {
            Vec::new()
        };
        let all_inboxes_whole = self.all_inboxes_whole;
        // While it was shown its count was kept in `counts`: hand that on, or the sidebar
        // and the Dock go back to the number from before it was shown.
        if listed(&self.account_id) && self.counts.contains_key("INBOX") {
            let unread = self.inbox_unread();
            self.account_unread.insert(self.account_id.clone(), unread);
        }
        // Its other counts too, for the sidebar's counts of every account's mailboxes.
        if listed(&self.account_id) && !self.counts.is_empty() {
            self.account_counts
                .insert(self.account_id.clone(), self.counts.clone());
        }
        self.account_gen += 1;
        // The account shown so far stays connected (All inboxes, new-mail checks).
        // The first account's id is "": it is an account like the others.
        if let Some(client) = self.connection.take()
            && self
                .settings
                .accounts
                .iter()
                .any(|a| a.id == self.account_id)
        {
            self.others.insert(self.account_id.clone(), client);
            if let Some(store) = self.store.take() {
                if !self.outbox.changes.is_empty() {
                    self.away_waiting.insert(self.account_id.clone());
                }
                self.other_stores.insert(self.account_id.clone(), store);
                // Its list as kept here, which is its store's (changes are handed over).
                let snoozed = std::mem::take(&mut self.snoozed);
                self.snoozed_away
                    .insert(self.account_id.clone(), (0, snoozed));
            }
        }
        self.others.remove(&id);
        self.other_stores.remove(&id);
        self.snoozed_away.remove(&id);
        self.away_waiting.remove(&id);
        let reading_queue = self.outbox_pending.take().is_some();
        self.opening = None;
        // Another account opens on its Inbox: not on where the window was at launch, which
        // would take it back to that mailbox (its Drafts, say) once its store opens.
        self.restore_place = None;
        let left = self.account_id.clone();
        self.inbox_saved_empty = crate::store::Store::saved_empty(&id, &record(View::Inbox));
        self.account_id = id.clone();
        self.settings.active = id;
        self.save_settings(cx);
        self.connection = None;
        self.store = None;
        self.status = Status::Loading;
        self.checks.forget();
        // A question that is still up for the account left is not this one's.
        self.keychain = Underway::default();
        self.keychain_slow = false;
        // What was on its way is for the other account, and its answer is dropped.
        self.prefetching = false;
        self.loading_more = false;
        self.body_failed.clear();
        self.mailbox = View::Inbox;
        self.mails.clear();
        self.done.clear();
        self.history.clear();
        self.history_groups.clear();
        self.cache.clear();
        self.counts.clear();
        self.labels.clear();
        self.synced_to.clear();
        self.scheduled.clear();
        self.sending_scheduled.clear();
        self.snoozed.clear();
        self.waking.clear();
        let unkept = std::mem::take(&mut self.outbox.changes);
        if !self.other_stores.contains_key(&left) && !unkept.is_empty() {
            self.homeless.insert(left.clone(), unkept);
        } else if reading_queue && !unkept.is_empty() {
            // Queued while its store's queue was read, so in no store yet: after that one.
            self.queue_away(&left, unkept);
        }
        self.outbox = Outbox {
            changes: self.homeless.remove(&self.account_id).unwrap_or_default(),
            ..Outbox::default()
        };
        self.offline = false;
        self.stop_retrying();
        self.picked.clear();
        // Asked about the other account's threads and labels, whose ids mean others here.
        self.confirm = None;
        self.new_label = None;
        self.next_pages.clear();
        self.forget_checked();
        self.more_failed.clear();
        self.back.clear();
        self.forward.clear();
        self.selected = 0;
        self.palette = false;
        self.removed_by.clear();
        self.moved.clear();
        self.notify_from = None;
        self.details = None;
        self.open_when_listed = None;
        self.undo_in_place = None;
        self.wake_failures.clear();
        self.search_opened = None;
        self.html_shown = None;
        self.mail_views.clear();
        // Other accounts' changes stay (every account's mailboxes still list them); label
        // mailboxes go by position, which is another account's now.
        self.pending.forget_labels();
        self.print_view = None;
        self.account = "".into();
        self.me_initials = "".into();
        for (view, mails) in every {
            if view == View::ALL_INBOXES {
                self.all_inboxes_whole = all_inboxes_whole;
            }
            self.cache.insert(view, mails);
        }
        // Left before its store had opened.
        if !self.other_stores.contains_key(&left) {
            self.open_other_store(left, cx);
        }
        self.pending_focus = Some(self.focus.clone());
        cx.notify();
    }

    /// Remembers the account shown in the account list (once its address is known). Signing
    /// in to an account that is already listed keeps the existing entry.
    pub(super) fn remember_account(&mut self, email: &str, cx: &mut Context<Self>) {
        let id = self.account_id.clone();
        if let Some(other) =
            nimbra_core::accounts::duplicate_of(&self.settings, email, &id).map(|a| a.id.clone())
        {
            // The same Google account twice: drop the new sign-in, show the existing one.
            let duplicate = id.clone();
            std::thread::spawn(move || nimbra_core::accounts::forget_secrets_and_mail(&duplicate));
            self.notice = Some(t!("accounts-already-there"));
            self.switch_account(other, cx);
            return;
        }
        match self.settings.accounts.iter_mut().find(|a| a.id == id) {
            Some(entry) if entry.email == email => return,
            Some(entry) => entry.email = email.to_string(),
            None => {
                self.settings.accounts.push(crate::settings::AccountRef {
                    nickname: String::new(),
                    color: None,
                    id: id.clone(),
                    email: email.to_string(),
                    name: String::new(),
                    servers: None,
                    oauth: None,
                    aliases: Vec::new(),
                    jmap: None,
                    ews: None,
                    own: Default::default(),
                });
                self.start_first_sync(&id, cx);
            }
        }
        self.settings.active = id;
        self.save_settings(cx);
    }

    /// An account's picture: the one shown from what is kept on this Mac first (the one the
    /// user chose, else the provider's, else the photo on the user's own card in Apple
    /// Contacts while it is on and the card lists the address, else its Gravatar while that
    /// source is on), then the provider's current one, kept for next time
    /// (`accounts::refresh_photo`, which asks Gravatar for the account's own address only
    /// when neither the provider nor the card has one and the source is on). Once per
    /// account per session, shown or not.
    pub(super) fn load_photo(&mut self, account: String, cx: &mut Context<Self>) {
        let client = self.client_for(Some(&account));
        let store = self.store_of(&account);
        if (client.is_none() && store.is_none()) || !self.photos_asked.insert(account.clone()) {
            return;
        }
        let gravatar_on = self.own_gravatar_on();
        let email = self.email_of(&account).unwrap_or_default();
        cx.spawn(async move |this, cx| {
            if let Some(store) = store.clone() {
                let email_kept = email.clone();
                let (shown, chosen) = cx
                    .background_executor()
                    .spawn(async move {
                        let card = crate::system_contacts::my_photo(&email_kept);
                        (
                            nimbra_core::accounts::shown_photo(&store, card, gravatar_on)
                                .and_then(|(_, bytes)| photo_image(bytes)),
                            nimbra_core::accounts::chosen_photo(&store).is_some(),
                        )
                    })
                    .await;
                this.update(cx, |this, cx| {
                    if !this.keeps(&account) {
                        return;
                    }
                    this.set_chosen(&account, chosen);
                    match shown {
                        Some(image) => this.photos.insert(account.clone(), image),
                        None => this.photos.remove(&account),
                    };
                    cx.notify();
                })
                .ok();
            }
            let Some(client) = client else {
                // Not connected yet: asked again once it is.
                this.update(cx, |this, _| this.photos_asked.remove(&account))
                    .ok();
                return;
            };
            let fetched = cx
                .background_executor()
                .spawn(async move {
                    // Read on this Mac, off the main thread.
                    let card = crate::system_contacts::my_photo(&email);
                    match &store {
                        Some(store) => nimbra_core::accounts::refresh_photo(
                            store,
                            &*client,
                            &email,
                            card,
                            gravatar_on,
                        ),
                        None => client.profile_photo(),
                    }
                    .map(|photo| match photo {
                        mail::Photo::Image(bytes) => (PhotoAnswer::Theirs, photo_image(bytes)),
                        mail::Photo::Unchecked(bytes) => {
                            (PhotoAnswer::Unchecked, photo_image(bytes))
                        }
                        mail::Photo::NoPhoto => (PhotoAnswer::None, None),
                        mail::Photo::NotAllowed => (PhotoAnswer::NotAllowed, None),
                    })
                })
                .await;
            this.update(cx, |this, cx| {
                // Signed out meanwhile: nothing of it stays.
                if !this.keeps(&account) {
                    return;
                }
                let (answer, image) = match fetched {
                    Ok(answered) => answered,
                    Err(error) => {
                        // Never the address or the photo's link.
                        eprintln!("nimbra: profile photo not loaded ({error})");
                        this.photos_asked.remove(&account); // asked again next time
                        return;
                    }
                };
                if let Some(image) = image {
                    this.photos.insert(account.clone(), image);
                } else if answer == PhotoAnswer::None {
                    this.photos.remove(&account);
                }
                // Whatever Settings said was coming has come.
                if this
                    .account_hint
                    .as_ref()
                    .is_some_and(|(id, _)| *id == account)
                {
                    this.account_hint = None;
                }
                this.photo_answers.insert(account, answer);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Whether the Gravatar source is on (Settings › Appearance › Profile Pictures), which
    /// also asks Gravatar for the picture of the user's own addresses.
    pub(super) fn own_gravatar_on(&self) -> bool {
        nimbra_core::avatars::enabled(&self.settings.avatar_sources)
            .contains(&nimbra_core::avatars::Source::Gravatar)
    }

    /// Notes whether the account has a picture the user chose (Settings › Accounts: the ×
    /// on a chosen picture).
    fn set_chosen(&mut self, account: &str, chosen: bool) {
        if chosen {
            self.chosen_photos.insert(account.to_string());
        } else {
            self.chosen_photos.remove(account);
        }
    }

    /// Every account's picture asked for again: the Gravatar source was turned on or off.
    pub(super) fn reload_photos(&mut self, cx: &mut Context<Self>) {
        let accounts: Vec<String> = self
            .settings
            .accounts
            .iter()
            .map(|a| a.id.clone())
            .collect();
        for account in accounts {
            self.photo_answers.remove(&account);
            self.photos_asked.remove(&account);
            // What is kept answers first (`shown_photo`), Gravatar's left out once it is off.
            self.load_photo(account, cx);
        }
        cx.notify();
    }

    /// Settings › Accounts, a click on an account's picture: the macOS open panel, for an
    /// image file.
    /// The file is read and checked off the main thread (`accounts::choose_photo`: a PNG,
    /// JPEG, GIF or WebP of at most 1 MB), kept in the account's encrypted store and never
    /// sent anywhere. What went wrong is said plainly.
    pub(super) fn choose_account_picture(&mut self, account: String, cx: &mut Context<Self>) {
        let Some(store) = self.store_of(&account) else {
            self.picture_error = Some((account, t!("accounts-picture-not-yet")));
            cx.notify();
            return;
        };
        let picked = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(t!("accounts-choose")),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let chosen = cx
                .background_executor()
                .spawn(async move {
                    read_picture(&path)
                        .and_then(|bytes| keep_picture(&store, bytes))
                        .map(photo_image)
                })
                .await;
            this.update(cx, |this, cx| {
                if !this.keeps(&account) {
                    return;
                }
                match chosen {
                    Ok(image) => {
                        this.set_chosen(&account, true);
                        if let Some(image) = image {
                            this.photos.insert(account.clone(), image);
                        }
                        // The chosen picture answers for the account now.
                        this.photo_answers.insert(account, PhotoAnswer::Theirs);
                        this.picture_error = None;
                    }
                    Err(error) => this.picture_error = Some((account, error_text(&error).into())),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Settings › Accounts › Sign in again, on a Microsoft account that signed in before
    /// Nimbra asked for its profile: Microsoft's sign-in again (in the browser, from the main
    /// window, which comes forward), after which its photo is asked for anew.
    pub(super) fn sign_in_again_for_photo(&mut self, account: String, cx: &mut Context<Self>) {
        if !self.is_microsoft(&account) {
            return;
        }
        if account != self.account_id {
            self.switch_account(account.clone(), cx);
        }
        self.photo_answers.remove(&account);
        self.photos_asked.remove(&account);
        self.account_hint = Some((account, t!("accounts-continues-in-browser")));
        crate::show_main_window(cx);
        self.sign_in_to_microsoft_again(cx);
    }

    /// Settings › Accounts › an account › Sign in again: Google's or Microsoft's sign-in
    /// (in the browser, from the main window, which comes forward, with that account shown);
    /// for an account with its own servers or a JMAP one, the form for its servers and
    /// password or its token, here in Settings.
    pub(super) fn sign_in_again(&mut self, account: String, cx: &mut Context<Self>) {
        if matches!(
            self.kind_of(&account),
            Some(AccountKind::Imap | AccountKind::Jmap)
        ) && !self.is_microsoft(&account)
        {
            self.open_token_form_in_settings(account, cx);
            return;
        }
        if account != self.account_id {
            self.switch_account(account.clone(), cx);
        }
        self.account_hint = Some((account, t!("accounts-continues-in-browser")));
        crate::show_main_window(cx);
        self.sign_in(cx);
    }

    /// Settings › Accounts, the × on a chosen picture: forgets the picture the user chose,
    /// and the provider's or Gravatar's shows again.
    pub(super) fn remove_account_picture(&mut self, account: String, cx: &mut Context<Self>) {
        let Some(store) = self.store_of(&account) else {
            return;
        };
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .spawn(async move { nimbra_core::accounts::clear_chosen_photo(&store) })
                .await;
            this.update(cx, |this, cx| {
                if !this.keeps(&account) {
                    return;
                }
                this.chosen_photos.remove(&account);
                this.picture_error = None;
                this.photo_answers.remove(&account);
                this.photos_asked.remove(&account);
                this.load_photo(account, cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Settings › Accounts › Check again.
    pub(super) fn check_photo_again(&mut self, cx: &mut Context<Self>) {
        let account = self.account_id.clone();
        self.photo_answers.remove(&account);
        self.photos_asked.remove(&account);
        self.load_photo(account, cx);
        cx.notify();
    }

    /// Forgets an account's photo, as it is signed out.
    pub(super) fn forget_photo(&mut self, account: &str) {
        self.photos.remove(account);
        self.chosen_photos.remove(account);
        self.photo_answers.remove(account);
        self.photos_asked.remove(account);
    }

    /// The address an account has, to point signing in again at and to check it by.
    pub(super) fn email_of(&self, account: &str) -> Option<String> {
        self.settings
            .accounts
            .iter()
            .find(|a| a.id == account && a.email.contains('@'))
            .map(|a| a.email.clone())
    }

    /// Settings › Accounts: signs in again to add the profile (name and photo) to this
    /// account's sign-in, then shows the photo.
    pub(super) fn allow_profile_photo(&mut self, cx: &mut Context<Self>) {
        let Some(config) = self.config.clone() else {
            return;
        };
        let login = BrowserLogin::new(self);
        let account = login.id.clone();
        let expected = self.email_of(&account);
        match gmail::SignIn::start(&config, false, expected.as_deref()) {
            Ok((pending, url)) => {
                cx.open_url(&url);
                self.notice = Some(t!("accounts-allow-profile"));
                cx.spawn(async move |this, cx| {
                    let result = cx
                        .background_executor()
                        .spawn(async move { pending.finish(&config, &account) })
                        .await;
                    this.update(cx, |this, cx| {
                        if !login.accept_google(this, result.is_ok()) {
                            return;
                        }
                        match result {
                            Ok(client) => {
                                this.connection = Some(this.signed_in_again(client));
                                this.notice = None;
                                this.check_photo_again(cx);
                            }
                            Err(error) => {
                                this.notice = Some(t!(
                                    "accounts-photo-not-added",
                                    error = error_text(&error)
                                ));
                                cx.notify();
                            }
                        }
                    })
                    .ok();
                })
                .detach();
            }
            Err(error) => self.notice = Some(error_text(&error).into()),
        }
        cx.notify();
    }

    /// Puts a new listing on screen, keeping downloaded thread contents, the open thread and
    /// threads cleared in the meantime, then saves it.
    pub(super) fn install(&mut self, fresh: Vec<Mail>, cx: &mut Context<Self>) {
        let mut fresh = fresh;
        // With what was changed here and is not listed yet (`pending`): what left this
        // mailbox elsewhere is left out, but the rows cleared here stay for Undo.
        let shown = self.account_id.clone();
        let cleared: HashSet<ThreadKey> = self
            .history
            .iter()
            .filter_map(|&i| self.mails.get(i))
            .filter_map(|m| Some((m.id.clone()?, self.account_of(m).to_string())))
            .collect();
        let key_of = |m: &Mail| -> Option<ThreadKey> {
            Some((
                m.id.clone()?,
                m.account.clone().unwrap_or_else(|| shown.clone()),
            ))
        };
        self.pending.apply(
            self.mailbox,
            &shown,
            &mut fresh,
            true,
            |m| key_of(m).is_some_and(|key| cleared.contains(&key)),
            |m| m.account.clone().unwrap_or_else(|| shown.clone()),
        );
        // Rows made up for new drafts give way to Gmail's own once it lists them.
        self.drop_made_up_listed(&mut fresh);
        // For the chips of other accounts' snoozed threads (All inboxes), and Snoozed.
        self.read_snoozed_elsewhere();
        // Snoozed lists Gmail's own snoozed threads and the ones snoozed here; Reminders,
        // only the ones here.
        if matches!(self.mailbox.base(), View::Snoozed | View::Reminders) {
            for mail in self.snoozed_rows(self.mailbox.base() == View::Reminders) {
                if !fresh.iter().any(|m| m.id.is_some() && m.id == mail.id) {
                    fresh.push(mail);
                }
            }
            fresh.sort_by_key(|m| std::cmp::Reverse(m.timestamp_ms));
        }
        if inbox_like(self.mailbox) {
            self.unsnooze_answered(&fresh);
        }
        // Everything kept by position follows its thread into the new list.
        let relisted = crate::listing::relist(
            &self.mails,
            fresh,
            &self.history,
            |m| self.thread_key(m),
            |m| m.timestamp_ms,
        );
        self.mails = crate::data::merge(&self.mails, relisted.list);
        let now = |row: usize| relisted.moved.get(row).copied().flatten();
        for &position in relisted.back.iter().rev() {
            self.forget_cleared(position, cx);
        }
        // All found: a cleared thread is never dropped from the list.
        self.history = self.history.iter().filter_map(|&row| now(row)).collect();
        self.done = vec![false; self.mails.len()];
        for i in &self.history {
            self.done[*i] = true;
        }
        // Discarded drafts stay hidden while their delete is on its way, and until the
        // listing no longer has them.
        if !self.hidden_drafts.is_empty() {
            let mut listed = std::collections::HashSet::new();
            for (i, mail) in self.mails.iter().enumerate() {
                let Some(id) = mail.id.clone() else {
                    continue;
                };
                let key = (id, self.account_of(mail).to_string());
                if self.hidden_drafts.contains_key(&key) {
                    self.done[i] = true;
                    listed.insert(key);
                }
            }
            self.hidden_drafts
                .retain(|key, deleted| !*deleted || listed.contains(key));
        }
        self.picked = self.picked.iter().filter_map(|&row| now(row)).collect();
        self.selected = now(self.selected).unwrap_or(0);
        // One picked row left is simply the open one (as when ⌘-click leaves one).
        if self.picked.len() < 2
            && let Some(only) = self.picked.pop_first()
        {
            self.selected = only;
        }
        if self.done.get(self.selected) == Some(&true) {
            self.selected = self.visible().first().copied().unwrap_or(0);
        }
        self.back.clear();
        self.forward.clear();
        if self.notice != self.must_show {
            self.notice = None;
        }
        self.loaded();
        self.cache.insert(self.mailbox, self.listed_light());
        self.count_listed();
        self.persist(cx);
        self.fill_found_rows(cx);
        self.prefetch(cx);
        let opened = self.search_opened.take();
        if let Some(mut wanted) = self.open_when_listed.take()
            && !self.open_listed(&wanted.account, &wanted.id, cx)
        {
            if self.mailbox.base() == View::Search
                && let Some(mail) = opened
                && mail.id.as_deref() == Some(wanted.id.as_str())
                && self.account_of(&mail) == wanted.account
            {
                // Not in Gmail's results (another folder, or further down): kept at the top.
                self.mails.insert(0, mail);
                self.done.insert(0, false);
                self.history.iter_mut().for_each(|row| *row += 1);
                self.picked = self.picked.iter().map(|row| row + 1).collect();
                // Opened in place, not as a step to go Back from: the history was just
                // cleared, and the row that was open may not exist (an empty listing).
                self.selected = 0;
                self.open_selected(cx);
                self.show_list(false, cx);
            } else if wanted.missed() {
                // Not listed yet (the server lags behind a notification): the next ones.
                self.open_when_listed = Some(wanted);
            }
        }
        // Counts only; never log addresses, subjects or message text.
        eprintln!(
            "nimbra: {:?} listed ({} threads, {} already in memory, {} sidebar counts)",
            self.mailbox,
            self.mails.len(),
            self.mails.iter().filter(|m| m.loaded).count(),
            self.counts.len()
        );
        // What listing it took is let go.
        crate::memory::settle();
        self.load_selected(cx);
        cx.notify();
    }

    /// Signs in again in the browser, this time also allowing permanent deletion, then
    /// deletes the threads that were waiting.
    pub(super) fn grant_full_access(&mut self, granted: Granted, cx: &mut Context<Self>) {
        let Some(config) = self.config.clone() else {
            return;
        };
        let login = BrowserLogin::new(self);
        let account = login.id.clone();
        let expected = self.email_of(&account);
        match gmail::SignIn::start(&config, true, expected.as_deref()) {
            Ok((pending, url)) => {
                cx.open_url(&url);
                self.notice = Some(t!("accounts-allow-deletion"));
                cx.spawn(async move |this, cx| {
                    let result = cx
                        .background_executor()
                        .spawn(async move { pending.finish(&config, &account) })
                        .await;
                    this.update(cx, |this, cx| {
                        if !login.accept_google(this, result.is_ok()) {
                            return;
                        }
                        match result {
                            Ok(client) => {
                                this.connection = Some(this.signed_in_again(client));
                                match granted {
                                    Granted::Delete(ids) => this.delete_forever(ids, cx),
                                    Granted::Empty(bin) => {
                                        let account = this.account_id.clone();
                                        this.empty_bin(bin, vec![account], cx)
                                    }
                                }
                            }
                            Err(error) => {
                                this.notice = Some(t!(
                                    "accounts-nothing-deleted",
                                    error = error_text(&error)
                                ));
                                cx.notify();
                            }
                        }
                    })
                    .ok();
                })
                .detach();
            }
            Err(error) => self.notice = Some(error_text(&error).into()),
        }
        cx.notify();
    }

    /// Settings › Accounts: moves an account to another place in the list (by dragging).
    /// The order is the sidebar's, All inboxes' and From's.
    pub(super) fn move_account(&mut self, id: &str, to: usize, cx: &mut Context<Self>) {
        if self.settings.move_account(id, to) {
            self.save_settings(cx);
            cx.notify();
        }
    }

    /// Settings › Accounts › Make default.
    pub(super) fn set_default_account(&mut self, id: String, cx: &mut Context<Self>) {
        if !self.settings.accounts.iter().any(|a| a.id == id) {
            return;
        }
        self.settings.default_account = Some(id.clone());
        self.save_settings(cx);
        self.load_photo(id, cx);
        cx.notify();
    }

    /// Settings › Privacy › Clear all: forgets the mail kept on this Mac for every account
    /// (the servers are untouched), the senders' pictures and what came from Apple
    /// Contacts, and loads the open mailbox again.
    pub(super) fn clear_local_mail(&mut self, cx: &mut Context<Self>) {
        let accounts: Vec<String> = self
            .settings
            .accounts
            .iter()
            .map(|a| a.id.clone())
            .collect();
        for account in &accounts {
            self.clear_kept_of(account);
        }
        self.clear_pictures(cx);
        // What Nimbra kept from Apple Contacts goes too, and the switch goes off.
        self.reset_apple_contacts(cx);
        self.mail_cleared(cx);
    }

    /// Settings › Accounts › an account › Clear: forgets the mail kept on this Mac for
    /// `account` alone. It stays signed in; the other accounts, the senders' pictures and
    /// Apple Contacts are left as they are.
    pub(super) fn clear_account_mail(&mut self, account: String, cx: &mut Context<Self>) {
        self.clear_kept_of(&account);
        if account == self.account_id {
            self.mail_cleared(cx);
        } else {
            self.notice = Some(t!("accounts-cleared"));
            cx.notify();
        }
    }

    /// Empties `account`'s record store and mail database (each through its writer, so
    /// what is read after finds them empty, and the database gives its space back) and
    /// its connection's rows. The picture the user chose is theirs, not kept mail: it is
    /// written back after the clear, in the writer's order (as
    /// `accounts::clear_kept_mail` does).
    fn clear_kept_of(&mut self, account: &str) {
        if let Some(store) = self.store_of(account) {
            let chosen = store.load::<serde_json::Value>(nimbra_core::accounts::CHOSEN_PHOTO);
            store.clear_soon();
            if let Some(chosen) = chosen {
                store.save_soon(nimbra_core::accounts::CHOSEN_PHOTO, chosen);
            }
            // Its database whether or not it is open: through its writer, or its files.
            nimbra_core::mailstore::clear(&store);
        }
        if let Some(client) = self.client_for(Some(account)) {
            client.forget_rows();
        }
    }

    /// After the shown account's kept mail is cleared: what the window holds of it goes,
    /// and the open mailbox loads again from the server.
    fn mail_cleared(&mut self, cx: &mut Context<Self>) {
        self.cache.clear();
        self.synced_to.clear();
        self.notify_from = None;
        self.forget_checked();
        self.notice = Some(t!("accounts-cleared"));
        self.fetch_inbox(cx);
        cx.notify();
    }

    /// Settings › Accounts › Remove: takes an account off this Mac. Its sign-in (Google's, the
    /// password, or Microsoft's), the mail kept for it and its key are deleted; the mail on
    /// its server is not touched. The account shown signs out as before; any other goes
    /// without switching away from what is open.
    pub(super) fn remove_account(&mut self, account: String, cx: &mut Context<Self>) {
        if account == self.account_id {
            self.sign_out(cx);
            return;
        }
        let Some(email) = self
            .settings
            .accounts
            .iter()
            .find(|a| a.id == account)
            .map(|a| a.email.clone())
        else {
            return;
        };
        // As signing out: a message on its way waits to finish first.
        if still_sending(&self.sends, &self.queue, &account) {
            self.notice = Some(t!("accounts-still-sending"));
            cx.notify();
            return;
        }
        self.abandon_sends(&account);
        let gone = account.clone();
        std::thread::spawn(move || {
            nimbra_core::accounts::sign_out(&gone);
            forget_previews(&gone);
        });
        nimbra_core::accounts::remove(&mut self.settings, &account);
        self.detach_account(&account);
        self.save_settings(cx);
        // Every account's mailboxes kept so far still have its mail.
        self.cache.retain(|view, _| !view.is_every());
        // The one open: listed again, or, with one account left, its inbox.
        if self.mailbox.is_every() {
            if self.settings.accounts.len() < 2 {
                self.select_mailbox(View::Inbox, cx);
            } else {
                self.refresh(cx);
            }
        }
        self.notice = Some(t!("accounts-removed", email = &email));
        cx.notify();
    }

    pub(super) fn detach_account(&mut self, account: &str) {
        self.forget_db(account);
        self.others.remove(account);
        self.forget_photo(account);
        self.other_stores.remove(account);
        self.snoozed_away.remove(account);
        self.scheduled_away.remove(account);
        self.away_waiting.remove(account);
        self.account_unread.remove(account);
        self.unread_elsewhere.remove(account);
        self.tallies_kept.remove(account);
        self.tally.forget(account);
        self.account_counts.remove(account);
        self.inboxes_saved_empty.remove(account);
        self.snoozed_elsewhere
            .retain(|s| s.mail.account.as_deref() != Some(account));
    }

    /// Signs out: ends a Google sign-in at Google, forgets the sign-in (Google's, the password,
    /// or Microsoft's) and removes the mail kept on this Mac and its key. Settings (signature,
    /// theme) stay.
    pub(super) fn sign_out(&mut self, cx: &mut Context<Self>) {
        let account = self.account_id.clone();
        // Signing out deletes what is kept of it: a message on its way finishes first.
        if still_sending(&self.sends, &self.queue, &account) {
            self.notice = Some(t!("accounts-still-sending"));
            cx.notify();
            return;
        }
        self.abandon_sends(&account);
        let gone = account.clone();
        std::thread::spawn(move || {
            nimbra_core::accounts::sign_out(&gone);
            forget_previews(&gone);
        });
        self.settings.accounts.retain(|a| a.id != account);
        self.forget_db(&account);
        self.others.remove(&account);
        self.forget_photo(&account);
        self.other_stores.remove(&account);
        self.snoozed_away.remove(&account);
        self.away_waiting.remove(&account);
        self.account_unread.remove(&account);
        self.unread_elsewhere.remove(&account);
        self.tallies_kept.remove(&account);
        self.account_counts.remove(&account);
        self.tally.forget(&account);
        self.inboxes_saved_empty.remove(&account);
        // Another account is signed in: show that one.
        if let Some(next) = self.settings.accounts.first().map(|a| a.id.clone()) {
            self.switch_account(next, cx);
            self.notice = Some(t!("accounts-signed-out-other"));
            return;
        }
        // No switch_account/reset_account follows the last removal. Invalidate
        // late browser and mailbox callbacks here too.
        self.account_gen += 1;
        self.settings.active = String::new();
        self.account_id = String::new();
        self.save_settings(cx);
        // The last account: what Nimbra kept from Apple Contacts goes, and the switch goes off.
        self.reset_apple_contacts(cx);
        self.connection = None;
        self.store = None;
        // An answer still on its way must not bring the removed mail back.
        self.checks.forget();
        self.offline = false;
        self.stop_retrying();
        // Whoever signs in next must not send this account's queue.
        self.outbox = Outbox::default();
        self.outbox_pending = None;
        self.next_pages.clear();
        self.forget_checked();
        self.cache.clear();
        self.mails.clear();
        self.done.clear();
        self.history.clear();
        self.picked.clear();
        self.history_groups.clear();
        self.back.clear();
        self.forward.clear();
        self.scheduled.clear();
        self.parked.clear();
        self.drop_composers(cx);
        self.selected = 0;
        self.palette = false;
        self.account = "".into();
        self.status = Status::SignedOut;
        self.notice = Some(t!("accounts-signed-out"));
        cx.notify();
    }

    /// Whether an error ends the shown account's sign-in. Other accounts' connections are in
    /// use too (All inboxes, message windows, requests from before a switch): theirs do not.
    pub(super) fn shown_signed_out(&self, error: &anyhow::Error) -> bool {
        error
            .downcast_ref::<mail::SignedOut>()
            .is_some_and(|e| e.account.is_empty() || e.account == self.account_id)
    }
}

/// Whether a message from `account` is on its way to its server: being sent, not waiting in
/// the queue for the connection. Signing out or removing it waits for that; what only waits
/// would hold it up for as long as the connection is gone.
fn still_sending(sends: &[Arc<Job>], queue: &[Arc<Job>], account: &str) -> bool {
    sends
        .iter()
        .any(|job| job.account == account && !queue.iter().any(|waiting| Arc::ptr_eq(waiting, job)))
}

/// The signed-in accounts to connect besides the one `shown` (`connect_others`): not
/// connected yet, and with an id that can name an account (keychain entries and stores
/// are named by it).
fn to_connect(
    accounts: &[AccountRef],
    shown: &str,
    connected: impl Fn(&str) -> bool,
) -> Vec<String> {
    accounts
        .iter()
        .map(|a| a.id.clone())
        .filter(|id| id != shown && !connected(id))
        .filter(|id| mail::is_account_id(id))
        .collect()
}

/// What a read of the keychain for the account shown comes to (`connected`).
#[derive(Debug, PartialEq)]
enum Keychain {
    /// Its sign-in is there: connected.
    Found,
    /// None there, and signing in was asked for.
    SignIn,
    /// None there.
    SignedOut,
    /// The keychain did not answer (or said no). Never taken as signed out: signing in over
    /// it could wipe this account, or send its mail from another.
    Refused,
}

/// What the keychain's answer `read` means, when `sign_in` asks to go on to sign in.
fn after_keychain<T>(read: &anyhow::Result<Option<T>>, sign_in: bool) -> Keychain {
    match read {
        Ok(Some(_)) => Keychain::Found,
        Ok(None) if sign_in => Keychain::SignIn,
        Ok(None) => Keychain::SignedOut,
        Err(_) => Keychain::Refused,
    }
}

/// The connection to an account that is not Gmail's, from what the keychain holds for it:
/// its password or Microsoft sign-in (`microsoft` for a Microsoft account), or its API
/// token. `None` when it holds nothing (yet, or any more). Nothing is asked of the server.
/// Blocking: macOS may ask about the keychain first.
pub(super) fn stored_connection(
    account: &AccountRef,
    microsoft: Option<&crate::microsoft::Config>,
) -> anyhow::Result<Option<Arc<mail::Client>>> {
    Ok(match account.kind() {
        AccountKind::Jmap => {
            nimbra_core::accounts::jmap_connection(account, crate::jmap::stored_token(&account.id)?)
        }
        AccountKind::Ews => nimbra_core::accounts::ews_connection(
            account,
            nimbra_core::ews::stored_password(&account.id)?,
        ),
        _ => nimbra_core::accounts::imap_connection(
            account,
            stored_credential(&account.id, microsoft)?,
        ),
    })
}

/// The file the user picked as a picture, read no further than the largest one taken
/// (`accounts::MAX_CHOSEN_PHOTO`), so a huge file is refused without being read whole.
fn read_picture(path: &std::path::Path) -> anyhow::Result<Vec<u8>> {
    use std::io::Read as _;
    let file = std::fs::File::open(path)
        .map_err(|_| anyhow::anyhow!(t!("accounts-picture-not-opened").to_string()))?;
    let mut bytes = Vec::new();
    file.take(nimbra_core::accounts::MAX_CHOSEN_PHOTO as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| anyhow::anyhow!(t!("accounts-picture-not-read").to_string()))?;
    Ok(bytes)
}

/// Keeps a picture the user chose (`accounts::choose_photo`, which checks it), giving its
/// bytes back to be shown.
fn keep_picture(store: &crate::store::Store, bytes: Vec<u8>) -> anyhow::Result<Vec<u8>> {
    nimbra_core::accounts::choose_photo(store, &bytes)?;
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn late_browser_results_cannot_restore_the_last_account() {
        for id in ["ab", ""] {
            let login = BrowserLogin {
                id: id.into(),
                generation: 7,
                listed: true,
            };
            assert!(login.current(id, 7, true));
            assert!(!login.current("", 8, false));
            assert!(!login.current(id, 7, false));
            assert!(!login.current(id, 8, true));
            assert!(!login.current("cd", 7, true));
        }
        let first = BrowserLogin {
            id: String::new(),
            generation: 7,
            listed: false,
        };
        assert!(first.current("", 7, false));
    }

    fn job(account: &str) -> Arc<Job> {
        let client = nimbra_core::testing::Fake::new("me@x.example") as Arc<mail::Client>;
        let mail = QueuedMail {
            draft_id: None,
            outgoing: mail::Outgoing::default(),
        };
        Job::new(account.into(), 1, client, None, mail).unwrap()
    }

    #[test]
    fn signing_out_waits_for_a_message_on_its_way_but_not_for_one_queued() {
        let (going, queued, other) = (job("a1"), job("a1"), job("b2"));
        let sends = [going, queued.clone(), other.clone()];
        let waiting = std::slice::from_ref(&queued);
        assert!(still_sending(&sends, waiting, "a1"));
        // Only waiting for the connection: not on its way.
        assert!(!still_sending(waiting, waiting, "a1"));
        // Another account's message holds nothing up.
        assert!(!still_sending(&[other], &[], "a1"));
        assert!(!still_sending(&[], &[], "a1"));
    }

    fn accounts(ids: &[&str]) -> Vec<AccountRef> {
        ids.iter()
            .map(|id| {
                serde_json::from_value(
                    serde_json::json!({"id": id, "email": format!("{id}@x.example")}),
                )
                .unwrap()
            })
            .collect()
    }

    #[test]
    fn the_other_accounts_not_connected_yet_are_connected() {
        let listed = accounts(&["", "a1", "b2", "c3"]);
        let connected = |id: &str| id == "b2";
        assert_eq!(to_connect(&listed, "a1", connected), ["", "c3"]);
        assert!(to_connect(&accounts(&["a1"]), "a1", |_| false).is_empty());
    }

    #[test]
    fn an_id_that_cannot_name_an_account_is_never_connected() {
        // Keychain entries and stores are named by it: one edited into the settings file
        // (a path, or too long) is left alone.
        let listed = accounts(&["a1", "../x", "0123456789abcdef0"]);
        assert_eq!(to_connect(&listed, "", |_| false), ["a1"]);
    }

    #[test]
    fn an_account_removed_while_its_browser_sign_in_ran_loses_its_token() {
        let login = |listed| BrowserLogin {
            id: "ab".into(),
            generation: 7,
            listed,
        };
        assert!(login(true).must_revoke(true, false));
        // Still there: its token stays, switched away from or not.
        assert!(!login(true).must_revoke(true, true));
        // Nothing saved: nothing to take back.
        assert!(!login(true).must_revoke(false, false));
        // A new account's first sign-in: not listed before it finished.
        assert!(!login(false).must_revoke(true, false));
    }

    #[test]
    fn a_keychain_that_does_not_answer_never_signs_the_account_out() {
        let refused: anyhow::Result<Option<()>> = Err(anyhow::anyhow!("user canceled"));
        assert_eq!(after_keychain(&refused, true), Keychain::Refused);
        assert_eq!(after_keychain(&refused, false), Keychain::Refused);
    }

    #[test]
    fn a_sign_in_found_in_the_keychain_connects_and_none_asks_for_one() {
        assert_eq!(after_keychain(&Ok(Some(())), false), Keychain::Found);
        assert_eq!(after_keychain(&Ok(Some(())), true), Keychain::Found);
        assert_eq!(after_keychain::<()>(&Ok(None), true), Keychain::SignIn);
        assert_eq!(after_keychain::<()>(&Ok(None), false), Keychain::SignedOut);
    }

    #[test]
    fn a_picked_file_is_read_no_further_than_the_largest_picture_taken() {
        let dir = std::env::temp_dir().join(format!("nimbra-picture-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let most = nimbra_core::accounts::MAX_CHOSEN_PHOTO;
        let small = dir.join("small.png");
        std::fs::write(&small, b"picture").unwrap();
        assert_eq!(read_picture(&small).unwrap(), b"picture");
        // One byte past the most is read, so the engine refuses it as too large.
        let big = dir.join("big.png");
        std::fs::write(&big, vec![0u8; most + 4096]).unwrap();
        assert_eq!(read_picture(&big).unwrap().len(), most + 1);
        // A file that is not there is said plainly.
        let error = read_picture(&dir.join("gone.png")).unwrap_err().to_string();
        assert!(
            error.starts_with("Nimbra could not open that file."),
            "{error}"
        );
        std::fs::remove_dir_all(&dir).ok();
    }
}
