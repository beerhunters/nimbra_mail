//! The app's side of `integration`: links from other apps and from mail, answers to
//! notifications, a quit put off, waking and the network coming back, the Mac's appearance
//! and display options; and what the Dock and menu bar reach while no window is in front.

use super::*;
use crate::integration::{Event, NoteAction};
use crate::settings::ThemeChoice;

actions!(
    nimbra,
    [
        DockInbox,
        DockStarred,
        DockSnoozed,
        DockDrafts,
        DockSent,
        UseSystemAppearance,
        UseLightAppearance,
        UseDarkAppearance,
        ZoomIn,
        ZoomOut,
        ActualSize,
        TextBigger,
        TextSmaller,
        TextDefault
    ]
);

/// How long the Mac waking or the network coming back settles before mail is checked.
const SETTLE: Duration = Duration::from_secs(2);

/// How long a notification's Archive or Mark as Read waits for its account to connect.
const NOTE_WAIT: Duration = Duration::from_secs(120);

/// What a flip of the shown appearance (⌘⇧L, the sidebar's button) stores: following the
/// Mac whenever that gives the same, so the same key always leads back to it.
pub(super) fn flipped(shown_dark: bool, mac_dark: bool) -> ThemeChoice {
    let dark = !shown_dark;
    if dark == mac_dark {
        ThemeChoice::System
    } else if dark {
        ThemeChoice::Dark
    } else {
        ThemeChoice::Light
    }
}

// The Dock badge's number: the engine's (both apps count the same).
use nimbra_core::notifying::badge;
use nimbra_core::settings::{BadgeCount, NotifyAbout};

thread_local! {
    /// What counting each account's own folders gave last (`log_elsewhere`), so the log says
    /// only what changed.
    static ELSEWHERE_LOGGED: std::cell::RefCell<HashMap<String, String>> =
        std::cell::RefCell::new(HashMap::new());
}

/// The theme's item in View › Appearance (the same messages the menu is built with).
pub(super) fn theme_label(choice: ThemeChoice) -> SharedString {
    match choice {
        ThemeChoice::System => t!("menu-appearance-system"),
        ThemeChoice::Light => t!("menu-appearance-light"),
        ThemeChoice::Dark => t!("menu-appearance-dark"),
    }
}

thread_local! {
    /// What `NSApp.appearance` was last set to (None: following the Mac).
    static APPLIED: std::cell::Cell<Option<Option<bool>>> = const { std::cell::Cell::new(None) };
    /// Counts wakes and network returns, so a burst of them checks once.
    static SETTLING: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// The app-wide actions: they work from the Dock and menu bar with no window in front.
pub fn install(cx: &mut App) {
    fn on_main(cx: &mut App, act: impl FnOnce(&mut Nimbra, &mut Context<Nimbra>) + 'static) {
        crate::show_main_window(cx);
        let Some(main) = crate::main_window(cx) else {
            return;
        };
        main.update(cx, |nimbra, _, cx| act(nimbra, cx)).ok();
    }
    cx.on_action(|_: &Compose, cx| {
        on_main(cx, |n, cx| n.open_compose_from(ComposeKind::New, None, cx))
    });
    cx.on_action(|_: &MenuCompose, cx| {
        on_main(cx, |n, cx| n.open_compose_from(ComposeKind::New, None, cx))
    });
    cx.on_action(|_: &DockInbox, cx| on_main(cx, |n, cx| n.go_to(View::Inbox, cx)));
    cx.on_action(|_: &DockStarred, cx| on_main(cx, |n, cx| n.go_to(View::Starred, cx)));
    cx.on_action(|_: &DockSnoozed, cx| on_main(cx, |n, cx| n.go_to(View::Snoozed, cx)));
    cx.on_action(|_: &DockDrafts, cx| on_main(cx, |n, cx| n.go_to(View::Drafts, cx)));
    cx.on_action(|_: &DockSent, cx| on_main(cx, |n, cx| n.go_to(View::Sent, cx)));
    let with_main = |cx: &mut App, act: fn(&mut Nimbra, &mut Context<Nimbra>)| {
        if let Some(main) = crate::main_window(cx) {
            main.update(cx, |nimbra, _, cx| act(nimbra, cx)).ok();
        }
    };
    cx.on_action(move |_: &ToggleTheme, cx| with_main(cx, Nimbra::toggle_theme));
    cx.on_action(move |_: &MenuToggleTheme, cx| with_main(cx, Nimbra::toggle_theme));
    cx.on_action(move |_: &ZoomIn, cx| with_main(cx, |n, cx| n.step_zoom(1, cx)));
    cx.on_action(move |_: &ZoomOut, cx| with_main(cx, |n, cx| n.step_zoom(-1, cx)));
    cx.on_action(move |_: &ActualSize, cx| with_main(cx, |n, cx| n.set_interface_zoom(100, cx)));
    cx.on_action(move |_: &TextBigger, cx| with_main(cx, |n, cx| n.step_text_size(1, cx)));
    cx.on_action(move |_: &TextSmaller, cx| with_main(cx, |n, cx| n.step_text_size(-1, cx)));
    cx.on_action(move |_: &TextDefault, cx| {
        with_main(cx, |n, cx| {
            n.set_text_size(crate::settings::TextSize::Default, cx);
            n.step_text_size(0, cx)
        })
    });
    cx.on_action(move |_: &UseSystemAppearance, cx| {
        with_main(cx, |n, cx| n.set_theme(ThemeChoice::System, cx))
    });
    cx.on_action(move |_: &UseLightAppearance, cx| {
        with_main(cx, |n, cx| n.set_theme(ThemeChoice::Light, cx))
    });
    cx.on_action(move |_: &UseDarkAppearance, cx| {
        with_main(cx, |n, cx| n.set_theme(ThemeChoice::Dark, cx))
    });
}

/// Which menu bar items would do something now. GPUI greys out an item whose action no
/// element listens for, so the main view listens only for these.
pub(super) struct MenuState {
    /// A thread is open: Print.
    pub open: bool,
    /// Reply, Reply All, Forward: they would not open a blank or second composer.
    pub answer: bool,
    /// Mark Done, in a mailbox where Done means something.
    pub done: bool,
    /// The open or picked threads: read or unread, star, trash, snooze.
    pub targets: bool,
    /// Report Spam: the targets, where it reports them (in Spam the key says Not spam).
    pub spam: bool,
    pub undo: bool,
    /// Original formatting or the reader, for a message that has both.
    pub original: bool,
}

impl Nimbra {
    pub(super) fn menu_state(&self) -> MenuState {
        // A sheet or dialog over the window: nothing under it is acted on from the menu bar
        // either.
        let modal = self.modal_open();
        // No split with no row lit: nothing is aimed at (`aimless`).
        let open = !modal && !self.aimless() && self.visible().contains(&self.selected);
        let targets = !modal && !self.palette && !self.aimless() && !self.targets().is_empty();
        MenuState {
            open,
            answer: open && !self.palette && self.compose.is_none(),
            done: targets && self.done_change().is_some(),
            targets,
            spam: targets && self.spam_change() == Some(mail::Change::Spam),
            undo: !modal && self.can_undo(),
            original: open
                && (self.original || self.mails.get(self.selected).is_some_and(|m| m.has_html())),
        }
    }

    /// Looks for a new version a minute after launch and then every few hours, while
    /// Settings allows it; one that is ready is offered in the sidebar (`update.rs`).
    pub(super) fn watch_for_updates(&mut self, cx: &mut Context<Self>) {
        if !crate::update::enabled() {
            return;
        }
        cx.spawn(async move |this, cx| {
            let mut wait = crate::update::FIRST;
            loop {
                cx.background_executor().timer(wait).await;
                wait = crate::update::EVERY;
                let Ok(allowed) = this.update(cx, |this, _| {
                    this.settings.auto_update
                        && this.update_ready.is_none()
                        && this.update_available.is_none()
                }) else {
                    break; // the window is gone
                };
                if !allowed {
                    continue;
                }
                let started = this
                    .update(cx, |this, cx| this.start_update_check(false, cx))
                    .unwrap_or(false);
                if !started {
                    continue;
                }
            }
        })
        .detach();
    }

    /// Nimbra › Check for Updates…, and the button in Settings › About: checks now, even
    /// with automatic updates off, and says what it found.
    pub(super) fn check_for_updates(&mut self, cx: &mut Context<Self>) {
        // The sample shows what a check says when there is nothing newer, after a moment
        // of checking.
        if self.is_demo() {
            self.update_progress = Some(checking());
            cx.notify();
            cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(1400))
                    .await;
                this.update(cx, |this, cx| {
                    if this.update_progress == Some(checking()) {
                        this.show_up_to_date(cx);
                    }
                })
                .ok();
            })
            .detach();
            return;
        }
        if !crate::update::enabled() {
            self.update_status = Some(t!("system-update-not-here"));
            self.notice = Some(t!("system-update-not-here-notice"));
            cx.notify();
            return;
        }
        if let Some(version) = self.update_ready.clone() {
            self.show_update_ready(&version, cx);
            return;
        }
        if let Some(version) = self.update_available.clone() {
            self.show_update_available(&version, cx);
            return;
        }
        self.start_update_check(true, cx);
    }

    /// Linux: the card's, the sidebar's or Settings' Update. The system installs the newer
    /// version (asking for the password itself), and then it opens with a restart.
    pub(super) fn install_update(&mut self, cx: &mut Context<Self>) {
        let Some(version) = self.update_available.clone() else {
            return;
        };
        self.run_update(true, Job::Install, cx, move |reporter| {
            crate::update::install(&version, reporter)
                .map(|()| crate::update::Found::Ready(version))
        });
    }

    /// Checks for a new version in the background. `told`: the person asked, so the
    /// answer is shown whatever it is (the timer only speaks up when one is ready).
    /// Returns whether a check started.
    fn start_update_check(&mut self, told: bool, cx: &mut Context<Self>) -> bool {
        self.run_update(told, Job::Check, cx, crate::update::check)
    }

    /// Runs `job` off the main thread (a check, or Linux's install), showing how far it has
    /// got, and then what it found. `told`: the person asked, so the answer is shown whatever
    /// it is. Returns whether it started.
    fn run_update(
        &mut self,
        told: bool,
        kind: Job,
        cx: &mut Context<Self>,
        job: impl FnOnce(&crate::update::Reporter) -> anyhow::Result<crate::update::Found>
        + Send
        + 'static,
    ) -> bool {
        if self.update_checking {
            return false;
        }
        self.update_checking = true;
        self.update_status = Some(match kind {
            Job::Check => t!("system-update-checking"),
            Job::Install => t!("system-update-installing"),
        });
        // Asked for: the card says so at once, and turns into the download, or the answer.
        if told {
            self.update_progress = Some(checking());
        }
        cx.notify();
        let reporter = crate::update::Reporter::default();
        // How far a download has got, read a few times a second while the check runs.
        let polled = reporter.clone();
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(120))
                    .await;
                let now = polled.lock().ok().and_then(|p| p.clone());
                let checking = this.update(cx, |this, cx| {
                    // Nothing downloading yet: the card keeps saying it is checking.
                    if this.update_checking && now.is_some() && this.update_progress != now {
                        this.update_progress = now;
                        cx.notify();
                    }
                    this.update_checking
                });
                if !matches!(checking, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
        cx.spawn(async move |this, cx| {
            let found = cx
                .background_executor()
                .spawn(async move { job(&reporter) })
                .await;
            this.update(cx, |this, cx| {
                this.update_checking = false;
                this.update_progress = None;
                match found {
                    Ok(crate::update::Found::Ready(version)) => {
                        this.update_available = None;
                        // Count only; never more than the version.
                        eprintln!("nimbra: update {version} ready");
                        this.update_status = Some(t!("system-update-ready", version = &version));
                        // Said where the download was shown, in the same card, with its
                        // Restart button.
                        this.show_update_ready(&version, cx);
                        this.update_ready = Some(version);
                    }
                    Ok(crate::update::Found::Available(version)) => {
                        eprintln!("nimbra: update {version} available");
                        this.update_status =
                            Some(t!("system-update-available", version = &version));
                        this.show_update_available(&version, cx);
                        this.update_available = Some(version);
                    }
                    Ok(crate::update::Found::Current) => {
                        this.update_status = Some(t!("system-update-current"));
                        // Said in the card an update shows in, as asked for.
                        if told {
                            this.show_up_to_date(cx);
                        }
                    }
                    // Offline, or a download that was not right: tried again later.
                    Err(error) => {
                        eprintln!("nimbra: no update: {error:#}");
                        let (status, notice) = match kind {
                            Job::Check => (
                                t!("system-update-check-failed"),
                                t!(
                                    "system-update-check-failed-notice",
                                    error = error.to_string()
                                ),
                            ),
                            Job::Install => (
                                t!("system-update-install-failed"),
                                t!(
                                    "system-update-install-failed-notice",
                                    error = error.to_string()
                                ),
                            ),
                        };
                        this.update_status = Some(status);
                        if told {
                            this.notice = Some(notice);
                        }
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        true
    }

    /// A new version offers its release notes in the sidebar, at every launch until they
    /// are opened or dismissed (only then is it marked as seen). Only builds that update
    /// themselves keep track, so other builds never do.
    pub(super) fn greet_new_version(&mut self, cx: &mut Context<Self>) {
        if !crate::update::enabled() {
            return;
        }
        let current = env!("CARGO_PKG_VERSION");
        if self.settings.last_version == current {
            return;
        }
        let used_before = !self.settings.accounts.is_empty();
        if crate::update::first_run_after_update(&self.settings.last_version, current, used_before)
        {
            self.just_updated = Some(current.to_string());
        } else {
            // A new install: nothing to tell, and nothing to tell later either.
            self.settings.last_version = current.to_string();
            self.save_settings(cx);
        }
    }

    /// The sidebar's link to what is new: opens the release notes and goes for good.
    pub(super) fn read_release_notes(&mut self, cx: &mut Context<Self>) {
        if let Some(version) = self.just_updated.take() {
            cx.open_url(&crate::update::release_notes(&version));
            self.release_notes_seen(version, cx);
        }
    }

    /// The sidebar's link to what is new, dismissed unread: gone for good too.
    pub(super) fn dismiss_release_notes(&mut self, cx: &mut Context<Self>) {
        if let Some(version) = self.just_updated.take() {
            self.release_notes_seen(version, cx);
        }
    }

    /// Marks `version` as seen, so the sidebar stops offering its release notes.
    fn release_notes_seen(&mut self, version: String, cx: &mut Context<Self>) {
        self.settings.last_version = version;
        self.save_settings(cx);
        cx.notify();
    }

    /// The sidebar's Restart: quits, and the new version opens in this one's place.
    pub(super) fn restart_to_update(&mut self, cx: &mut Context<Self>) {
        if self.update_ready.is_none() {
            return;
        }
        self.restart_for_update = true;
        cx.quit();
    }

    /// Reads what macOS says, for as long as the app runs.
    pub(super) fn watch_system(&mut self, cx: &mut Context<Self>) {
        // Quitting is decided inside AppKit's own call, so it is kept current here; and the
        // badge follows every change, whichever window is shown or none.
        cx.observe_self(|this, cx| {
            crate::quitting::set_would_lose(this.would_lose(cx));
            this.update_badge();
            if !this.pending_notes.is_empty() {
                this.retry_notifications(cx);
            }
        })
        .detach();
        crate::notify::refresh_settings();
        self.update_badge();
        self.apply_theme(cx);
        let Some(mut events) = crate::integration::take_events() else {
            return;
        };
        cx.spawn(async move |this, cx| {
            while let Some(event) = events.next().await {
                let shows = match &event {
                    Event::OpenUrls(_) | Event::QuitPutOff => true,
                    Event::Tray(clicked) => matches!(
                        clicked,
                        crate::tray::Clicked::Open
                            | crate::tray::Clicked::Compose
                            | crate::tray::Clicked::Calendar
                    ),
                    Event::Mailto { window, .. } => this
                        .read_with(cx, |this, cx| this.message_window_of(*window, cx).is_none())
                        .unwrap_or(true),
                    Event::Notification { action, .. } => *action == NoteAction::Open,
                    _ => false,
                };
                // The window may be hidden (⌘W): brought back before it is acted in.
                if shows {
                    cx.update(crate::show_main_window);
                }
                if this
                    .update(cx, |this, cx| this.on_system_event(event, cx))
                    .is_err()
                {
                    break; // the window is gone
                }
            }
        })
        .detach();
    }

    fn on_system_event(&mut self, event: Event, cx: &mut Context<Self>) {
        match event {
            Event::Tray(crate::tray::Clicked::Open) => {}
            Event::Tray(crate::tray::Clicked::Compose) => {
                self.open_compose(ComposeKind::New, cx);
            }
            Event::Tray(crate::tray::Clicked::Calendar) => {
                if !self.calendar_open {
                    self.open_calendar(cx);
                }
            }
            Event::Tray(crate::tray::Clicked::Check) => self.refresh(cx),
            // As Ctrl+Q: what has to be finished first still is (`finish_before_quit`).
            Event::Tray(crate::tray::Clicked::Quit) => cx.quit(),
            Event::OpenUrls(urls) => {
                // One composer at a time: the first link is the one opened.
                if let Some(link) = urls.into_iter().find(|url| crate::mailto::is_mailto(url)) {
                    self.open_mailto(&link, None, None, cx);
                }
            }
            Event::Mailto {
                link,
                account,
                window,
            } => {
                // Written in the message window it was clicked in, if it was.
                let hosted = self.message_window_of(window, cx);
                // Unsaid, it is that window's account, or the open message's.
                let account = account
                    .or_else(|| hosted.as_ref().map(|(_, account)| account.clone()))
                    .or_else(|| {
                        let open = self.mails.get(self.selected)?;
                        Some(self.account_of(open).to_string())
                    });
                self.open_mailto(&link, account, hosted.map(|(host, _)| host), cx)
            }
            Event::Notification {
                account,
                thread,
                action,
            } => self.answer_notification(account, thread, action, cx),
            Event::QuitPutOff => {
                self.tell(t!("system-quit-would-lose"));
                cx.notify();
            }
            Event::Woke | Event::Online => self.check_when_settled(cx),
            Event::DisplayOptions => cx.refresh_windows(),
            Event::Appearance => self.apply_theme(cx),
            // Settings says when macOS has turned these off.
            Event::BadgeSetting => {
                self.update_badge();
                cx.notify();
            }
            Event::McpAccounts(answer) => {
                let linked = crate::mcp::linked(&self.settings, |id| self.client_for(Some(id)));
                let _ = answer.send(linked);
            }
            Event::McpPair { client, answer } => {
                // One question at a time: while another sheet is up, this one waits its
                // turn (the assistant waits too, up to its limit).
                if self.confirm.is_some() {
                    cx.spawn(async move |_, cx| {
                        cx.background_executor()
                            .timer(std::time::Duration::from_secs(1))
                            .await;
                        if !answer.is_canceled() {
                            crate::integration::post(Event::McpPair { client, answer });
                        }
                    })
                    .detach();
                    return;
                }
                self.confirm = Some(Ask::AllowAssistant(client, Answer::new(answer)));
                // Nimbra may be in the background (the helper starts it that way), or
                // Settings in front of the window the sheet is in.
                cx.activate(true);
                cx.defer(crate::show_main_window);
                cx.notify();
            }
            Event::McpSend(asked) => self.ask_to_send_for_assistant(*asked, cx),
            Event::McpConnected { client, on } => {
                if on {
                    self.assistants_connected.push(client);
                } else if let Some(at) = self.assistants_connected.iter().position(|c| *c == client)
                {
                    self.assistants_connected.remove(at);
                }
                cx.notify();
            }
        }
    }

    /// The open message window `window` is, and its account.
    fn message_window_of(
        &self,
        window: Option<gpui::AnyWindowHandle>,
        cx: &App,
    ) -> Option<(gpui::AnyWindowHandle, String)> {
        let window = window?;
        let handle = self
            .message_windows
            .iter()
            .find(|handle| gpui::AnyWindowHandle::from(**handle) == window)?;
        let account = handle.read(cx).ok()?.account().to_string();
        Some((window, account))
    }

    /// A `mailto:` link: a new message, filled in as it asks, never sent by itself. From
    /// mail, it is written from the account the mail is in, in the window it was clicked in
    /// (`host`; `None` is the main window); from elsewhere, the default.
    pub(super) fn open_mailto(
        &mut self,
        link: &str,
        account: Option<String>,
        host: Option<gpui::AnyWindowHandle>,
        cx: &mut Context<Self>,
    ) {
        // In the composer of the window it is written in (`desk.rs`).
        self.on_desk(host, cx, |this, cx| {
            this.open_mailto_here(link, account, host, cx)
        });
    }

    fn open_mailto_here(
        &mut self,
        link: &str,
        account: Option<String>,
        host: Option<gpui::AnyWindowHandle>,
        cx: &mut Context<Self>,
    ) {
        let Some(mail) = crate::mailto::parse(link) else {
            self.notice = Some(t!("system-mailto-invalid"));
            cx.notify();
            return;
        };
        // Never into a message that is being written: it would gain the link's recipients.
        if self.compose.is_some() || self.palette {
            self.notice = Some(t!("system-mailto-busy"));
            cx.notify();
            return;
        }
        if host.is_none() {
            self.leave_sidebar(cx);
        }
        self.open_compose_from(ComposeKind::New, None, cx);
        if let Some(composer) = &mut self.compose
            && host.is_some()
        {
            // Floating over the message, as a reply there is.
            composer.position = None;
            self.compose_host = host;
            self.compose_detached = false;
        }
        let account = account.filter(|a| self.client_for(Some(a)).is_some());
        let editor_focus = self.editor_focus.clone();
        // From the account the link was for (the address it starts new mail from): with
        // that address's signature.
        let from = account.as_ref().map(|a| self.new_message_from(a));
        let signature = account
            .as_ref()
            .map(|a| self.default_signature_for(a, from.clone().flatten().as_ref()));
        let Some(composer) = &mut self.compose else {
            return;
        };
        if account.is_some() {
            composer.account = account;
        }
        if let Some(from) = from {
            composer.from = from;
        }
        if let Some(signature) = signature {
            composer.signature = signature;
            composer.show_signature = true;
        }
        for (field, input, addresses) in [
            (Field::To, &composer.to, &mail.to),
            (Field::Cc, &composer.cc, &mail.cc),
            (Field::Bcc, &composer.bcc, &mail.bcc),
        ] {
            if addresses.is_empty() {
                continue;
            }
            let text = addresses.join(", ");
            input.update(cx, |input, cx| input.set(text, usize::MAX, cx));
            let _ = field;
        }
        for field in [Field::To, Field::Cc, Field::Bcc] {
            composer.chipify(field, true, cx);
        }
        // A Bcc is never hidden: the user sees everyone the message goes to.
        composer.show_cc = !mail.cc.is_empty() || !mail.bcc.is_empty();
        let subject = mail.subject.clone();
        composer
            .subject
            .update(cx, |input, cx| input.set(subject, usize::MAX, cx));
        if !mail.body.is_empty() {
            if composer.rich {
                // Above the empty line that `open_compose_from` put there.
                let rest = composer.load.take().unwrap_or_default();
                composer.load = Some(format!("{}{rest}", crate::editor::text_to_html(&mail.body)));
            } else if let Some(line) = composer.lines.first() {
                let text = mail.body.replace('\n', " ");
                line.update(cx, |input, cx| input.set(text, usize::MAX, cx));
            }
        }
        // Where the user goes on: the first thing the link left empty.
        if !mail.to.is_empty() {
            self.pending_focus = Some(if mail.subject.is_empty() {
                composer.subject.read(cx).focus_handle(cx)
            } else if composer.rich {
                composer.focus_body = true;
                editor_focus
            } else {
                composer.lines[0].read(cx).focus_handle(cx)
            });
        }
        cx.notify();
    }

    /// Archive or Mark as Read from a notification does what the same action does in the
    /// app, to the thread and account the notification is about; a click opens it.
    fn answer_notification(
        &mut self,
        account: Option<String>,
        thread: String,
        action: NoteAction,
        cx: &mut Context<Self>,
    ) {
        let account = account.unwrap_or_else(|| self.account_id.clone());
        let change = match action {
            NoteAction::Open => {
                self.open_thread(format!("acct:{account}:{thread}"), cx);
                return;
            }
            NoteAction::Archive => mail::Change::Archive,
            NoteAction::MarkRead => mail::Change::MarkRead,
            NoteAction::Trash => mail::Change::Trash,
        };
        if thread == "more" {
            return;
        }
        if let Some(row) = self
            .row_of(&thread, &account)
            .filter(|row| !self.done[*row] && self.visible().contains(row))
        {
            match change {
                mail::Change::Archive if self.done_change() == Some(mail::Change::Archive) => {
                    self.done_thread(row, cx);
                    return;
                }
                mail::Change::MarkRead => {
                    self.set_unread(row, false, cx);
                    crate::notify::withdraw(&account, &thread);
                    return;
                }
                _ => {}
            }
        }
        // Not in the open list: changed in Gmail all the same, through its account.
        let Some(client) = self.client_for(Some(&account)) else {
            // Not connected yet, as when the banner opened Nimbra: done once it is.
            self.pending_notes
                .push((std::time::Instant::now(), account, thread, action));
            // A last look once the wait is over, in case nothing else changes meanwhile.
            cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(NOTE_WAIT + Duration::from_secs(1))
                    .await;
                this.update(cx, |_, cx| cx.notify()).ok();
            })
            .detach();
            return;
        };
        self.sync_thread(client, account, thread, change, false, cx);
    }

    /// Carries out the notification answers whose account has connected since. One that
    /// waited too long is dropped, and the user told.
    fn retry_notifications(&mut self, cx: &mut Context<Self>) {
        for (since, account, thread, action) in std::mem::take(&mut self.pending_notes) {
            if self.client_for(Some(&account)).is_some() {
                self.answer_notification(Some(account), thread, action, cx);
            } else if since.elapsed() < NOTE_WAIT {
                self.pending_notes.push((since, account, thread, action));
            } else {
                self.notice = Some(match action {
                    NoteAction::MarkRead => t!("system-notification-mark-read-failed"),
                    NoteAction::Trash => t!("system-notification-trash-failed"),
                    _ => t!("system-notification-archive-failed"),
                });
                cx.notify();
            }
        }
    }

    /// The Mac woke or the network came back: once that has settled, mail is checked and
    /// anything waiting for the connection is sent, instead of at the next pause's end.
    fn check_when_settled(&mut self, cx: &mut Context<Self>) {
        let turn = SETTLING.with(|n| {
            n.set(n.get() + 1);
            n.get()
        });
        cx.spawn(async move |_, cx| {
            cx.background_executor().timer(SETTLE).await;
            if SETTLING.with(|n| n.get()) == turn {
                crate::integration::end_pauses();
            }
        })
        .detach();
    }

    /// Unread threads in the shown account's inbox, for the Dock and the sidebar. While the
    /// whole inbox is on screen (open, and no further page), it is counted from the list,
    /// so an inbox that shows nothing unread never has a count: the server's own number can
    /// lag behind what was just read or archived, and IMAP's counts messages, not threads.
    pub(super) fn inbox_unread(&self) -> u32 {
        let listed_whole = self.mailbox == View::Inbox
            && self.query.is_empty()
            && self.status == Status::Ready
            && self.paged.contains(&View::Inbox)
            && !self.next_pages.contains_key(&View::Inbox);
        if listed_whole {
            let unread = self
                .visible()
                .into_iter()
                .filter(|&i| self.mails[i].unread)
                .count();
            return u32::try_from(unread).unwrap_or(u32::MAX);
        }
        self.counts.get("INBOX").map_or(0, |(unread, _)| *unread)
    }

    /// The Dock icon's number: unread conversations in every signed-in account's inbox, and
    /// with Count: All folders in their own folders and labels too.
    pub(super) fn update_badge(&mut self) {
        let count = if self.settings.dock_badge && crate::notify::badges_allowed() {
            let shown = self.connection.is_some().then(|| self.inbox_unread());
            badge(
                self.settings.badge_count,
                &self.account_id,
                shown,
                &self.account_unread,
                &self.unread_elsewhere,
                |id| self.others.contains_key(id),
            )
        } else {
            0
        };
        if self.badge != Some(count) {
            crate::system::set_badge(count);
            self.badge = Some(count);
        }
    }

    /// Whether the badge counts every folder now, so each account's unread outside its
    /// inbox is kept (`unread_elsewhere`).
    pub(super) fn wants_elsewhere(&self) -> bool {
        self.settings.dock_badge && self.settings.badge_count == BadgeCount::AllFolders
    }

    /// Whether new mail filed in the user's own folders notifies (Notify about: All folders).
    pub(super) fn notifies_filed(&self) -> bool {
        self.settings.notifications && self.settings.notify_about == NotifyAbout::AllFolders
    }

    /// Whether new mail filed in the user's own folders is screened for blocked senders:
    /// when it notifies, or when the badge counts it.
    pub(super) fn screens_filed(&self) -> bool {
        self.notifies_filed() || self.wants_elsewhere()
    }

    /// Asks `account` (every connected one with `None`) for its unread outside the inbox,
    /// in the background, while the badge counts every folder. A number asked for before a
    /// change made here is dropped, as the inbox's is (`Tally::fresh`): the next check asks
    /// again.
    pub(super) fn count_elsewhere(&mut self, account: Option<&str>, cx: &mut Context<Self>) {
        if !self.wants_elsewhere() {
            return;
        }
        let shown = self
            .connection
            .clone()
            .map(|client| (self.account_id.clone(), client));
        let clients: Vec<(String, Arc<mail::Client>)> = shown
            .into_iter()
            .chain(self.others.iter().map(|(id, c)| (id.clone(), c.clone())))
            .filter(|(id, _)| account.is_none_or(|only| only == id))
            .collect();
        let stamp = self.tally.stamp();
        for (id, client) in clients {
            cx.spawn(async move |this, cx| {
                let counted = cx
                    .background_executor()
                    .spawn(async move { nimbra_core::mail::Provider::unread_elsewhere(&*client) })
                    .await;
                this.update(cx, |this, cx| {
                    this.log_elsewhere(&id, &counted);
                    // Offline or refused: the last number stays until the next check.
                    let Ok(unread) = counted else {
                        return;
                    };
                    if this.wants_elsewhere() && this.tally.fresh(&id, stamp) {
                        this.unread_elsewhere.insert(id.clone(), unread);
                        this.keep_tally(&id);
                        cx.notify();
                    }
                })
                .ok();
            })
            .detach();
        }
    }

    /// Says in the log what counting `account`'s own folders gave, when it is not what it
    /// gave last time: a number, or why there is none. By the account's place in Settings ›
    /// Accounts, as Diagnostics lists them, never its address.
    fn log_elsewhere(&self, account: &str, counted: &anyhow::Result<u32>) {
        let said = match counted {
            Ok(unread) => format!("{unread} unread"),
            Err(error) => format!("not counted ({error:#})"),
        };
        let changed = ELSEWHERE_LOGGED.with(|logged| {
            logged
                .borrow_mut()
                .insert(account.to_string(), said.clone())
                != Some(said.clone())
        });
        if changed {
            let place = self
                .settings
                .accounts
                .iter()
                .position(|a| a.id == account)
                .map_or_else(|| "?".to_string(), |i| (i + 1).to_string());
            eprintln!("nimbra: account {place}'s own folders: {said}");
        }
    }

    /// Badge app icon or its Count changed in Settings: every account is counted at once,
    /// or what was counted is let go.
    pub(super) fn badge_changed(&mut self, cx: &mut Context<Self>) {
        if self.wants_elsewhere() {
            self.count_elsewhere(None, cx);
        } else {
            self.unread_elsewhere.clear();
        }
        self.update_badge();
    }

    /// Light, Dark, or following the Mac; remembered.
    /// Settings › Appearance › Interface size, ⌥⌘+, ⌥⌘- and ⌥⌘0: draws every window at
    /// `percent` (kept to a step, see `Settings::zoom`).
    pub(super) fn set_interface_zoom(&mut self, percent: u16, cx: &mut Context<Self>) {
        self.settings.interface_zoom = percent;
        crate::ui::set_zoom_to_fit(self.settings.zoom(), cx);
        grow_to_fit_zoom(cx);
        // Menus and toasts are their own windows, sized for the zoom they opened at.
        self.close_menu_window(cx);
        self.save_settings(cx);
        cx.refresh_windows();
        cx.notify();
    }

    /// Settings › General › Language: speaks `language` (None: the system's) in every
    /// window and the menu bar from now on; remembered.
    pub(super) fn set_language(&mut self, language: Option<String>, cx: &mut Context<Self>) {
        self.settings.language = language;
        crate::i18n::set(crate::i18n::resolve(self.settings.language.as_deref()));
        // Menus and toasts are their own windows, drawn in the language they opened in.
        self.close_menu_window(cx);
        crate::apply_shortcuts(cx);
        crate::notify::set_buttons();
        self.save_settings(cx);
        cx.refresh_windows();
        cx.notify();
    }

    /// The main window moved to another screen: draws at the size picked, or the largest
    /// below it that fits there.
    pub(super) fn refit_zoom(&mut self, cx: &mut Context<Self>) {
        let was = crate::ui::zoom();
        crate::ui::set_zoom_to_fit(self.settings.zoom(), cx);
        if crate::ui::zoom() != was {
            grow_to_fit_zoom(cx);
            self.close_menu_window(cx);
            cx.refresh_windows();
            cx.notify();
        }
    }

    /// ⌥⌘+ and ⌥⌘-: the next interface size up or down that fits the screen, stopping at
    /// either end.
    pub(super) fn step_zoom(&mut self, by: isize, cx: &mut Context<Self>) {
        let steps = crate::ui::sizes_that_fit(crate::ui::main_screen_room(cx));
        let now = (crate::ui::zoom() * 100.).round() as u16;
        let at = steps.iter().position(|s| *s == now).unwrap_or(1) as isize;
        let to = (at + by).clamp(0, steps.len() as isize - 1) as usize;
        self.set_interface_zoom(steps[to], cx);
    }

    pub(super) fn set_theme(&mut self, choice: ThemeChoice, cx: &mut Context<Self>) {
        self.settings.theme = choice;
        self.save_settings(cx);
        self.apply_theme(cx);
    }

    pub(super) fn set_theme_colors(
        &mut self,
        colors: crate::theme::Colors,
        cx: &mut Context<Self>,
    ) {
        // Custom the first time starts from the colours shown until then.
        if colors == crate::theme::Colors::Custom && self.settings.custom_colors.is_none() {
            self.set_custom_colors(crate::theme::custom_from(self.settings.theme_colors));
        }
        self.settings.theme_colors = colors;
        self.save_settings(cx);
        crate::theme::set_colors(colors);
        cx.refresh_windows();
    }

    fn set_custom_colors(&mut self, custom: crate::settings::CustomColors) {
        crate::theme::set_custom(Some(custom.clone()));
        self.settings.custom_colors = Some(custom);
    }

    /// One of the custom colours (`theme::CUSTOM_ROLES`, in order) of the light or dark
    /// theme, as `0xRRGGBB`.
    pub(super) fn set_custom_color(
        &mut self,
        dark: bool,
        role: usize,
        hex: u32,
        cx: &mut Context<Self>,
    ) {
        let mut custom = self
            .settings
            .custom_colors
            .clone()
            .unwrap_or_else(|| crate::theme::custom_from(crate::theme::Colors::Nimbra));
        let side = if dark {
            &mut custom.dark
        } else {
            &mut custom.light
        };
        let slot = [
            &mut side.background,
            &mut side.text,
            &mut side.sidebar,
            &mut side.sidebar_text,
            &mut side.accent,
            &mut side.gradient_end,
            &mut side.alert,
            &mut side.star,
            &mut side.done,
        ]
        .into_iter()
        .nth(role);
        let Some(slot) = slot else { return };
        *slot = format!("#{hex:06x}");
        self.set_custom_colors(custom);
        self.save_settings(cx);
        cx.refresh_windows();
    }

    /// The custom sidebar's label icons all in its plain colour, or each in its own.
    pub(super) fn set_custom_icons_plain(
        &mut self,
        dark: bool,
        plain: bool,
        cx: &mut Context<Self>,
    ) {
        let mut custom = self
            .settings
            .custom_colors
            .clone()
            .unwrap_or_else(|| crate::theme::custom_from(crate::theme::Colors::Nimbra));
        if dark {
            custom.dark.sidebar_icons_plain = plain;
        } else {
            custom.light.sidebar_icons_plain = plain;
        }
        self.set_custom_colors(custom);
        self.save_settings(cx);
        cx.refresh_windows();
    }

    /// Custom colours copied from a preset, light and dark.
    pub(super) fn start_custom_from(
        &mut self,
        preset: crate::theme::Colors,
        cx: &mut Context<Self>,
    ) {
        self.set_custom_colors(crate::theme::custom_from(preset));
        self.save_settings(cx);
        cx.refresh_windows();
    }

    /// Makes every window, and AppKit's own panels and window buttons, follow the choice.
    pub(super) fn apply_theme(&mut self, cx: &mut Context<Self>) {
        let forced = match self.settings.theme {
            // NIMBRA_THEME (screenshots and test copies) wins over what is saved.
            _ if std::env::var_os("NIMBRA_THEME").is_some() => {
                Some(std::env::var("NIMBRA_THEME").as_deref() != Ok("light"))
            }
            ThemeChoice::Light => Some(false),
            ThemeChoice::Dark => Some(true),
            ThemeChoice::System => None,
        };
        if APPLIED.with(|applied| applied.replace(Some(forced))) != Some(forced) {
            crate::integration::set_app_appearance(forced);
        }
        // GPUI reads the Mac's appearance from NSApp, and Linux's from the desktop's
        // settings portal; on Windows it is not dependable, and System keeps the theme the
        // app started with.
        let mac_dark = if cfg!(any(target_os = "macos", target_os = "linux")) {
            matches!(
                cx.window_appearance(),
                gpui::WindowAppearance::Dark | gpui::WindowAppearance::VibrantDark
            )
        } else {
            self.dark
        };
        self.dark = forced.unwrap_or(mac_dark);
        crate::theme::set_dark(self.dark);
        crate::integration::set_menu_check(
            &[t!("menu-view").as_ref(), t!("menu-appearance").as_ref()],
            &theme_label(self.settings.theme),
        );
        cx.notify();
    }
}

impl Nimbra {
    /// NIMBRA_SCREEN=update-download: the progress of a pretend download, then its notice.
    pub(super) fn pretend_update_download(&mut self, cx: &mut Context<Self>) {
        use crate::update::{Progress, Stage};
        const TOTAL: u64 = 24 * 1024 * 1024;
        cx.spawn(async move |this, cx| {
            let set = |progress: Option<Progress>,
                       this: &gpui::WeakEntity<Nimbra>,
                       cx: &mut gpui::AsyncApp| {
                this.update(cx, |this, cx| {
                    this.update_progress = progress;
                    cx.notify();
                })
                .is_ok()
            };
            cx.background_executor().timer(Duration::from_secs(1)).await;
            for step in 0..=60u64 {
                let stage = Stage::Downloading {
                    done: TOTAL * step / 60,
                    total: Some(TOTAL),
                };
                let progress = Progress {
                    version: "0.1.4".into(),
                    stage,
                };
                if !set(Some(progress), &this, cx) {
                    return;
                }
                cx.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
            }
            let verifying = Progress {
                version: "0.1.4".into(),
                stage: Stage::Verifying,
            };
            set(Some(verifying), &this, cx);
            cx.background_executor().timer(Duration::from_secs(2)).await;
            this.update(cx, |this, cx| {
                this.show_update_ready("0.1.4", cx);
                this.update_ready = Some("0.1.4".into());
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// The update's card says `version` is ready, with its Restart button, for as long as a
    /// notice would stay; the sidebar keeps offering the restart after that.
    pub(super) fn show_update_ready(&mut self, version: &str, cx: &mut Context<Self>) {
        let ready = crate::update::Progress {
            version: version.to_string(),
            stage: crate::update::Stage::Ready,
        };
        let seconds = (4. + update_notice(version).chars().count() as f32 / 25.).min(20.);
        self.show_update_card(ready, seconds, cx);
    }

    /// Linux: "Nimbra 0.1.28 is available", with its Update button, in the update's card.
    pub(super) fn show_update_available(&mut self, version: &str, cx: &mut Context<Self>) {
        let available = crate::update::Progress {
            version: version.to_string(),
            stage: crate::update::Stage::Available,
        };
        let seconds = (4. + available_notice(version).chars().count() as f32 / 25.).min(20.);
        self.show_update_card(available, seconds, cx);
    }

    /// "Already up to date", in the update's card, for a few seconds.
    pub(super) fn show_up_to_date(&mut self, cx: &mut Context<Self>) {
        let current = crate::update::Progress {
            version: env!("CARGO_PKG_VERSION").to_string(),
            stage: crate::update::Stage::Current,
        };
        self.show_update_card(current, 3.5, cx);
    }

    /// Shows `ready` in the update's card at the bottom of the window for `seconds`.
    fn show_update_card(
        &mut self,
        ready: crate::update::Progress,
        seconds: f32,
        cx: &mut Context<Self>,
    ) {
        self.update_progress = Some(ready.clone());
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_secs_f32(seconds))
                .await;
            this.update(cx, |this, cx| {
                if this.update_progress.as_ref() == Some(&ready) {
                    this.update_progress = None;
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
        cx.notify();
    }
}

/// The update's card while a check that was asked for reads the feed.
fn checking() -> crate::update::Progress {
    crate::update::Progress {
        version: env!("CARGO_PKG_VERSION").to_string(),
        stage: crate::update::Stage::Checking,
    }
}

/// What the update's card says while it checks.
pub(super) fn checking_text() -> SharedString {
    t!("system-update-card-checking")
}

/// What the update's card says when asked and there is nothing newer.
pub(super) fn up_to_date_text() -> SharedString {
    t!("system-update-card-current")
}

/// Linux: what the update's card says when the system can install a newer version (beside
/// its Update button).
pub(super) fn available_notice(version: &str) -> SharedString {
    t!("system-update-available", version = version)
}

/// What an update run is doing, for what its error says.
#[derive(Clone, Copy)]
pub(super) enum Job {
    Check,
    Install,
}

/// What the update's card says once the new version is ready (beside its Restart button).
pub(super) fn update_notice(version: &str) -> SharedString {
    t!("system-update-card-ready", version = version)
}

/// A main window smaller than its smallest size at the zoom grows to it (it fits: only sizes
/// that fit the screen are drawn at), so nothing is cut at a larger size. Deferred: it is
/// asked for while the app is being updated, and a resize tells the app again.
fn grow_to_fit_zoom(cx: &mut gpui::App) {
    cx.defer(|cx| {
        let Some(main) = crate::main_window(cx) else {
            return;
        };
        main.update(cx, |_, window, _| {
            let now = window.bounds().size;
            let least = gpui::size(
                crate::ui::to_screen(crate::ui::MIN_WINDOW.0),
                crate::ui::to_screen(crate::ui::MIN_WINDOW.1),
            );
            if !window.is_maximized() && (now.width < least.width || now.height < least.height) {
                window.resize(gpui::size(
                    now.width.max(least.width),
                    now.height.max(least.height),
                ));
            }
        })
        .ok();
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_flip_to_what_the_mac_shows_follows_the_mac() {
        assert_eq!(flipped(true, false), ThemeChoice::System);
        assert_eq!(flipped(false, true), ThemeChoice::System);
    }

    #[test]
    fn the_badge_counts_what_was_kept_until_the_first_check() {
        // What each account's store kept at the last quit, read at launch.
        let kept = |inbox, elsewhere| crate::tally::Kept {
            counts: crate::tally::Counts::from([("INBOX".to_string(), (inbox, 0))]),
            inbox: Some(inbox),
            elsewhere: Some(elsewhere),
        };
        // The shown account's: its sidebar counts (the inbox's among them), its own folders.
        let mut counts = crate::tally::Counts::new();
        let mut a_elsewhere = None;
        kept(2, 5).restore(&mut counts, None, Some(&mut a_elsewhere));
        // Another's: its inbox and its own folders.
        let (mut b_inbox, mut b_elsewhere) = (None, None);
        kept(3, 4).restore(
            &mut crate::tally::Counts::new(),
            Some(&mut b_inbox),
            Some(&mut b_elsewhere),
        );
        let account_unread = HashMap::from([("b".to_string(), b_inbox.unwrap())]);
        let unread_elsewhere = HashMap::from([
            ("a".to_string(), a_elsewhere.unwrap()),
            ("b".to_string(), b_elsewhere.unwrap()),
        ]);
        let shown = counts.get("INBOX").map(|(unread, _)| *unread);
        let sum = |count| {
            badge(
                count,
                "a",
                shown,
                &account_unread,
                &unread_elsewhere,
                |_| true,
            )
        };
        assert_eq!(sum(BadgeCount::Inbox), 2 + 3);
        assert_eq!(sum(BadgeCount::AllFolders), 2 + 3 + 5 + 4);
    }

    #[test]
    fn a_flip_away_from_the_mac_is_kept() {
        assert_eq!(flipped(false, false), ThemeChoice::Dark);
        assert_eq!(flipped(true, true), ThemeChoice::Light);
    }
}
