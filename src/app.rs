use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use gpui::{
    Animation, AnimationExt as _, AnyElement, App, Context, Div, Entity, FocusHandle,
    Focusable as _, FontStyle, FontWeight, HighlightStyle, Hsla, MouseButton, SharedString,
    Stateful, StyledText, Transformation, Window, actions, div, ease_out_quint, percentage,
    prelude::*, px, relative,
};

use crate::arrival::{Arrival, drop_for};
use crate::checking::{Asked, Checks, within};
use crate::data::{Mail, inbox};
use crate::gmail;
use crate::input::{InputEvent, TextInput};
use crate::keyboard::{self, LabelRow, Pane, Row as SidebarRow};
use crate::leaving::{self, End, Leaving, SavedAs, Steps, Underway};
use crate::mail::{self, View};
use crate::rich::{self, Block, Kind};
use crate::scheduled::{self, Outcome, Scheduled};
use crate::sending::{Job, QueuedMail, Stage};
use crate::settings::AliasSource;
use crate::theme::{Theme, Tone, c, fade, gradient};
use crate::toast::{self, Toast};
use crate::ui::{
    ATTACHMENT_PILL_WIDTH, ButtonKind, Press, attachment_pill, avatar, button, dp, from_screen,
    icon, icon_button, kbd, meta, mono, overline, pill, shadow, tip, to_screen, zoom,
};
use crate::webview::HtmlView;
use nimbra_core::accounts::Kind as AccountKind;

#[path = "message_window.rs"]
mod message_window;
use message_window::MessageWindow;

#[path = "skeleton.rs"]
mod skeleton;

#[path = "selection.rs"]
mod selection;
use selection::ReaderSelection;

#[path = "add_account.rs"]
mod add_account;
use add_account::AccountSheet;
pub(crate) use add_account::link_bindings as account_link_bindings;

#[path = "settings_keys.rs"]
mod settings_keys;
pub(crate) use settings_keys::bindings as settings_key_bindings;

#[path = "settings_window.rs"]
mod settings_window;
use settings_window::SettingsWindow;

#[path = "composer.rs"]
mod composer;
pub(crate) use composer::pill_bindings as compose_pill_bindings;
use composer::*;

#[path = "outgoing.rs"]
mod outgoing;

#[path = "scheduled_view.rs"]
mod scheduled_view;
use scheduled_view::{SCHEDULED_LABEL, scheduled_row};

#[path = "menus.rs"]
mod menus;
use menus::*;

#[path = "accounts.rs"]
mod accounts;

#[path = "apple_contacts.rs"]
mod apple_contacts;

#[path = "mailbox.rs"]
mod mailbox;

#[path = "kept.rs"]
mod kept;
// The last account's mail, read at launch while the window is made.
#[path = "prefetch.rs"]
mod prefetch;
pub(crate) use prefetch::start as prefetch;
// A rate limit before anything loaded, and a new account's first download.
#[path = "first_sync.rs"]
mod first_sync;
// Settings › Diagnostics: a report to copy or send to support.
#[path = "diagnostics.rs"]
mod diagnostics;
// Conversations dragged from the list onto the sidebar.
#[path = "drag_threads.rs"]
mod drag_threads;

#[path = "attachment_flags.rs"]
mod attachment_flags;
use attachment_flags::FilesAsked;

#[path = "finder.rs"]
mod finder;
pub(crate) use finder::found_ranges as finder_ranges;
use finder::*;

#[path = "labels.rs"]
mod labels;
use labels::*;

#[path = "threads.rs"]
mod threads;
use threads::*;

#[path = "sidebar.rs"]
mod sidebar;
use sidebar::*;

#[path = "list.rs"]
mod list;
use list::*;

// Two-finger swipes on the list's rows (`swipe.rs` decides, this draws and runs them).
#[cfg(test)]
#[path = "app_tests.rs"]
mod app_tests;
#[path = "swiping.rs"]
mod swiping;

#[path = "desk.rs"]
mod desk;
use desk::desk_key_of;

#[path = "reading.rs"]
pub(crate) mod reading;
pub(crate) use reading::file_size;
use reading::*;

#[path = "palette.rs"]
mod palette;

#[path = "pictures.rs"]
mod pictures;

#[path = "shortcuts_sheet.rs"]
mod shortcuts_sheet;
use shortcuts_sheet::ShortcutsSheet;
#[path = "snooze_menu.rs"]
mod snooze_menu;
#[path = "suggest_popup.rs"]
mod suggest_popup;
use snooze_menu::SnoozeMenu;

#[path = "system_events.rs"]
mod system_events;
pub use system_events::{
    ActualSize, DockDrafts, DockInbox, DockSent, DockSnoozed, DockStarred, TextBigger, TextDefault,
    TextSmaller, UseDarkAppearance, UseLightAppearance, UseSystemAppearance, ZoomIn, ZoomOut,
    install as install_system_actions,
};
// The mail text size: the Aa button's popover, ⌘+ and ⌘-.
#[path = "text_size.rs"]
mod text_size;

actions!(
    nimbra,
    [
        Next,
        Prev,
        MarkDone,
        Undo,
        TogglePalette,
        OpenSnooze,
        MoveTo,
        Dismiss,
        Confirm,
        ToggleTheme,
        ToggleSidebar,
        ToggleCalendar,
        ToggleList,
        ToggleStar,
        MarkUnread,
        Trash,
        ReportSpam,
        /// Searches for mail from the thread's sender (`finder::Related::From`).
        FindFromSender,
        /// Searches for all mail with the thread's sender, both ways.
        FindWithSender,
        /// Searches for mail with the thread's subject.
        FindSameSubject,
        Compose,
        Reply,
        ReplyAll,
        ForwardMessage,
        SendMail,
        SaveDraft,
        ToggleFullCompose,
        AttachFiles,
        SendLaterMenu,
        ToggleOriginal,
        /// Turns images in the reader off, or on again (`Settings::reader_images`).
        ToggleReaderImages,
        FocusSearch,
        HideWindow,
        Back,
        Forward,
        Reload,
        OpenSettings,
        SelectAllThreads,
        /// The open conversation, every message (⌘P).
        Print,
        /// The message being read (⇧⌘P).
        PrintMessage,
        HideApp,
        /// Nimbra › About Nimbra.
        AboutNimbra,
        /// Nimbra › Check for Updates…
        CheckForUpdates,
        /// Help › Report a Problem…: a new issue on GitHub.
        ReportProblem,
        /// Help › Release Notes: this version's, on the website.
        ReleaseNotes,
        /// Help › Diagnostics…: Settings › Diagnostics.
        Diagnostics,
        HideOthers,
        ShowAll,
        Minimize,
        // Menu-bar twins of actions whose shortcut is a bare key (E, R, S…). A menu item
        // takes its action's shortcut as a system key equivalent, which would fire while
        // typing; these have no shortcut of their own.
        MenuReply,
        MenuReplyAll,
        MenuForwardMessage,
        /// Message › Forward as Attachment (no shortcut).
        MenuForwardAsAttachment,
        MenuMarkDone,
        MenuMarkUnread,
        MenuStar,
        MenuTrash,
        MenuReportSpam,
        MenuSnooze,
        MenuMoveTo,
        MenuCommandPalette,
        MenuUndo,
        MenuToggleOriginal,
        MenuToggleSidebar,
        MenuSearch,
        MenuShortcuts,
        // Twins of actions whose keys can be changed, for when none of their keys works
        // anywhere in the app (see `shortcut_item` in main.rs).
        MenuCompose,
        MenuReload,
        MenuToggleList,
        MenuToggleTheme,
        Quit,
        // The keyboard (see `keyboard.rs`).
        FocusSidebar,
        OpenSidebarRow,
        First,
        Last,
        PickThread,
        PickDown,
        PickUp,
        OpenInWindow,
        PageDown,
        PageUp,
        ToggleShortcuts,
        GoInbox,
        GoStarred,
        GoSnoozed,
        GoSent,
        GoDrafts,
        GoAllMail,
        GoScheduled,
        SendScheduledNow
    ]
);

/// Work a palette row leaves for once the keyboard is back on the mail (`palette_after`).
type PaletteAfter = Box<dyn FnOnce(&mut Nimbra, &mut Window, &mut Context<Nimbra>)>;

/// ⌘1 to ⌘9: All inboxes, then each account (`keyboard::Sidebar::numbered`).
#[derive(Clone, PartialEq, Debug, gpui::Action)]
#[action(namespace = nimbra, no_json)]
pub struct GoNumber(pub usize);

/// What a notice's button beside Dismiss does.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum NoticeAction {
    /// Opens Scheduled (a Send later notice).
    ViewScheduled,
}

impl NoticeAction {
    /// The button's word.
    pub fn label(self) -> SharedString {
        match self {
            NoticeAction::ViewScheduled => t!("app-notice-view"),
        }
    }
}

/// Where the app is in connecting to a mailbox.
#[derive(Clone, PartialEq)]
enum Status {
    /// Built-in sample data, no network.
    Demo,
    SignedOut,
    SigningIn,
    Loading,
    Ready,
    Failed(SharedString),
}

/// Something that needs a yes before it happens.
#[derive(Clone)]
enum Ask {
    /// Delete these threads for good, by (thread id, account).
    DeleteForever(Vec<(String, String)>),
    /// Ask Google for permanent deletion, then do what was asked (the account shown's).
    GrantFullAccess(Granted),
    /// Empty Trash or Spam for good, in these accounts (every account's under All inboxes).
    EmptyBin(mail::Bin, Vec<String>),
    /// Delete a label (id, name); the mail stays.
    DeleteLabel(String, String),
    /// Delete a label of every account's (under All inboxes) from the accounts picked:
    /// its name, and by account its id and whether it is picked.
    DeleteEveryLabel(String, Vec<(String, String, bool)>),
    /// Let an assistant (named) use Nimbra (`mcp`): the server waits for the answer. Closing
    /// the sheet any other way drops it, which the server takes as a no for now.
    AllowAssistant(String, Answer<bool>),
    /// Send a draft an assistant wrote (`mcp`), shown whole: only this yes sends it.
    SendForAssistant(Arc<AssistantSend>),
}

/// An assistant's name as people know it: MCP clients name themselves in lower case
/// (`claude-ai`, `cursor`), so the known ones get their product's name and the rest a
/// capital for each word.
pub(crate) fn assistant_name(client: &str) -> String {
    match client.trim().to_ascii_lowercase().as_str() {
        "claude" | "claude-ai" => "Claude".into(),
        "claude-code" => "Claude Code".into(),
        "cursor" | "cursor-vscode" => "Cursor".into(),
        "vscode" | "visual-studio-code" => "VS Code".into(),
        _ => client
            .split(['-', '_', ' '])
            .filter(|word| !word.is_empty())
            .map(|word| {
                let mut chars = word.chars();
                chars
                    .next()
                    .map(|first| first.to_uppercase().chain(chars).collect::<String>())
                    .unwrap_or_default()
            })
            .collect::<Vec<_>>()
            .join(" "),
    }
}

/// A draft an assistant asks to send, as the sheet shows it.
pub(crate) struct AssistantSend {
    pub(crate) client: String,
    pub(crate) account: String,
    pub(crate) email: String,
    pub(crate) draft: mail::Draft,
    /// Recipients the account has never written with: worth a second look.
    pub(crate) unknown: Vec<String>,
    pub(crate) answer: Answer<Result<String, String>>,
}

/// An answer the assistants' server waits for, kept with a sheet that may be copied.
pub(crate) struct Answer<T>(Arc<std::sync::Mutex<Option<futures::channel::oneshot::Sender<T>>>>);

impl<T> Clone for Answer<T> {
    fn clone(&self) -> Self {
        Answer(self.0.clone())
    }
}

impl<T> Answer<T> {
    pub(crate) fn new(sender: futures::channel::oneshot::Sender<T>) -> Self {
        Answer(Arc::new(std::sync::Mutex::new(Some(sender))))
    }

    pub(crate) fn give(&self, yes: T) {
        let sender = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        if let Some(sender) = sender {
            let _ = sender.send(yes);
        }
    }
}

/// What a permanent deletion waits for once Google has given Nimbra full mail access.
#[derive(Clone)]
enum Granted {
    /// Delete these threads for good, by (thread id, account).
    Delete(Vec<(String, String)>),
    /// Empty Trash or Spam in the account shown.
    Empty(mail::Bin),
}

// Changes and messages made while offline, sent once the server can be reached again.
pub(crate) use crate::outbox::Outbox;

/// What Google answered about an account's photo.
#[derive(Clone, Copy, PartialEq)]
enum PhotoAnswer {
    Theirs,
    Unchecked,
    None,
    NotAllowed,
}

/// How long a sent or discarded message can still be taken back.
const UNDO_DELAY: Duration = Duration::from_secs(6);
/// The longest quitting waits for what is on its way to Gmail. That is on disk as well.
const QUIT_WAIT: Duration = Duration::from_secs(30);
/// How long quitting waits for changes to threads still on their way, which are on disk
/// already: a moment, so that one about to land isn't made again at the next launch.
const CHANGES_WAIT: Duration = Duration::from_secs(2);
const KEYCHAIN_WAIT: Duration = Duration::from_secs(8);

// The same, in the language shown. The consts above stay for callers elsewhere until they
// move to these.
pub(crate) fn keychain_refused() -> SharedString {
    t!("app-keychain-refused")
}

pub(crate) fn keychain_waiting() -> SharedString {
    t!("app-keychain-waiting")
}

pub(crate) fn store_unavailable() -> SharedString {
    t!("app-store-unavailable")
}

/// What an engine error says to people: the engine's own errors in the language shown, the
/// rest (what a server said, anything else) as they are. Only an error whose own message
/// is the one shown is put in other words, so what a server said on top of it stays.
pub(crate) fn error_text(error: &anyhow::Error) -> String {
    use nimbra_core::{gmail, microsoft, quota, settings, smtp};
    fn own<T: std::fmt::Display + std::fmt::Debug + Send + Sync + 'static>(
        error: &anyhow::Error,
    ) -> Option<&T> {
        error
            .downcast_ref::<T>()
            .filter(|own| own.to_string() == error.to_string())
    }
    let text = if own::<mail::MayHaveArrived>(error).is_some() {
        t!("errors-may-have-arrived")
    } else if let Some(needs) = own::<mail::NeedsAppPassword>(error) {
        let provider = match needs.0 {
            mail::AppPasswordProvider::Apple => "apple",
            _ => "other",
        };
        t!(
            "errors-needs-app-password",
            provider = provider,
            name = needs.0.name()
        )
    } else if own::<mail::Offline>(error).is_some() {
        t!("errors-offline")
    } else if own::<mail::SignedOut>(error).is_some() {
        t!("errors-signed-out")
    } else if own::<mail::RateLimited>(error).is_some() {
        t!("errors-rate-limited")
    } else if own::<mail::Busy>(error).is_some() {
        t!("errors-busy")
    } else if own::<mail::DraftGone>(error).is_some() {
        t!("errors-draft-gone")
    } else if own::<smtp::AuthFailed>(error).is_some() {
        t!("errors-auth-failed")
    } else if own::<gmail::NeedsFullAccess>(error).is_some() {
        t!("errors-needs-full-access")
    } else if own::<microsoft::NeedsConsent>(error).is_some() {
        t!("errors-needs-consent")
    } else if let Some(refused) = own::<settings::AliasRefused>(error) {
        match refused {
            settings::AliasRefused::NotAnAddress => t!("errors-alias-not-an-address"),
            settings::AliasRefused::OwnAddress => t!("errors-alias-own-address"),
            settings::AliasRefused::AlreadyThere => t!("errors-alias-already-there"),
        }
    } else if own::<quota::Held>(error).is_some() {
        t!("errors-held")
    } else {
        return error.to_string();
    };
    text.to_string()
}
/// The account and sidebar state saved alongside the mailboxes (the engine's record).
type Saved = nimbra_core::listing::Meta;

/// The store record a mailbox is saved under.
fn record(view: View) -> String {
    nimbra_core::listing::record(view, None)
}

/// A thread, wherever it is in a list: its key and its account.
type ThreadKey = (String, String);

/// What a menu or panel that acts on threads was opened for: the mailbox and the threads.
#[derive(Clone)]
struct MeantFor {
    mailbox: View,
    threads: Vec<ThreadKey>,
}

/// The message a reply or forward is about.
struct Source {
    subject: String,
    sender: String,
    header: crate::data::Header,
    body: Vec<Block>,
    /// Its own HTML, which a forward carries as it was.
    html: Option<String>,
    reply_to: Option<mail::ReplyTo>,
    /// For sample data, which has no real headers.
    fallback_to: Option<String>,
    fallback_all: Vec<String>,
    /// The account the message is in (All inboxes): the reply goes out from it.
    account: Option<String>,
    /// The conversation it is in, marked done once the answer is sent when Settings says
    /// so (`done_after_answer`).
    thread: Option<String>,
}

impl Source {
    /// The latest message of a thread.
    fn latest(mail: &Mail) -> Self {
        Source {
            subject: mail.subject.to_string(),
            sender: mail.sender.to_string(),
            header: mail.header.clone(),
            body: mail.body.to_vec(),
            html: mail.html.clone(),
            reply_to: mail.reply.as_ref().map(|(_, reply)| reply.clone()),
            fallback_to: mail.reply.as_ref().map(|(address, _)| address.clone()),
            fallback_all: mail.reply_all.clone(),
            account: mail.account.clone(),
            thread: mail.id.clone(),
        }
    }

    /// An earlier message in a thread.
    fn earlier(mail: &Mail, earlier: &crate::data::Earlier) -> Self {
        let reply_to = mail
            .id
            .clone()
            .filter(|_| !earlier.header.message_id.is_empty())
            .map(|thread_id| mail::ReplyTo {
                thread_id,
                message_id: earlier.header.message_id.clone(),
                references: earlier.header.references.clone(),
            });
        Source {
            subject: mail.subject.to_string(),
            sender: earlier.sender.to_string(),
            header: earlier.header.clone(),
            body: earlier.blocks.clone(),
            html: earlier.html.clone(),
            reply_to,
            fallback_to: None,
            fallback_all: Vec::new(),
            account: mail.account.clone(),
            thread: mail.id.clone(),
        }
    }
}

/// The message an assistant wants to send, as the sheet shows it: who it goes to (anyone
/// the account has never written with marked), the subject, the start of its text and its
/// files.
fn assistant_send_details(t: &Theme, send: &AssistantSend) -> impl IntoElement {
    let draft = &send.draft;
    let row = |label: SharedString, value: String| {
        div()
            .flex()
            .gap(dp(8.))
            .py(dp(8.))
            .border_b_1()
            .border_color(t.border)
            .child(
                div()
                    .w(dp(56.))
                    .flex_none()
                    .text_color(t.text3)
                    .child(label),
            )
            .child(div().flex_1().min_w_0().text_color(t.text).child(value))
    };
    let people = |list: &str| -> Vec<AnyElement> {
        list.split(',')
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .map(|person| {
                let unknown = send
                    .unknown
                    .iter()
                    .any(|u| person.to_lowercase().contains(&u.to_lowercase()));
                div()
                    .flex()
                    .gap(dp(6.))
                    .child(person.to_string())
                    .when(unknown, |d| {
                        d.child(div().text_color(t.rose).child(t!("app-assistant-send-new")))
                    })
                    .into_any_element()
            })
            .collect()
    };
    let field = |label: SharedString, list: &str| {
        div()
            .flex()
            .gap(dp(8.))
            .py(dp(8.))
            .border_b_1()
            .border_color(t.border)
            .child(
                div()
                    .w(dp(56.))
                    .flex_none()
                    .text_color(t.text3)
                    .child(label),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .children(people(list)),
            )
    };
    let from = draft
        .from
        .as_ref()
        .map(|p| p.address.clone())
        .unwrap_or_else(|| send.email.clone());
    let mut text: String = draft.body.chars().take(1200).collect();
    if draft.body.chars().count() > 1200 {
        text.push('…');
    }
    let files: Vec<String> = draft.attachments.iter().map(|a| a.name.clone()).collect();
    div()
        .flex()
        .flex_col()
        .px(dp(12.))
        .pt(dp(4.))
        .pb(dp(12.))
        .rounded(dp(10.))
        .bg(t.surface)
        .border_1()
        .border_color(t.border)
        .text_size(dp(13.))
        .child(row(t!("app-assistant-send-from"), from))
        .child(field(t!("app-assistant-send-to"), &draft.to))
        .when(!draft.cc.trim().is_empty(), |d| {
            d.child(field(t!("app-assistant-send-cc"), &draft.cc))
        })
        .when(!draft.bcc.trim().is_empty(), |d| {
            d.child(field(t!("app-assistant-send-bcc"), &draft.bcc))
        })
        .child(row(t!("app-assistant-send-subject"), draft.subject.clone()))
        .when(!files.is_empty(), |d| {
            d.child(row(t!("app-assistant-send-files"), files.join(", ")))
        })
        .child(
            div()
                .id("assistant-send-text")
                .max_h(dp(220.))
                .overflow_y_scroll()
                .pt(dp(10.))
                .text_color(t.text)
                .whitespace_normal()
                .child(text),
        )
}

/// Dragging the top strip moves the window; a double click zooms it, as macOS expects.
/// Not on Linux: the window has the system's title bar there, and X11 starts a move on the
/// press itself, so a click on a button in the strip would leave the window moving.
fn drag_or_zoom(event: &gpui::MouseDownEvent, window: &mut Window, _: &mut App) {
    if cfg!(target_os = "linux") {
        return;
    }
    if event.click_count == 2 {
        window.titlebar_double_click();
    } else {
        window.start_window_move();
    }
}

pub struct Nimbra {
    focus: FocusHandle,
    status: Status,
    /// Which mailbox the list is showing.
    mailbox: View,
    /// The last listing of each mailbox this session, with downloaded thread contents.
    /// Switching back shows it at once while a refresh runs in the background.
    /// Backed by the encrypted store on disk (see `persist`).
    cache: HashMap<View, Vec<Mail>>,
    /// The Inbox kept on this Mac is empty. Until the store is open this goes by the saved
    /// file's size, which is enough to open on Inbox Zero instead of the skeleton.
    inbox_saved_empty: bool,
    /// The last All inboxes listing had every account's whole Inbox: each was reached and
    /// none had a second page. Only then does empty mean Inbox Zero there.
    all_inboxes_whole: bool,
    /// All inboxes is being listed for the first time, and every account's Inbox was empty
    /// when last saved: what to draw until it is listed.
    all_inboxes_saved_empty: bool,
    /// Every account was reached by the last All inboxes listing.
    all_inboxes_reached: bool,
    /// Each account's next page in every account's mailboxes (All inboxes is one), by
    /// mailbox and then account.
    all_next: HashMap<View, HashMap<String, String>>,
    /// The accounts the last listing of each of every account's mailboxes reached: with no
    /// next page, theirs is listed whole there, and counted from it (`count_listed`).
    every_reached: HashMap<View, HashSet<String>>,
    /// Every account's labels, one per name: what every account's `View::Label(i)` is.
    every_labels: Vec<nimbra_core::listing::NamedLabel>,
    /// The other accounts' labels, as their stores last kept them (`refresh_every_labels`),
    /// for their threads in every account's mailboxes (`labels_of`).
    account_labels: HashMap<String, Vec<mail::Label>>,
    /// Where the window was when Nimbra last closed (`place.rs`), until it is opened again
    /// there once the account's store is open, or another mailbox is chosen first.
    restore_place: Option<crate::place::Place>,
    /// Where the window is, as last saved.
    place_saved: Option<crate::place::Place>,
    /// Opening last time's place again waits for the other accounts' stores (once).
    place_waiting: bool,
    /// The other accounts' sidebar counts by label id, as the last listing of every
    /// account's mailboxes found them (the account shown has `counts`).
    account_counts: HashMap<String, HashMap<String, (u32, u32)>>,
    /// The mailboxes that threads were cleared from since they were last listed whole from
    /// the top: their page tokens may be off.
    shifted: HashSet<View>,
    /// The connected accounts' stores that are not the shown one's: what All inboxes does
    /// to their mail is kept in them.
    other_stores: HashMap<String, Arc<crate::store::Store>>,
    /// Each signed-in account's mail kept on this Mac (`kept.rs`), by account id, once
    /// its database is open (the shown account's too).
    dbs: HashMap<String, Arc<nimbra_core::mailstore::MailStore>>,
    /// The background fill of each account's older mail, while it runs.
    fills: HashMap<String, nimbra_core::mailstore::Backfill>,
    /// Gmail-over-IMAP accounts whose fill runs at `GMAIL_IMAP_PACE` (`repace_fills`).
    paced_fills: HashSet<String>,
    /// A mailbox was checked from the kept mail this session: the fills may start.
    fill_ready: bool,
    /// The sidebar and Settings are redrawn now and then while a fill is under way
    /// (`watch_fills`).
    watching_fills: bool,
    /// Each download bar's last two marks, `(from, to)`, moved on each tick so the bar
    /// glides between them (`glide_bars`): the sidebar's under `None`, an account's under its
    /// id.
    bars: HashMap<Option<String>, (f32, f32)>,
    /// The download just finished: the sidebar says so a moment (`false`), then folds the
    /// note away (`true`).
    downloaded: Option<bool>,
    /// Page loads in a row that failed (`page_failed`), tried again quietly at first.
    page_failures: u32,
    /// Background checks in a row the server asked to slow down (`check_failed`).
    check_failures: u32,
    /// The accounts not shown that have changes waiting for a connection.
    away_waiting: HashSet<String>,
    /// Whether each account's saved Inbox is empty, as last saved here.
    inboxes_saved_empty: HashMap<String, bool>,
    /// Reads of the keychain on their way for the account shown.
    keychain: Underway,
    /// One of them is taking long enough to say so.
    keychain_slow: bool,
    /// Inbox Zero coming up, on a launch that opens on it.
    arrival: Option<Arrival>,
    /// The night over Inbox Zero once it has come up, where a star falls now and then.
    sky: Option<crate::sky::Sky>,
    /// Waits for the next falling star.
    sky_timer: Option<gpui::Task<()>>,
    /// When today ends, by the wall clock, and the timer that wakes the list then.
    day_ends: Option<std::time::SystemTime>,
    day_timer: Option<gpui::Task<()>>,
    /// What deciding whether the Inbox emptied went by last time (see `zero_inputs`).
    zero_seen: Option<ZeroInputs>,
    /// Rows asked whether they have files attached (`attachment_flags`).
    files_asked: HashSet<FilesAsked>,
    /// Accounts with a run of rows being asked about (`attachment_flags`): one at a time.
    files_asking: HashSet<String>,
    /// The message whose full header (all recipients, date) is expanded: thread id and
    /// message index (0 is the latest).
    details: Option<(String, usize)>,
    /// Earlier messages opening or folding, by thread and place (`reading::Fold`).
    folds: std::cell::RefCell<HashMap<(ThreadKey, usize), reading::Fold>>,
    /// Drafts fetched ahead as their rows are opened in Drafts (`prefetch_draft`), so
    /// Edit draft opens the composer at once.
    drafts_ready: HashMap<ThreadKey, mail::Draft>,
    /// Drafts being fetched now, so a row opened again or Edit draft never fetches twice.
    drafts_fetching: std::collections::HashSet<ThreadKey>,
    /// Edit draft was pressed while its draft was still on its way: opened when it is here
    /// (`true`: in a window of its own).
    draft_wanted: Option<(ThreadKey, bool)>,
    /// Closed composers whose new drafts show in Drafts as made-up rows (`show_in_drafts`)
    /// until Drafts is listed again, by row id: Edit draft on such a row brings its
    /// composer back, as Gmail does not know the row's id.
    closed_drafts: Vec<(String, Composer)>,
    /// Rows of discarded drafts, hidden through every listing (`install`) until a listing
    /// after their delete (`true` once it went through) no longer has them.
    hidden_drafts: HashMap<ThreadKey, bool>,
    /// Rows deleted in Drafts whose drafts are deleted for good once Undo is over
    /// (`discard_listed`); Undo takes them out.
    discarding: HashSet<ThreadKey>,
    /// Drafts saved here this session, by the row (thread id, account) Drafts lists each in
    /// now: their draft ids, which stay the same across saves, so their rows are opened by
    /// id (`prefetch_draft`) rather than looked for in Drafts by a thread just changed.
    saved_drafts: HashMap<ThreadKey, String>,
    /// Rows a change here took out of the lists kept for a return (`reflect`), for Undo
    /// to put back, by (thread id, account).
    pruned: HashMap<ThreadKey, Vec<(View, Mail)>>,
    /// The height of an open earlier message as last laid out, by thread and place.
    fold_heights: reading::FoldHeights,
    /// A folded message's line, as last laid out: where one opens from and folds to.
    fold_line: std::rc::Rc<std::cell::Cell<f32>>,
    /// A message opening or folding, for the emails under it (`reading::FoldLead`).
    fold_lead: reading::FoldLead,
    /// Earlier messages opened or folded in a message window whose thread the app has no
    /// copy of (`MessageWindow::current`), by thread and place.
    opened_elsewhere: HashMap<(ThreadKey, usize), bool>,
    /// Conversations whose middle messages were shown (`reading::hidden`), by thread.
    revealed: std::collections::HashSet<ThreadKey>,
    /// The conversation open in the reader, put back as it first shows once another is
    /// (`first_look`).
    opened: Option<ThreadKey>,
    /// The display the main window is on (`popup::display_of`).
    display: Option<gpui::DisplayId>,
    /// Changes to other mailboxes than the one on screen, until they list them (`pending`).
    pending: crate::pending::Pending,
    /// The formatted message editor (a web view), made the first time it is needed.
    editor: Option<std::rc::Rc<crate::editor::EditorView>>,
    /// No editor on this system: composers use the plain line fields.
    editor_failed: bool,
    /// The editor's page has loaded.
    editor_ready: bool,
    /// The editor page has drawn content since it was made: until then it stays hidden
    /// (its blank first frames would flash over the composer).
    editor_painted: bool,
    /// Which composer the editor shows.
    editor_shown: Option<u64>,
    /// The colours and layout last given to the editor.
    editor_theme: Option<EditorLook>,
    /// GPUI's keyboard focus while typing in the editor (its "Editor" key context).
    editor_focus: FocusHandle,
    /// "Save this draft?" over the composer: holds the keyboard while it shows (Esc
    /// cancels, Return saves), since the editor steps aside for it.
    ask_focus: FocusHandle,
    /// The field that had the keyboard when "Save this draft?" was asked, which Cancel
    /// gives it back to.
    ask_return: Option<FocusHandle>,
    /// The editor had the keyboard at the last frame.
    editor_keys: bool,
    /// A sheet or dialog was open over the main window at the last frame (`modal_open`).
    modal_shown: bool,
    /// What had the keyboard when it opened, which it gets back when it closes.
    modal_return: Option<FocusHandle>,
    settings: crate::settings::Settings,
    /// What was copied last from a message's details, and when (shows "Copied").
    copied: Option<(String, std::time::Instant)>,
    /// The details' copy buttons, opening (hovered) or closing, and since when, by key.
    copy_hover: HashMap<String, (bool, std::time::Instant)>,
    /// The details' chips' widths, and the room their lines have, as last laid out (design
    /// points), by key: the lines are broken from them (`reading::chip_lines`).
    chip_sizes: std::rc::Rc<std::cell::RefCell<HashMap<String, f32>>>,
    /// Closing a composer with something in it: asking whether to save it as a draft.
    compose_ask: bool,
    /// When that question opened (a stray Esc right after it must not cancel it).
    compose_ask_at: Option<std::time::Instant>,
    /// The composer is in a window of its own (detached), so it always fills it.
    compose_detached: bool,
    /// Where a composer in a window of its own goes back to: the message window it came
    /// from, or the main window (None).
    compose_home: Option<gpui::AnyWindowHandle>,
    /// The formatting button under the mouse: its name and keys, shown in the toolbar (a
    /// tooltip would open under the editor, which is a native view and covers it).
    format_hint: Option<(&'static str, &'static str)>,
    /// The window showing the composer when it is not the main one (a message window it
    /// was started from, or a window of its own).
    compose_host: Option<gpui::AnyWindowHandle>,
    /// The window the editor web view was made in (it is native, so it lives in one window).
    editor_window: Option<gpui::AnyWindowHandle>,
    /// Where the editor was last placed in its window (its top left), for a menu opened
    /// from inside it.
    editor_origin: std::rc::Rc<std::cell::Cell<(f32, f32)>>,
    /// A picture of the editor, drawn in its place while the card is moved and the editor
    /// itself is set aside (`composer::lift_editor`).
    editor_picture: Option<(Arc<gpui::RenderImage>, (f32, f32))>,
    /// Pictures of the editor let go, for the window to drop at its next frame: GPUI keeps
    /// a picture it drew until told.
    editor_pictures_dropped: Vec<Arc<gpui::RenderImage>>,
    /// What each item of the open signature menu does, in order.
    signature_choices: Vec<SignatureChoice>,
    /// The composer's From menu's choices, as it opened (`menus::from_choices`).
    from_choices: Vec<menus::FromChoice>,
    /// Connections to the signed-in accounts that are not the one shown (by account id).
    others: HashMap<String, Arc<mail::Client>>,
    /// Unread inbox conversations per account (for All inboxes and the Accounts list).
    account_unread: HashMap<String, u32>,
    /// Unread conversations in each account's own folders and labels and not in its inbox
    /// (`listing::unread_elsewhere`), the shown one's too: kept only while the Dock badge
    /// counts every folder (`wants_elsewhere`).
    unread_elsewhere: HashMap<String, u32>,
    /// What was last kept of each account's counts in its store (`Nimbra::keep_tally`),
    /// so the same is not written again.
    tallies_kept: HashMap<String, crate::tally::Kept>,
    /// Conversations open in windows of their own.
    message_windows: Vec<gpui::WindowHandle<MessageWindow>>,
    /// Archive or Mark as Read from a notification for an account not connected yet (the
    /// banner launched Nimbra): carried out once it is.
    pending_notes: Vec<(
        std::time::Instant,
        String,
        String,
        crate::integration::NoteAction,
    )>,
    /// The Settings window, while it is open.
    settings_window: Option<gpui::WindowHandle<SettingsWindow>>,
    /// Right-side Calendar drawer state and embedded panel entity.
    pub(crate) calendar_open: bool,
    calendar_panel: Option<gpui::Entity<crate::calendar_window::CalendarWindow>>,
    /// Composers that are closed but still saving, waiting to send, or discarded.
    parked: Vec<(Parked, Composer)>,
    /// The timer that finishes each parked composer, by serial (`finish_parked_later`).
    parked_due: std::collections::HashMap<u64, u64>,
    /// The last timer's number, counting up.
    parked_timer: u64,
    composer_serial: u64,
    /// Messages to send later, from this Mac.
    scheduled: Vec<Scheduled>,
    /// Scheduled drafts being sent right now.
    sending_scheduled: HashSet<String>,
    /// The other accounts' send-later lists, as last read, by the account keeping each.
    scheduled_away: HashMap<String, Vec<Scheduled>>,
    /// The drafts of the scheduled messages, by (account, draft id), for Scheduled's rows.
    scheduled_drafts: HashMap<(String, String), mail::Draft>,
    /// Drafts being fetched for that, or that could not be (not asked again).
    scheduled_fetching: HashSet<(String, String)>,
    /// What Scheduled was last drawn from (`scheduled_changed`).
    waiting_shown: Vec<(String, String, i64)>,
    /// A schedule just cancelled, by the account keeping it: what Undo puts back.
    undo_unscheduled: Option<(String, Scheduled)>,
    /// The scheduled message Change time's menu is open for: (account, draft id).
    rescheduling: Option<(String, String)>,
    schedule_watch: bool,
    /// The account shown: "" for the first one, else its id (see `mail::is_account_id`).
    account_id: String,
    /// Bumped on every account switch, so answers for the previous account are dropped.
    account_gen: u64,
    /// Gmail could not be reached the last time we tried.
    offline: bool,
    /// What is waiting to go out once Gmail can be reached.
    outbox: Outbox,
    /// The offline retry loop is running.
    retrying: bool,
    /// Which reconnect loop is the current one; any older one stops.
    retry_gen: u64,
    /// The accounts whose offline queue is being sent right now.
    catching_up: HashSet<String>,
    /// Each account's catch-ups that stopped while its server answered: what waits first is
    /// set aside after a few (`outbox::Stuck`).
    stuck: HashMap<String, crate::outbox::Stuck>,
    /// What the debug log last said about each account's catch-up, said again only when
    /// it changes.
    catch_up_said: HashMap<String, String>,
    /// Those of `sends` that could not leave this Mac and wait for the connection.
    queue: Vec<Arc<Job>>,
    /// Messages between Send and Gmail having them, of every account.
    sends: Vec<Arc<Job>>,
    /// The serial of a message an assistant sent (`mcp`) while Undo can still stop it, and
    /// the last serial given to one (from `ASSISTANT_SERIALS`, never a composer's).
    assistant_held: Option<u64>,
    assistant_serial: u64,
    /// The assistants connected now (`mcp`), by name, once per connection.
    pub(super) assistants_connected: Vec<String>,
    /// Not sent, and neither Drafts nor this Mac has them: quitting would lose them.
    stranded: Vec<Arc<Job>>,
    /// The offline changes of accounts switched away from that had no store to keep them.
    homeless: HashMap<String, Vec<(String, mail::Change)>>,
    /// Changes to threads, until they are settled.
    steps: Steps,
    /// Requests about one thread each go out a few at a time (`turns.rs`).
    turns: crate::turns::Turns,
    /// While an action on a selection is made: the changes it would start one by one,
    /// started together after (`start_steps`).
    gathering: Option<Vec<mailbox::Gathered>>,
    /// While a label is put on a selection: the threads `label_row` would send one by one,
    /// sent together after (`label_picked`).
    labelling: Option<Vec<(Arc<mail::Client>, String, String)>>,
    /// The last notice about mail that was or was not kept or sent: a list arriving does
    /// not take it away, as it does a stale error.
    must_show: Option<SharedString>,
    /// Draft saves on their way: quitting needs their ids before it sends or saves.
    saves: Underway,
    /// Whatever else is changing something in Gmail, for quitting to wait for.
    writes: Underway,
    /// Changes to threads on their way (`start_steps`). Quitting writes them down before
    /// it waits (the offline queue sends them at the next launch, and one made twice does
    /// no harm), so it gives them only `CHANGES_WAIT`, not `QUIT_WAIT`.
    changing: Underway,
    /// The open thread was just marked unread by the user: it stays unread until another
    /// thread is opened, even if its text is clicked.
    kept_unread: Option<String>,
    /// The thread opened before its content was here: marked read once it is
    /// (`load_body`), so the server still says which of its messages are unread.
    read_on_load: Option<ThreadKey>,
    /// Attachments being downloaded (by attachment id, with what for), and the ones just
    /// saved. Shown on the attachment itself, not as a message at the bottom (which would
    /// hide the email's web view while it shows).
    attachment_busy: HashMap<String, reading::Fetch>,
    attachment_saved: HashMap<String, std::time::Instant>,
    /// Where each attachment saved this session went, so Show in Folder shows that file
    /// again rather than saving another copy.
    attachment_files: HashMap<String, std::path::PathBuf>,
    /// The events of each calendar invitation read this session (`invite.rs`), by message
    /// and attachment id: `None` while it is fetched, or when it could not be.
    invites: HashMap<(String, String), Option<Vec<crate::invite::Event>>>,
    rsvp_sent: HashMap<String, crate::invite::Rsvp>,
    /// Where saved attachments go (Settings › General, `saving.rs`).
    save_to: crate::saving::SaveTo,
    /// The message window at the bottom (floats above the email, which is a native view)
    /// and the message it shows.
    notice_window: Option<menus::Floating<NoticeToast>>,
    /// A newer Nimbra, downloaded and checked, waiting to replace this one (`update.rs`).
    update_ready: Option<String>,
    /// Linux: a newer Nimbra the system can install, once asked to (`update_linux.rs`).
    update_available: Option<String>,
    /// Quitting to restart into it: the new version opens once it is in place.
    restart_for_update: bool,
    /// This run is the first of a new version: the sidebar links to its release notes
    /// until dismissed.
    just_updated: Option<String>,
    /// The first load was refused for now (a rate limit) or took too long: quiet tries so
    /// far, when the first and the last of them were, and whether the last took too long
    /// (`first_sync.rs`).
    busy_tries: u32,
    busy_since: Option<(std::time::Instant, std::time::Instant)>,
    busy_slow: bool,
    /// Accounts a limit holds back, by id: limits hit in a row, and when the next check
    /// is (`first_sync::cool_down`).
    cooldowns: HashMap<String, (u32, std::time::Instant)>,
    /// The card's countdown is ticking (`first_sync::count_down`): one loop for every
    /// account's cooldown.
    counting_down: bool,
    /// An account just added whose mail is coming down for the first time: the sidebar
    /// says so until it is done or dismissed.
    first_sync: Option<String>,
    /// The open mailbox is empty with more of it unfetched: tries so far, and one waiting.
    unlisted_tries: u32,
    unlisted_waiting: bool,
    /// A check for a new version is running (from the menu, Settings or the timer).
    update_checking: bool,
    /// How far the new version has got while it downloads and is checked (`update.rs`).
    update_progress: Option<crate::update::Progress>,
    /// The window showing `update_progress`, and where it was placed (`UpdatePlace`).
    update_window: Option<menus::Floating<UpdatePill>>,
    update_window_for: Option<UpdatePlace>,
    /// What the last check found, for Settings › About.
    update_status: Option<SharedString>,
    /// The address suggestions' window, where it was put, and for how many rows.
    /// The address suggestions' window, where it was put, its rows and its display.
    suggest_window: Option<suggest_popup::Shown>,
    /// The accounts whose first look for people to suggest runs (`contacts.rs`).
    contacts_scans: HashSet<String>,
    notice_shown: Option<SharedString>,
    /// The button the notice with this text offers; any other notice has none.
    notice_action: Option<(SharedString, NoticeAction)>,
    notice_gen: usize,
    /// The search panel (opened with / or ⌘F): its field, the results so far (from the mail
    /// on this Mac, then Gmail's), the highlighted row (0 is "All results"), and whether
    /// Gmail is still being asked.
    finder_open: bool,
    finder: Entity<TextInput>,
    _finder_events: gpui::Subscription,
    finder_hits: Vec<Hit>,
    /// The people offered above the conversations (`finder::people_for`).
    finder_people: Vec<finder::Person>,
    /// The folders and labels offered for an `in:` being typed (`finder::completions`).
    finder_places: Vec<finder::Within>,
    /// While a search word is being typed (`from:`, `in:`...): the word picking a person or
    /// a place finishes, in place of searching.
    finder_complete: Option<String>,
    /// Where the panel's search looks unless what is typed says (`in:`): the folder or
    /// label the window is in, as a chip before the field (`finder::place_here`).
    finder_place: Option<finder::Within>,
    /// How many results the search listed has in all (`finder::count_search`), for its query.
    search_total: Option<(String, (usize, bool))>,
    /// The search the servers are asked for even though the kept mail could answer it
    /// (`search_kept_only`): it filled a page.
    server_search: Option<String>,
    /// The words of the search listed, lit in its rows (`finder::found_words`).
    search_words: Vec<String>,
    /// The mail on this Mac, ready to search, while the search panel is open.
    finder_index: Option<Arc<[finder::Searchable]>>,
    finder_sel: usize,
    finder_gen: u64,
    /// What the panel's search is still waiting for (the server's answers show the
    /// loading line).
    finder_coming: finder::Coming,
    /// The last search's results, still on screen while this one gathers its own, so
    /// typing does not empty the panel between letters (`finder::holds`).
    finder_held: Option<finder::Held>,
    /// What the panel's search is for: the text typed, trimmed.
    finder_query: String,
    /// Results whose messages were asked for, for their previews (`fill_hits`).
    finder_filled: HashSet<ThreadKey>,
    /// The search looks in Trash and Spam too (the panel's "Trash and Spam" switch): the
    /// accounts are asked with `in:anywhere` (`finder::sent_query`). Off again once the
    /// search is cleared.
    search_anywhere: bool,
    /// The search has more results than the panel shows: it ends in "See all results".
    finder_more: bool,
    /// How many results the search has, added up from the accounts that said, and whether
    /// that is exact (false when any account could only estimate).
    finder_count: Option<(usize, bool)>,
    /// The accounts the search panel is set to search, when picked there; otherwise where
    /// the window is decides (`search_scope_here`).
    finder_scope: Option<Scope>,
    /// The accounts the search on screen looks in.
    search_scope: Scope,
    /// Counts All/Unread switches, to slide the highlight (0: never switched, no slide).
    filter_gen: usize,
    filter_switched: Option<std::time::Instant>,
    /// Sidebar sections folding or unfolding right now: when it started, and a number per
    /// fold (for its animation).
    folding: HashMap<&'static str, (std::time::Instant, usize)>,
    /// The same for labels folding the labels under them away and back, by fold key
    /// (`keyboard::TreeLabel::fold_key`).
    label_folding: HashMap<String, (std::time::Instant, usize)>,
    fold_gen: usize,
    /// The time between frames while something animates (measured: 60 Hz, 120 Hz…), and
    /// when the last frame was drawn.
    frame_interval: std::cell::Cell<f32>,
    /// The sidebar's footer's height as last laid out, for a docked reply's footer to meet
    /// it in one line.
    sidebar_foot: std::rc::Rc<std::cell::Cell<f32>>,
    last_frame: Option<std::time::Instant>,
    /// When the sidebar last started opening or closing (to keep the email still meanwhile).
    sidebar_toggled: Option<std::time::Instant>,
    /// The hidden sidebar, floating in from the window's edge (see `autohide`).
    peek: crate::autohide::Peek,
    /// The floating panel's left edge when it was docked: it slides to its place from there.
    docked_from: Option<f32>,
    /// The pointer is being watched for the hidden sidebar.
    watching_edge: bool,
    /// Full view: the sidebar and list were hidden by a double-click (or Return); this is
    /// whether each was open before, to put them back.
    focus_restore: Option<(bool, bool)>,
    /// The line over the list while mail is checked (`ui::LoadingLine`).
    checking_line: crate::ui::LoadingLine,
    /// The light on the Inbox zero horizon while an empty inbox is checked: only for a check
    /// that takes a while, so switching accounts never flashes it.
    zero_line: crate::ui::LoadingLine,
    /// The line under the reader's toolbar while its message loads.
    reader_line: crate::ui::LoadingLine,
    /// The line under the search panel's accounts while the server search runs.
    finder_line: crate::ui::LoadingLine,
    /// The number shown on the Dock icon.
    badge: Option<u32>,
    /// A page waiting to be printed (it is loaded into the print view first).
    print_pending: Option<String>,
    /// The print job last asked for, and the one whose page is still loading.
    print_job: u64,
    print_waiting: Option<u64>,
    /// What the print view says: a page has loaded, or its answer to `print::READY`.
    print_events: futures::channel::mpsc::UnboundedSender<PrintEvent>,
    /// Nimbra opens at login (read when Settings opens).
    login_item: bool,
    /// Rows picked with ⌘-click, Shift-click or ⌘A, for actions on several threads.
    picked: std::collections::BTreeSet<usize>,
    /// Select all with more of the mailbox still to load (`list::keep_selecting_all`): the
    /// mailbox, and how many were picked last, so a pick made meanwhile ends it.
    selecting_all: Option<(View, usize)>,
    /// How many rows each entry of the undo history covers (one, or a whole batch).
    history_groups: Vec<usize>,
    /// Threads snoozed or waiting for a reply, kept on this Mac.
    snoozed: Vec<Snooze>,
    /// The other signed-in accounts' snoozes (each with its account), for Snoozed,
    /// Reminders and the rows' chips. Read from their stores (`read_snoozed_elsewhere`).
    snoozed_elsewhere: Vec<Snooze>,
    /// Each other account's own snoozed list as its store has it, and how often it was
    /// changed here (a read from before a change is not taken).
    snoozed_away: HashMap<String, (u64, Vec<Snooze>)>,
    /// The shown account's offline queue is being read from its store, and how many of its
    /// changes were made by a catch-up since that was asked for.
    outbox_pending: Option<usize>,
    /// Counts changes put in other accounts' queues, so that a catch-up that found its
    /// queue empty does not forget one put there since.
    away_queued: u64,
    /// A mailbox clicked whose stored list is still being read (`mailbox::Opening`).
    opening: Option<mailbox::Opening>,
    /// Snoozed threads being brought back right now, by (thread id, account).
    waking: HashSet<ThreadKey>,
    /// Snoozes whose wake failed (offline, the server refusing): how often, and when to
    /// try again (`threads::wake_backoff`), by (thread id, account).
    wake_failures: HashMap<ThreadKey, (u32, std::time::Instant)>,
    /// Threads snoozed from a mailbox that keeps listing them (All Mail, Starred, a label,
    /// search results): what Undo puts back, as `Z` would for a row taken out.
    undo_in_place: Option<Vec<threads::InPlace>>,
    /// Where each mailbox's next page starts, when Gmail has more.
    next_pages: HashMap<View, String>,
    /// Mailboxes whose next page could not be loaded: not asked again until a refresh.
    more_failed: HashSet<View>,
    /// Threads whose content could not be loaded.
    body_failed: HashSet<ThreadKey>,
    loading_more: bool,
    /// Threads moved out of the inbox to a label, so Undo can take the label off again.
    moved: HashMap<String, String>,
    /// Threads moved out of a label to the inbox, with that label and the sender it
    /// unblocked (once known), so Undo puts the label back and blocks them again.
    left_label: HashMap<String, (String, Option<String>)>,
    /// Those of them whose move is still on its way: undone meanwhile, they go back once
    /// it is done (`leave_label`).
    leaving: HashSet<String>,
    /// A question waiting for a yes (delete forever, delete a label).
    confirm: Option<Ask>,
    /// What the label sheet is for.
    label_sheet: LabelSheet,
    /// The New label sheet's name field, while it is open.
    new_label: Option<Entity<TextInput>>,
    /// The label the sheet's label goes inside (its whole name), or none at the top.
    label_parent: Option<String>,
    /// The sheet's list of labels to nest it under is open.
    label_picking: bool,
    /// The colour picked in the label sheet (`#rrggbb`, `label_colors::PALETTE`), or none
    /// for the automatic one.
    label_color: Option<String>,
    /// Where a label made from All inboxes' sidebar goes, picked in the sheet: every
    /// account, or one; none elsewhere (the account shown, or the threads' own).
    label_account: Option<LabelAccounts>,
    _new_label_subscription: Option<gpui::Subscription>,
    /// What each item of the open Move to menu does.
    move_targets: Vec<MoveTarget>,
    /// A thread to open once it appears in the list (from a clicked notification or a
    /// search result).
    open_when_listed: Option<mailbox::Wanted>,
    /// The search result that was clicked, until the results it belongs to are listed.
    search_opened: Option<Mail>,
    /// A background fetch of thread contents is running.
    prefetching: bool,
    /// The encrypted on-disk mail store, once opened (real mail only).
    store: Option<Arc<crate::store::Store>>,
    /// Where the new-mail check reads Gmail's change feed from; `None` until its first
    /// look, which only takes stock and notifies about nothing.
    notify_from: Option<String>,
    /// Per mailbox (by store record name): the change-feed point its listing is current
    /// to, so a refresh only fetches what changed since.
    synced_to: HashMap<String, String>,
    /// Sidebar counts per label id: (unread threads still in the inbox, total threads for Drafts).
    counts: HashMap<String, (u32, u32)>,
    /// The user's own Gmail labels, shown in the sidebar.
    labels: Vec<mail::Label>,
    /// The check for mail that is running, and what it is for (see `fetching`).
    checks: Checks,
    /// The search field in the sidebar, and the query the results are for.
    search: Entity<TextInput>,
    query: String,
    _search_events: gpui::Subscription,
    /// The toolbar button under the mouse (what it does, its shortcut). Shown in the strip
    /// above an email in the original view, where a floating tooltip would be hidden
    /// behind the native web view.
    hint: Option<(&'static str, SharedString)>,
    /// Where a row's right-click menu opens (window coordinates), and what its items do.
    menu_at: (f32, f32),
    row_actions: Vec<RowAction>,
    /// How wide each message header's sender address could be when last drawn, by
    /// window, thread and message, so the address is cut with "…" to fit.
    address_room: std::rc::Rc<std::cell::RefCell<HashMap<String, f32>>>,
    /// Sidebar sections showing their hidden mailboxes for now.
    revealing: Vec<&'static str>,
    /// What each item of the open ⋯ menu does, in order.
    more_actions: Vec<menus::MoreAction>,
    /// The window the ⋯ menu was last opened in (the main one or a message's own).
    more_from: Option<gpui::AnyWindowHandle>,
    /// What the open menu, the snooze panel and the label sheet were opened for. A refresh
    /// can move or remove rows under each, so they check before acting (see `still_meant`).
    menu_for: Option<MeantFor>,
    palette_for: Option<MeantFor>,
    label_for: Option<MeantFor>,
    /// Those threads go into it rather than only taking it (made from Move to).
    label_moves: bool,
    /// The Add account sheet (an address that is not Gmail), when it is open.
    account_sheet: Option<AccountSheet>,
    conversion_pending: bool,
    /// Text selected in the reader.
    reader_selection: Option<ReaderSelection>,
    /// The reader's text blocks as last drawn, to find the one under the pointer while
    /// selecting.
    reader_layouts: std::rc::Rc<std::cell::RefCell<Vec<(usize, gpui::TextLayout)>>>,
    /// The link under the pointer in a reader: where, the text block it is in, and where it
    /// goes (`link_peek`).
    link_peek: Option<(selection::Place, usize, String)>,
    /// The labels the open menu lists, as it lists them.
    menu_labels: Vec<mail::Label>,
    /// When Gmail was last asked for the label list, and for which connection
    /// (`account_gen`): labels are made and renamed in other places too.
    labels_asked: Option<(std::time::Instant, u64)>,
    /// When Gmail was last asked for each account's "Send mail as" addresses (by account
    /// id), to keep its aliases in step (`refresh_send_as`).
    send_as_asked: HashMap<String, std::time::Instant>,
    /// The "Undo" pill shown after a thread is removed, in a window of its own so it
    /// floats above the email's web view; `undo_gen` restarts its timer.
    undo_window: Option<menus::Floating<UndoToast>>,
    /// The pill in `undo_window` is a message's being sent: it turns into "Sent".
    undo_sending: bool,
    undo_gen: usize,
    /// The main window's frame, kept from the last draw, to place pop-ups without a window.
    frame: Option<gpui::Bounds<gpui::Pixels>>,
    /// Each message window's frame and display, kept as it is drawn and moved, for the
    /// notices of what is done there.
    window_frames:
        HashMap<gpui::AnyWindowHandle, (gpui::Bounds<gpui::Pixels>, Option<gpui::DisplayId>)>,
    /// The toolbar menu's own window, while it is open.
    menu_window: Option<gpui::WindowHandle<MenuPopup>>,
    /// The menu drawn in the window that opened it on Linux (the main one or a message
    /// window), where (design points), and that window, in place of `menu_window`
    /// (`menus::NOTICES_IN_WINDOW`).
    menu_inline: Option<(
        gpui::Entity<MenuPopup>,
        menus::Bounds4,
        gpui::AnyWindowHandle,
    )>,
    /// Where the keyboard goes back to when that menu goes (its search took it).
    menu_focus_back: Option<FocusHandle>,
    /// The Aa button's popover (`text_size.rs`), while it is open, and the message whose
    /// button opened it.
    text_size_window: Option<gpui::WindowHandle<text_size::TextSizePopup>>,
    text_size_for: Option<usize>,
    /// When the popover last closed itself, so the click on its button that closed it does
    /// not open it again.
    text_size_dismissed: Option<std::time::Instant>,
    /// Where each message's Aa button is drawn.
    text_size_anchors: text_size::Anchors,
    /// The Snooze menu, while it is open (`snooze_menu.rs`).
    snooze_window: Option<gpui::WindowHandle<SnoozeMenu>>,
    /// Where the reader's Snooze button's menu drops from (its bottom-left), as last drawn.
    snooze_anchor: std::rc::Rc<std::cell::Cell<Option<gpui::Point<gpui::Pixels>>>>,
    /// The open Snooze menu's "Only if nobody replies" switch (off in each new menu, kept
    /// while it goes between its list and its calendar).
    snooze_alert: bool,
    /// The time a day picked in the Snooze menu's calendar comes back at (hour, minute).
    snooze_time: (u32, u32),
    /// The day last picked in the snooze calendar, while the menu is open.
    snooze_day: Option<chrono::NaiveDate>,
    /// Where the keyboard was in the Snooze menu's calendar as it changed (its month or its
    /// hours open the menu again), if a key had moved it there.
    snooze_keys: Option<snooze_menu::Stop>,
    /// NIMBRA_SCREEN=snooze opens the Snooze menu once the window is drawn, and
    /// snooze-time its calendar with the hours open (screenshots).
    snooze_on_start: Option<bool>,
    /// NIMBRA_SCREEN=send-later (false) or send-later-date (true): Send later's menu, or its
    /// calendar, over a new message (screenshots).
    send_later_on_start: Option<bool>,
    /// NIMBRA_SCREEN=shortcuts opens the shortcuts sheet once the window is drawn.
    shortcuts_on_start: bool,
    /// NIMBRA_SCREEN=more: the reading pane's ⋯ menu opens once the window is up.
    more_on_start: bool,
    /// The open toolbar menu, if any.
    menu: Option<Menu>,
    /// The menu a click outside just closed, and when. Lets a click on the menu's own
    /// button close it instead of closing and instantly reopening it.
    menu_dismissed: Option<(Menu, std::time::Instant)>,
    /// The reader a right-click opened the Copy menu in, and its window.
    copy_from: Option<(selection::Place, gpui::AnyWindowHandle)>,
    /// Where the composer's From button is, in its window: left and bottom, for its menu.
    from_anchor: std::rc::Rc<std::cell::Cell<(f32, f32)>>,
    /// Where the Label, Move to and ⋯ buttons are in each window (left, bottom, right), as
    /// last drawn, so their menus open under them wherever the toolbar puts them.
    menu_anchors: menus::Anchors,
    /// "Show original": the message's own HTML in a web view instead of the native reader.
    original: bool,
    /// The conversation `original` was turned on for, to show a search's words only its
    /// quoted history has (`open_found`); it goes off again when another opens.
    original_for_found: Option<ThreadKey>,
    /// Remote images allowed in the web view for the open thread. On by default; the
    /// strip above the message can block them.
    original_images: bool,
    /// The conversation whose images the reader shows or hides against Settings
    /// (`Settings::reader_images`), by its strip's button: by `original_thread`, and
    /// whether they are shown.
    reader_images_in: Option<(String, bool)>,
    /// The open thread's emails in their own formatting, one web view per open message.
    mail_views: crate::mail_views::MailViews,
    /// The hidden web view that print jobs are laid out in, always light.
    print_view: Option<HtmlView>,
    /// The thread the original view last showed, so another starts with its own images
    /// setting.
    html_shown: Option<String>,
    /// The messages whose quoted history is shown ("•••"), by key (`message_key`).
    history_shown: HashSet<String>,
    /// The long plain-text messages shown whole ("Show the whole message"), by key
    /// (`message_key`); the others show their first `reading::SHOWN_CHARS`.
    whole_shown: HashSet<String>,
    /// The message being written, if the composer is open: the one of the desk in use
    /// (`desk.rs`), the window it belongs to being `desk_at`.
    compose: Option<Composer>,
    /// The window the desk in use belongs to (`None`: the main window).
    desk_at: Option<gpui::AnyWindowHandle>,
    /// The window of those with a desk that has the keyboard, whose desk is in use
    /// whenever no other is for a moment.
    desk_focus: Option<gpui::AnyWindowHandle>,
    /// The other windows' desks.
    desks: Vec<desk::Desk>,
    /// What watches each window with a desk becoming the active one.
    desk_watch: Vec<(Option<gpui::AnyWindowHandle>, gpui::Subscription)>,
    /// How many `on_desk` calls are under way, one inside another.
    desk_depth: u32,
    /// Focus to hand over on the next frame (set where no window is at hand).
    pending_focus: Option<FocusHandle>,
    /// The list's Unread filter.
    unread_only: bool,
    attachments_only: bool,
    /// Switched to Unread with a thread open that was read already: that thread, which is
    /// then not listed there (the open thread otherwise stays listed once read).
    unread_left_out: Option<ThreadKey>,
    /// The thread open before switching to Unread, and the one Unread opened in its place
    /// (`None`: none, nothing unread): back in All, the first is open again unless another
    /// was opened meanwhile.
    unread_return: Option<(ThreadKey, Option<ThreadKey>)>,
    /// What took each cleared thread out of the list, so undo can reverse it.
    removed_by: HashMap<String, mail::Change>,
    config: Option<gmail::Config>,
    /// Microsoft's sign-in (Outlook.com, Microsoft 365), when it is set up on this Mac.
    microsoft: Option<crate::microsoft::Config>,
    connection: Option<Arc<mail::Client>>,
    /// Shown in the sidebar footer.
    account: SharedString,
    me_initials: SharedString,
    /// The account's Google profile photo, shown in place of the initial.
    photos: HashMap<String, Arc<gpui::Image>>,
    /// Sender pictures, in place of initials (`pictures`).
    pictures: pictures::Pictures,
    /// What Google answered about each account's photo, once it has.
    photo_answers: HashMap<String, PhotoAnswer>,
    /// The accounts whose photo was asked for this session.
    photos_asked: HashSet<String>,
    /// Apple Contacts (`apple_contacts`), and the watch on it while it may be read.
    apple: apple_contacts::AppleContacts,
    apple_watch: Option<crate::system_contacts::ChangeWatch>,
    /// Coming to the front checks Apple Contacts' access (set up with the first frame).
    _activation: Option<gpui::Subscription>,
    /// Keeps `frame` and `display` current as the window moves (set up with the first
    /// frame): a move alone draws nothing, and the notices are placed by them.
    _placement: Option<gpui::Subscription>,
    /// The accounts with a picture the user chose (Settings › Accounts, the × on a chosen
    /// picture removes it).
    chosen_photos: HashSet<String>,
    /// Why the picture last chosen for an account (its id) was not taken, shown under it in
    /// Settings › Accounts.
    picture_error: Option<(String, SharedString)>,
    /// What an action on an account (its id) in Settings › Accounts goes on to do elsewhere.
    account_hint: Option<(String, SharedString)>,
    /// A short message shown at the bottom of the window (errors, hints).
    notice: Option<SharedString>,
    mails: Vec<Mail>,
    done: Vec<bool>,
    history: Vec<usize>,
    selected: usize,
    /// The command palette (⌘K) or Move to (V) is open (`palette.rs`).
    palette: bool,
    palette_sel: usize,
    palette_mode: palette::PaletteMode,
    palette_input: Entity<TextInput>,
    _palette_events: gpui::Subscription,
    /// What the bar lists for the words in it.
    palette_rows: Vec<palette::PaletteRow>,
    palette_scroll: gpui::ScrollHandle,
    /// What a row picked runs once the keyboard is back on the mail (an action, a menu).
    palette_after: Option<PaletteAfter>,
    /// The labels moved to lately, newest first, by (account, label id).
    recent_moves: Vec<(String, String)>,
    dark: bool,
    sidebar_open: bool,
    /// Which pane Up, Down, Enter and Escape act in.
    pane: Pane,
    /// The sidebar row the keyboard is on (in `keyboard::Sidebar::rows`).
    sidebar_cursor: usize,
    /// The sidebar was hidden and came in for the keyboard: it goes again when left.
    sidebar_for_keys: bool,
    /// What the window is too narrow for (`list::Narrow`), as of the last frame.
    narrow: Narrow,
    /// The window grew too narrow for the docked sidebar and sent it away: it docks again
    /// once there is room.
    sidebar_narrowed: bool,
    /// The far end of a Shift-arrow pick (a thread's index).
    pick_end: Option<usize>,
    /// No split: the list lights the row under the keyboard's cursor (`selected`) only once
    /// the keyboard has moved to it; until then no row is lit and nothing is acted on.
    list_cursor: bool,
    /// The next frame scrolls the list to the open thread (or the pick's end), or the
    /// sidebar to its cursor: set when the keyboard moves them.
    reveal_row: std::rc::Rc<std::cell::Cell<bool>>,
    reveal_cursor: std::rc::Rc<std::cell::Cell<bool>>,
    /// The shortcuts window (?), while it is open.
    shortcuts_window: Option<gpui::WindowHandle<ShortcutsSheet>>,
    /// What the conversation is scrolled to, for Space.
    reader_scroll: gpui::ScrollHandle,
    /// Whether it is scrolling, for its emails (`mail_views::Scrolled`).
    reader_scrolled: crate::mail_views::Scrolled,
    /// A search opened the conversation: the reader scrolls to the first word it found, once
    /// it is drawn (`reading::found_mark`).
    found_scroll: std::rc::Rc<std::cell::Cell<bool>>,
    /// The message list: shown or hidden, its width, and an in-progress resize
    /// (mouse x at the start, width at the start).
    list_open: bool,
    list_width: f32,
    /// No split and row density (`list_look.rs`).
    look: crate::list_look::ListLook,
    /// Where the composer opens, as last left (`composer_place.rs`).
    composer_place: crate::composer_place::ComposerPlace,
    /// The swipes' actions (Settings › General), and the row being swiped (`swiping.rs`).
    swipes: crate::swipe::Swipes,
    /// The desktop's own sidebar preferences (`sidebar_prefs`).
    pub(super) sidebar_prefs: crate::sidebar_prefs::SidebarPrefs,
    swiping: swiping::Swiping,
    list_grab: Option<(f32, f32)>,
    /// Dragging the sidebar's right edge: where the pointer started, and the width then.
    sidebar_grab: Option<(f32, f32)>,
    /// When the list was last shown or hidden, to animate it and restart the animation.
    list_toggled: Option<std::time::Instant>,
    list_gen: usize,
    /// Pull to refresh: the list's scroll position, how far it has been pulled past the
    /// top, and whether the current trackpad gesture started at the top.
    list_scroll: gpui::ScrollHandle,
    sidebar_scroll: gpui::ScrollHandle,
    /// When each mailbox was last checked, by its record.
    checked: HashMap<String, Asked>,
    /// When the sidebar's counts were last fetched (131 units, with 8 labels).
    counted: Option<Asked>,
    /// How often the change feeds have brought something.
    feed_changes: u64,
    /// When each account's sidebar counts were last changed here: older answers are dropped.
    tally: crate::tally::Tally,
    /// The open mailbox has to be brought up to date from the shown account's change feed,
    /// and that has not been done yet: it was busy loading, a message was being written, or
    /// the account was only just opened. Kept until it is done, so no new mail is left out.
    sync_owed: bool,
    /// The mailboxes whose next page is known, or known not to exist.
    paged: HashSet<View>,
    /// The search panel's results, kept scrolled to the highlighted one.
    finder_scroll: gpui::ScrollHandle,
    /// The search panel's row of accounts, scrolled sideways when they do not fit, a press
    /// on it that may drag it, and whether the last press did (then letting go picks nothing).
    finder_scope_scroll: gpui::ScrollHandle,
    /// A row of account pills being dragged sideways (Search's, the label sheet's), by its
    /// id; and whether the last press dragged it, which then picks nothing.
    pill_drag: Option<(&'static str, crate::drag_scroll::DragScroll)>,
    pill_dragged: bool,
    /// The label sheet's row of accounts, scrolled sideways.
    label_account_scroll: gpui::ScrollHandle,
    pull: f32,
    pull_armed: bool,
    /// The indicator settling after release: (from height, to height). `pull_gen` restarts it.
    pull_anim: Option<(f32, f32, std::time::Instant)>,
    pull_gen: usize,
    /// The indicator is held open while the refresh it started is running.
    pull_hold: bool,
    /// The strip is closing after a finished check: it says "Done" on the way up.
    pull_done: bool,
    /// Bumped on every toggle / reload so the matching animation replays.
    reload_gen: usize,
    /// Remote images the user asked to load, by URL. Nothing is fetched before that.
    images: HashMap<String, Arc<gpui::Image>>,
    image_requests: HashSet<String>,
    /// Threads visited before / after the current one, for the back and forward buttons.
    back: Vec<usize>,
    forward: Vec<usize>,
}

impl Nimbra {
    /// Lets go of what lives in the main window before it closes to the tray (Linux, where
    /// a window cannot be hidden, `tray`): a menu, a docked composer (saved to Drafts, as
    /// its close button does) and the web views. They are made again when the window is
    /// opened again around this app; the mail, the accounts and their checks go on.
    #[cfg(target_os = "linux")]
    pub(crate) fn leave_window(&mut self, cx: &mut Context<Self>) {
        self.close_menu_window(cx);
        if self.compose.is_some() {
            self.close_compose(cx);
        }
        self.mail_views.clear();
        self.editor = None;
        self.editor_ready = false;
        self.editor_shown = None;
    }
}

impl Nimbra {
    pub fn new(cx: &mut Context<Self>) -> Self {
        // NIMBRA_SCREEN=palette|zero and NIMBRA_THEME=light open the sample data in a given
        // state, which is handy for screenshots. NIMBRA_DEMO=1 forces the sample data.
        let screen = std::env::var("NIMBRA_SCREEN").unwrap_or_default();
        let sample = !screen.is_empty() || std::env::var_os("NIMBRA_DEMO").is_some();
        // Tests never sign in: `oauth.env` in the home folder must not take them out of the
        // sample.
        let config = if sample || cfg!(test) {
            None
        } else {
            gmail::Config::load()
        };
        // Sample copies show both sign-in buttons, as a release build does: Microsoft's own
        // setting when it is there, otherwise a placeholder (signing in with it fails).
        let microsoft = crate::microsoft::Config::load().or_else(|| {
            sample
                .then(|| crate::microsoft::Config::new(crate::microsoft::Config::PLACEHOLDER))
                .flatten()
        });
        let (mail_views, mail_events) = crate::mail_views::MailViews::new();
        let (print_events, print_incoming) = futures::channel::mpsc::unbounded();
        let (wake_pictures, pictures_noted) = futures::channel::mpsc::unbounded();
        let mut settings = crate::settings::load();
        // A switch to JMAP that a quit or crash cut short: the account it left behind goes.
        if !sample {
            add_account::finish_interrupted_switch(&settings);
        }
        crate::ui::set_zoom_to_fit(settings.zoom(), cx);
        crate::usage::opened(settings.usage_counts);
        // Screenshots show the sample account with signatures of its own.
        if !screen.is_empty() && settings.accounts.is_empty() && settings.signatures.is_empty() {
            sample_signatures(&mut settings);
        }
        // Without Google's sign-in set up, an account with its own servers still opens: the
        // sample mail is only for when there is nothing else to show.
        let demo = sample
            || (config.is_none()
                && !settings
                    .accounts
                    .iter()
                    .any(|a| a.kind() != AccountKind::Gmail));
        let mails = if demo { inbox() } else { Vec::new() };
        // Sample data never asks the network or the real store for pictures.
        let picture_lookup: Arc<dyn pictures::Lookup> = if demo {
            Arc::new(pictures::Sample(
                std::env::var_os("NIMBRA_PICTURES").map(std::path::PathBuf::from),
            ))
        } else {
            Arc::new(pictures::Kept::default())
        };
        let zero = screen == "zero";
        let search = cx.new(|cx| {
            TextInput::translated(
                cx,
                || t!("app-search-placeholder"),
                Theme::dark().text3,
                Theme::dark().violet,
            )
        });
        let search_events = cx.subscribe(&search, |this, _, event: &InputEvent, cx| match event {
            InputEvent::Enter => this.run_search(cx),
            // Down or Tab hands the keyboard back to the list.
            InputEvent::Down | InputEvent::Tab => {
                this.pending_focus = Some(this.focus.clone());
                cx.notify();
            }
            _ => {}
        });
        let finder = cx.new(|cx| {
            TextInput::translated(
                cx,
                || t!("app-finder-placeholder"),
                Theme::dark().text3,
                Theme::dark().violet,
            )
        });
        let finder_events = cx.subscribe(&finder, |this, _, event: &InputEvent, cx| match event {
            InputEvent::Changed => this.finder_changed(cx),
            InputEvent::Tab if this.several_accounts() => this.step_scope(1, cx),
            InputEvent::BackTab if this.several_accounts() => this.step_scope(-1, cx),
            InputEvent::Down | InputEvent::Tab => this.finder_step(1, cx),
            InputEvent::Up => this.finder_step(-1, cx),
            InputEvent::Enter => this.finder_open_selected(cx),
            InputEvent::BackspaceAtStart => this.drop_place(cx),
            InputEvent::AltTab => this.toggle_anywhere(cx),
            _ => {}
        });
        let palette_input = cx.new(|cx| {
            TextInput::translated(
                cx,
                || t!("app-palette-placeholder"),
                Theme::dark().text3,
                Theme::dark().violet,
            )
        });
        let palette_events =
            cx.subscribe(
                &palette_input,
                |this, _, event: &InputEvent, cx| match event {
                    InputEvent::Changed => this.palette_changed(cx),
                    InputEvent::Down | InputEvent::Tab => this.palette_step(1, cx),
                    InputEvent::Up | InputEvent::BackTab => this.palette_step(-1, cx),
                    InputEvent::Enter => this.run_palette(cx),
                    InputEvent::BackspaceAtStart => this.palette_back(cx),
                    InputEvent::Blur | InputEvent::AltTab => {}
                },
            );
        // As it was left. NIMBRA_SIDEBAR=closed or open overrides that (screenshots).
        let sidebar_open = match std::env::var("NIMBRA_SIDEBAR").as_deref() {
            Ok("closed") => false,
            Ok("open") => true,
            _ => !settings.sidebar_auto_hide,
        };
        // As it was last dragged to; NIMBRA_LIST_WIDTH=<px> overrides it (screenshots).
        let list_width = std::env::var("NIMBRA_LIST_WIDTH")
            .ok()
            .and_then(|v| v.parse::<f32>().ok())
            .unwrap_or(settings.list_width)
            .clamp(LIST_MIN, LIST_MAX);
        let mut this = Self {
            inbox_saved_empty: false,
            all_inboxes_whole: false,
            all_inboxes_saved_empty: false,
            all_inboxes_reached: false,
            all_next: HashMap::new(),
            every_reached: HashMap::new(),
            shifted: HashSet::new(),
            other_stores: HashMap::new(),
            dbs: HashMap::new(),
            fills: HashMap::new(),
            paced_fills: HashSet::new(),
            fill_ready: false,
            watching_fills: false,
            bars: HashMap::new(),
            downloaded: None,
            page_failures: 0,
            check_failures: 0,
            away_waiting: HashSet::new(),
            inboxes_saved_empty: HashMap::new(),
            keychain: Underway::default(),
            keychain_slow: false,
            arrival: None,
            sky: None,
            sky_timer: None,
            zero_seen: None,
            files_asked: HashSet::new(),
            files_asking: HashSet::new(),
            day_ends: None,
            day_timer: None,
            finder_open: false,
            finder,
            _finder_events: finder_events,
            finder_hits: Vec::new(),
            finder_people: Vec::new(),
            finder_places: Vec::new(),
            finder_complete: None,
            finder_place: None,
            search_total: None,
            server_search: None,
            search_words: Vec::new(),
            finder_index: None,
            finder_sel: 0,
            finder_gen: 0,
            finder_coming: finder::Coming::default(),
            finder_held: None,
            finder_query: String::new(),
            finder_filled: HashSet::new(),
            search_anywhere: false,
            finder_more: false,
            finder_count: None,
            finder_scope: None,
            search_scope: Scope::All,
            search,
            query: String::new(),
            _search_events: search_events,
            focus: cx.focus_handle(),
            status: if demo {
                Status::Demo
            } else {
                Status::SignedOut
            },
            // NIMBRA_MAILBOX=sent (or starred, snoozed, scheduled, drafts, done, all, important, spam, trash,
            // or a Split Inbox tab: primary, updates, promotions, social) opens that mailbox first.
            mailbox: match std::env::var("NIMBRA_MAILBOX").as_deref() {
                Ok("starred") => View::Starred,
                Ok("snoozed") => View::Snoozed,
                Ok("reminders") => View::Reminders,
                Ok("drafts") => View::Drafts,
                Ok("sent") => View::Sent,
                Ok("done") => View::Done,
                Ok("all") => View::AllMail,
                Ok("important") => View::Important,
                Ok("spam") => View::Spam,
                Ok("trash") => View::Trash,
                Ok("scheduled") => View::Scheduled,
                Ok("primary") => View::Primary,
                Ok("updates") => View::Updates,
                Ok("promotions") => View::Promotions,
                Ok("social") => View::Social,
                _ => View::Inbox,
            },
            cache: HashMap::new(),
            prefetching: false,
            open_when_listed: None,
            search_opened: None,
            account_id: String::new(),
            account_gen: 0,
            offline: false,
            outbox: Outbox::default(),
            retrying: false,
            retry_gen: 0,
            catching_up: HashSet::new(),
            stuck: HashMap::new(),
            catch_up_said: HashMap::new(),
            queue: Vec::new(),
            sends: Vec::new(),
            assistant_held: None,
            assistant_serial: 0,
            assistants_connected: Vec::new(),
            stranded: Vec::new(),
            homeless: HashMap::new(),
            steps: Steps::default(),
            turns: crate::turns::Turns::default(),
            gathering: None,
            labelling: None,
            must_show: None,
            saves: Underway::default(),
            writes: Underway::default(),
            changing: Underway::default(),
            kept_unread: None,
            read_on_load: None,
            attachment_busy: HashMap::new(),
            attachment_saved: HashMap::new(),
            attachment_files: HashMap::new(),
            invites: HashMap::new(),
            rsvp_sent: HashMap::new(),
            save_to: crate::saving::load(),
            notice_window: None,
            suggest_window: None,
            contacts_scans: HashSet::new(),
            update_ready: crate::update::staged(),
            update_available: None,
            restart_for_update: false,
            just_updated: None,
            busy_tries: 0,
            busy_since: None,
            busy_slow: false,
            cooldowns: HashMap::new(),
            counting_down: false,
            first_sync: None,
            unlisted_tries: 0,
            unlisted_waiting: false,
            update_checking: false,
            update_progress: None,
            update_window: None,
            update_window_for: None,
            update_status: None,
            notice_shown: None,
            notice_action: None,
            notice_gen: 0,
            focus_restore: None,
            sidebar_toggled: None,
            peek: crate::autohide::Peek::new(),
            docked_from: None,
            watching_edge: false,
            frame_interval: std::cell::Cell::new(1. / 60.),
            sidebar_foot: Default::default(),
            last_frame: None,
            folding: HashMap::new(),
            label_folding: HashMap::new(),
            filter_gen: 0,
            filter_switched: None,
            fold_gen: 0,
            checking_line: Default::default(),
            zero_line: crate::ui::LoadingLine::patient(Duration::from_millis(700)),
            reader_line: Default::default(),
            finder_line: Default::default(),
            badge: None,
            print_pending: None,
            print_job: 0,
            print_waiting: None,
            print_events,
            login_item: false,
            picked: Default::default(),
            selecting_all: None,
            history_groups: Vec::new(),
            snoozed: Vec::new(),
            snoozed_elsewhere: Vec::new(),
            snoozed_away: HashMap::new(),
            outbox_pending: None,
            away_queued: 0,
            opening: None,
            waking: HashSet::new(),
            wake_failures: HashMap::new(),
            undo_in_place: None,
            next_pages: HashMap::new(),
            more_failed: HashSet::new(),
            body_failed: HashSet::new(),
            loading_more: false,
            moved: HashMap::new(),
            left_label: HashMap::new(),
            leaving: HashSet::new(),
            confirm: None,
            label_sheet: LabelSheet::New { apply: true },
            new_label: None,
            label_parent: None,
            label_color: None,
            label_picking: false,
            label_account: None,
            _new_label_subscription: None,
            move_targets: Vec::new(),
            editor: None,
            editor_failed: false,
            editor_ready: false,
            editor_painted: false,
            editor_shown: None,
            editor_theme: None,
            editor_focus: cx.focus_handle(),
            ask_focus: cx.focus_handle(),
            editor_keys: false,
            settings,
            settings_window: None,
            calendar_open: false,
            calendar_panel: None,
            message_windows: Vec::new(),
            pending_notes: Vec::new(),
            others: HashMap::new(),
            account_unread: HashMap::new(),
            unread_elsewhere: HashMap::new(),
            tallies_kept: HashMap::new(),
            every_labels: Vec::new(),
            account_labels: HashMap::new(),
            restore_place: crate::place::load(),
            place_saved: None,
            place_waiting: false,
            account_counts: HashMap::new(),
            compose_host: None,
            desk_at: None,
            desk_focus: None,
            desks: Vec::new(),
            desk_watch: Vec::new(),
            desk_depth: 0,
            format_hint: None,
            compose_detached: false,
            compose_home: None,
            compose_ask: false,
            compose_ask_at: None,
            ask_return: None,
            modal_shown: false,
            modal_return: None,
            editor_window: None,
            editor_origin: Default::default(),
            editor_picture: None,
            editor_pictures_dropped: Vec::new(),
            signature_choices: Vec::new(),
            from_choices: Vec::new(),
            copied: None,
            copy_hover: HashMap::new(),
            chip_sizes: Default::default(),
            parked: Vec::new(),
            parked_due: Default::default(),
            parked_timer: 0,
            composer_serial: 0,
            scheduled: Vec::new(),
            sending_scheduled: HashSet::new(),
            scheduled_away: HashMap::new(),
            scheduled_drafts: HashMap::new(),
            scheduled_fetching: HashSet::new(),
            waiting_shown: Vec::new(),
            undo_unscheduled: None,
            rescheduling: None,
            schedule_watch: false,
            details: None,
            folds: Default::default(),
            drafts_ready: HashMap::new(),
            drafts_fetching: Default::default(),
            draft_wanted: None,
            closed_drafts: Vec::new(),
            hidden_drafts: HashMap::new(),
            discarding: HashSet::new(),
            saved_drafts: HashMap::new(),
            pruned: HashMap::new(),
            fold_heights: Default::default(),
            fold_line: std::rc::Rc::new(std::cell::Cell::new(53.)),
            fold_lead: Default::default(),
            opened_elsewhere: HashMap::new(),
            revealed: Default::default(),
            opened: None,
            display: None,
            pending: Default::default(),
            store: None,
            notify_from: None,
            synced_to: HashMap::new(),
            counts: HashMap::new(),
            labels: Vec::new(),
            checks: Checks::default(),
            hint: None,
            menu_at: (0., 0.),
            row_actions: Vec::new(),
            more_actions: Vec::new(),
            more_from: None,
            revealing: Vec::new(),
            address_room: Default::default(),
            menu_for: None,
            palette_for: None,
            label_for: None,
            label_moves: false,
            menu_labels: Vec::new(),
            labels_asked: None,
            send_as_asked: HashMap::new(),
            account_sheet: None,
            conversion_pending: false,
            reader_selection: None,
            reader_layouts: Default::default(),
            link_peek: None,
            menu_window: None,
            menu_inline: None,
            menu_focus_back: None,
            text_size_window: None,
            text_size_for: None,
            text_size_dismissed: None,
            text_size_anchors: Default::default(),
            snooze_window: None,
            snooze_anchor: Default::default(),
            snooze_alert: false,
            snooze_time: (9, 0),
            snooze_day: None,
            snooze_keys: None,
            shortcuts_on_start: screen == "shortcuts",
            more_on_start: screen == "more",
            send_later_on_start: match screen.as_str() {
                "send-later" => Some(false),
                "send-later-date" => Some(true),
                _ => None,
            },
            snooze_on_start: match screen.as_str() {
                "snooze" => Some(false),
                "snooze-time" => Some(true),
                _ => None,
            },
            undo_window: None,
            undo_sending: false,
            undo_gen: 0,
            frame: None,
            window_frames: HashMap::new(),
            menu: None,
            menu_dismissed: None,
            copy_from: None,
            from_anchor: Default::default(),
            menu_anchors: Default::default(),
            original: false,
            original_for_found: None,
            original_images: true,
            reader_images_in: None,
            mail_views,
            html_shown: None,
            history_shown: HashSet::new(),
            whole_shown: HashSet::new(),
            print_view: None,
            compose: None,
            pending_focus: None,
            unread_only: false,
            attachments_only: false,
            unread_left_out: None,
            unread_return: None,
            removed_by: HashMap::new(),
            config,
            microsoft,
            connection: None,
            account: if demo {
                "Luan Gjokaj".into()
            } else {
                "Gmail".into()
            },
            me_initials: if demo { "LG".into() } else { "ME".into() },
            photos: HashMap::new(),
            pictures: pictures::Pictures::new(picture_lookup, Some(wake_pictures)),
            photo_answers: HashMap::new(),
            photos_asked: HashSet::new(),
            apple: if demo {
                apple_contacts::sample()
            } else {
                apple_contacts::AppleContacts::new(
                    crate::system_contacts::status(),
                    apple_contacts::load_on(),
                )
            },
            apple_watch: None,
            _activation: None,
            _placement: None,
            chosen_photos: HashSet::new(),
            picture_error: None,
            account_hint: None,
            notice: None,
            done: vec![zero; mails.len()],
            history: if zero {
                (0..mails.len()).collect()
            } else {
                Vec::new()
            },
            // NIMBRA_OPEN=<row> opens that thread first (screenshots).
            selected: std::env::var("NIMBRA_OPEN")
                .ok()
                .and_then(|v| v.parse::<usize>().ok())
                .filter(|i| *i < mails.len())
                .unwrap_or(0),
            mails,
            palette: false,
            palette_sel: 0,
            palette_mode: palette::PaletteMode::Commands,
            palette_input,
            _palette_events: palette_events,
            palette_rows: Vec::new(),
            palette_scroll: gpui::ScrollHandle::new(),
            palette_after: None,
            recent_moves: Vec::new(),
            dark: std::env::var("NIMBRA_THEME").as_deref() != Ok("light"),
            list_open: std::env::var("NIMBRA_LIST").as_deref() != Ok("closed"),
            list_width,
            look: crate::list_look::load(),
            composer_place: crate::composer_place::load(),
            swipes: crate::swipe::load(),
            sidebar_prefs: crate::sidebar_prefs::load(),
            swiping: Default::default(),
            list_grab: None,
            sidebar_grab: None,
            list_toggled: None,
            list_gen: 0,
            list_scroll: gpui::ScrollHandle::new(),
            sidebar_scroll: gpui::ScrollHandle::new(),
            checked: HashMap::new(),
            counted: None,
            feed_changes: 0,
            tally: crate::tally::Tally::default(),
            sync_owed: false,
            paged: HashSet::new(),
            finder_scroll: gpui::ScrollHandle::new(),
            finder_scope_scroll: gpui::ScrollHandle::new(),
            pill_drag: None,
            pill_dragged: false,
            label_account_scroll: gpui::ScrollHandle::new(),
            pull: 0.,
            pull_armed: false,
            pull_anim: None,
            pull_gen: 0,
            pull_hold: false,
            pull_done: false,
            sidebar_open,
            pane: Pane::List,
            sidebar_cursor: 0,
            sidebar_for_keys: false,
            narrow: Narrow::default(),
            sidebar_narrowed: false,
            pick_end: None,
            list_cursor: false,
            reveal_row: Default::default(),
            reveal_cursor: Default::default(),
            shortcuts_window: None,
            reader_scroll: gpui::ScrollHandle::new(),
            reader_scrolled: Default::default(),
            found_scroll: Default::default(),
            reload_gen: 0,
            images: HashMap::new(),
            image_requests: HashSet::new(),
            back: Vec::new(),
            forward: Vec::new(),
        };
        // The sample's scheduled messages, so Scheduled shows.
        if this.is_demo() {
            this.seed_sample_scheduled();
            // Opened in Scheduled (NIMBRA_MAILBOX): on its first message.
            if this.in_scheduled() {
                this.selected = this.visible().first().copied().unwrap_or(0);
            }
        }
        // NIMBRA_SCREEN=scheduled-toast: the notice Send later shows, with its View.
        if screen == "scheduled-toast" {
            this.notice = Some(
                outgoing::scheduled_notice(&long_date(
                    this.scheduled.first().map_or(0, |s| s.at_ms),
                ))
                .into(),
            );
            this.notice_action = this
                .notice
                .clone()
                .map(|text| (text, NoticeAction::ViewScheduled));
        }
        // NIMBRA_SCREEN=compose opens a new message on the sample data (screenshots), as
        // Compose does.
        if matches!(
            screen.as_str(),
            "compose" | "send-later" | "send-later-date"
        ) {
            this.open_compose(ComposeKind::New, cx);
        }
        // NIMBRA_SCREEN=reply: a reply docked under the open conversation (screenshots).
        if screen == "reply" {
            // Once the conversation is open, as a click on Reply would find it.
            cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(800))
                    .await;
                this.update(cx, |this, cx| this.open_compose(ComposeKind::Reply, cx))
                    .ok();
            })
            .detach();
        }
        // NIMBRA_SCREEN=offline: as if the network were gone (screenshots).
        // NIMBRA_SCREEN=up-to-date: Check for Updates, a moment after the window is up (the
        // sample checks, then finds nothing newer).
        if screen == "up-to-date" {
            cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(800))
                    .await;
                // It shows while Nimbra is in front, so it comes to the front.
                this.update(cx, |this, cx| {
                    cx.activate(true);
                    this.check_for_updates(cx);
                })
                .ok();
            })
            .detach();
        }
        if screen == "offline" {
            this.offline = true;
        }
        // NIMBRA_SCREEN=window: the open thread in a window of its own (screenshots).
        if screen == "window" {
            cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(800))
                    .await;
                this.update(cx, |this, cx| this.open_message_window(this.selected, cx))
                    .ok();
            })
            .detach();
        }
        // NIMBRA_SCREEN=welcome: what a new user sees first (signed out, no account), with
        // nothing read from the keychain (screenshots).
        if screen == "welcome" {
            this.status = Status::SignedOut;
            this.mails.clear();
            this.settings.accounts.clear();
        }
        // NIMBRA_SCREEN=palette: the command palette open (screenshots).
        // NIMBRA_SCREEN=palette-move: Move to.
        match screen.as_str() {
            "palette" => this.open_palette(palette::PaletteMode::Commands, cx),
            "palette-move" => this.open_palette(palette::PaletteMode::Move, cx),
            _ => {}
        }
        // NIMBRA_SCREEN=compose-suggest: a new message with "j" typed in To, so the address
        // suggestions show (screenshots).
        if screen == "compose-suggest" {
            this.open_compose(ComposeKind::New, cx);
            // Once the sample mail, where addresses are suggested from, is in.
            cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(std::time::Duration::from_secs(1))
                    .await;
                this.update(cx, |this, cx| {
                    if let Some(to) = this.compose.as_ref().map(|c| c.to.clone()) {
                        to.update(cx, |input, cx| input.set("j".into(), usize::MAX, cx));
                        this.pending_focus = Some(to.read(cx).focus_handle(cx));
                        this.field_changed(Field::To, cx);
                    }
                })
                .ok();
            })
            .detach();
        }
        // Mail opens in its original formatting by default; NIMBRA_READER=1 starts in the
        // native reader instead. Messages without HTML always use the reader.
        this.original = this.settings.original_view && std::env::var_os("NIMBRA_READER").is_none();
        this.original_images = this.settings.load_images;
        // The print view's pages loading, and their answers (`print_event`).
        cx.spawn(async move |this, cx| {
            use futures::StreamExt as _;
            let mut events = print_incoming;
            while let Some(event) = events.next().await {
                if this
                    .update(cx, |this, cx| this.print_event(event, cx))
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        // Faces drawn that are not known yet, once the frame is drawn (`pictures`).
        cx.spawn(async move |this, cx| {
            use futures::StreamExt as _;
            let mut noted = pictures_noted;
            while noted.next().await.is_some() {
                if this.update(cx, |this, cx| this.ask_pictures(cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        // Each email's height, as its page works it out (`mail_views.rs`).
        cx.spawn(async move |this, cx| {
            use futures::StreamExt as _;
            let mut events = mail_events;
            while let Some(event) = events.next().await {
                let changed = this
                    .update(cx, |this, _| this.mail_views.handle(event))
                    .unwrap_or(false);
                if changed {
                    this.update(cx, |_, cx| cx.notify()).ok();
                }
            }
        })
        .detach();
        // NIMBRA_SCREEN=draft opens a sample draft in the composer (screenshots).
        if screen == "draft" {
            this.edit_draft(
                mail::Draft {
                    id: "sample".into(),
                    thread_id: String::new(),
                    from: None,
                    to: "mira@example.com".into(),
                    cc: String::new(),
                    bcc: String::new(),
                    attachments: Vec::new(),
                    subject: "Fwd: Billing problem".into(),
                    body: "Hi Mira,\n\nCan you take a look at this one?\n\nLuan Gjokaj\nUX Engineer & Designer".into(),
                    quoted: Some("---------- Forwarded message ---------\nFrom: Stripe\nSubject: Billing problem\n\nYour last payment could not be processed.".into()),
                    html: None,
                    reply: None,
                },
                None,
                cx,
            );
            if let Some(composer) = &mut this.compose {
                composer.show_quoted = true;
            }
        }
        // NIMBRA_SCREEN=bulk picks three threads (screenshots).
        if screen == "bulk" {
            this.picked = this.visible().into_iter().take(3).collect();
        }
        // NIMBRA_SCREEN=update: a new version is ready, with its card (screenshots).
        if screen == "update" {
            this.update_ready = Some("0.1.4".into());
            this.show_update_ready("0.1.4", cx);
        }
        // NIMBRA_SCREEN=updated: the first run after an update, with the sidebar's link to
        // the release notes (screenshots).
        if screen == "updated" {
            this.just_updated = Some(env!("CARGO_PKG_VERSION").into());
        }
        // NIMBRA_SCREEN=update-download: a new version downloads, is checked, and is ready,
        // with nothing fetched (screenshots).
        if screen == "update-download" {
            this.pretend_update_download(cx);
        }
        // NIMBRA_SCREEN=about opens the About panel (screenshots).
        if screen == "about" {
            cx.defer(|_| crate::about::show());
        }
        // NIMBRA_SCREEN=settings (or settings-<section>, see `settings_window::SCREENS`)
        // opens the Settings window on that section (screenshots). settings-account opens
        // it on Add account, settings-remove asks to remove an account.
        if let Some(tab) = settings_window::screen_tab(&screen) {
            let form = screen == "settings-account";
            // settings-accounts-picture: the first account shows as having a picture of the
            // user's own, in memory only, for its ×.
            let chosen = screen == "settings-accounts-picture";
            // After the main window is up.
            cx.spawn(async move |this, cx| {
                this.update(cx, |this, cx| {
                    if form {
                        this.open_account_form_in_settings(cx);
                    }
                    if chosen && let Some(first) = this.settings.accounts.first() {
                        this.chosen_photos.insert(first.id.clone());
                    }
                    this.open_settings_on(Some(tab), None, cx)
                })
                .ok();
            })
            .detach();
        }
        // NIMBRA_SCREEN=account (and account-servers, with the server fields) opens the
        // Add account sheet (screenshots).
        if screen == "account" || screen == "account-servers" {
            let servers = screen == "account-servers";
            cx.spawn(async move |this, cx| {
                this.update(cx, |this, cx| {
                    this.open_account_sheet(None, cx);
                    if servers {
                        this.show_account_servers(cx);
                    }
                })
                .ok();
            })
            .detach();
        }
        // NIMBRA_SCREEN=compose-account: a new message being written, then the Add account
        // sheet over it, once the message editor is up (screenshots).
        if screen == "compose-account" {
            this.open_compose(ComposeKind::New, cx);
            cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(std::time::Duration::from_secs(2))
                    .await;
                this.update(cx, |this, cx| this.open_account_sheet(None, cx))
                    .ok();
            })
            .detach();
        }
        // NIMBRA_SCREEN=delete-label: deleting a label two accounts have, one picked.
        if screen == "delete-label" {
            this.confirm = Some(Ask::DeleteEveryLabel(
                "Design".into(),
                vec![
                    ("mira@northwind.studio".into(), "Label_1".into(), true),
                    ("mira.kovac@gmail.com".into(), "Label_2".into(), false),
                ],
            ));
        }
        // NIMBRA_SCREEN=edit-label: the label sheet editing a label, Blue picked (the sample
        // mail has no account, so the sheet opens without one).
        if screen == "edit-label" {
            let t = this.theme();
            let input = cx.new(|cx| TextInput::new(cx, &t!("app-label-name"), t.faint, t.violet));
            input.update(cx, |input, cx| input.set("Travel".into(), usize::MAX, cx));
            this.label_sheet = LabelSheet::Edit("Label_4".into());
            this.label_color = Some("#4a86e8".into());
            this.new_label = Some(input);
        }
        // NIMBRA_SCREEN=loading holds the loading skeleton on screen (screenshots).
        if screen == "loading" {
            this.status = Status::Loading;
            this.checks.start(View::Inbox, "");
        }
        // Listed before a preview can be made, so that none made since is removed.
        let mut previews = previews_now();
        // Earlier versions kept assistants' copies (decrypted mail) here, for good.
        previews.extend(crate::folders::cache().map(|cache| cache.join("Assistant files")));
        cx.background_spawn(async move { remove_previews(previews) })
            .detach();
        this.watch_for_mail(cx);
        this.watch_other_accounts(cx);
        this.watch_upkeep(cx);
        this.watch_system(cx);
        // Every way out: ⌘Q, the Dock, logging out.
        cx.on_app_quit(|this, cx| {
            this.finish_before_quit(cx);
            // A new version waiting takes this one's place once it has quit.
            if this.update_ready.is_some() && crate::update::enabled() {
                crate::update::install_on_quit(this.restart_for_update);
            }
            async {}
        })
        .detach();
        this.watch_for_updates(cx);
        if crate::calendar_prefs::load().drawer_open {
            this.open_calendar(cx);
        }
        this.greet_new_version(cx);
        // Already signed in on a previous run: go straight to the inbox. The keychain is
        // read off the main thread because macOS may show a permission prompt for it, and
        // the window should not freeze (or fail to appear) while that is open.
        let active = this.settings.active.clone();
        if mail::is_account_id(&active)
            && (active.is_empty() || this.settings.accounts.iter().any(|a| a.id == active))
        {
            this.account_id = active;
        }
        // No Google sign-in to use: show an account with its own servers instead.
        if this.config.is_none()
            && !this.is_demo()
            && !this.not_gmail(&this.account_id)
            && let Some(id) = this
                .settings
                .accounts
                .iter()
                .find(|a| a.kind() != AccountKind::Gmail)
                .map(|a| a.id.clone())
        {
            this.account_id = id;
        }
        if this.config.is_some() || (!this.is_demo() && this.own_servers()) {
            this.status = Status::Loading;
            this.inbox_saved_empty =
                crate::store::Store::saved_empty(&this.account_id, &record(View::Inbox));
            if this.opening_to_zero() && !crate::system::reduces_motion() {
                this.arrival = Some(Arrival::START);
            }
            // On every change, whichever action made it: the next launch goes by this.
            cx.observe_self(|this, cx| {
                let now = this.zero_inputs();
                if this.zero_seen.as_ref() != Some(&now) {
                    this.zero_seen = Some(now);
                    this.save_if_zero_changed(cx);
                }
                // Gmail rows shown that do not say whether they have files: asked apart.
                this.ask_attachment_flags(cx);
            })
            .detach();
            this.connect(false, cx);
        }
        // NIMBRA_SEARCH=<query> starts with that search already run.
        if let Ok(query) = std::env::var("NIMBRA_SEARCH") {
            this.search
                .update(cx, |input, cx| input.set(query, usize::MAX, cx));
            this.run_search(cx);
        }
        // NIMBRA_SCREEN=finder: the search panel open (holding NIMBRA_SEARCH, if given).
        if screen == "finder" {
            this.focus_search(cx);
        }
        this
    }

    /// A sheet or dialog is open over the main window's content (Add account or Sign in
    /// again, a confirmation, New label). While it is, it alone takes the keyboard: the
    /// window's shortcuts and the composer's keys are off (its key context is `shortcuts::MODAL`), and
    /// the message editor, a native view that would draw over it and take the typing, steps
    /// aside (`sync_editor`). When it closes, the keyboard goes back where it was.
    pub(super) fn modal_open(&self) -> bool {
        self.account_sheet_over_main() || self.confirm.is_some() || self.new_label.is_some()
    }

    /// Follows a sheet or dialog opening and closing over the main window (`modal_open`),
    /// before the frame's focus is applied: on opening, remembers what had the keyboard
    /// and, for a dialog with no field of its own, takes it to the window (out of the
    /// editor or an email); on closing, gives it back, unless closing moved it on.
    fn follow_modal(&mut self, window: &Window, cx: &App) {
        let open = self.modal_open();
        if open == self.modal_shown {
            return;
        }
        self.modal_shown = open;
        if open {
            self.modal_return = window.focused(cx);
            if self.pending_focus.is_none() {
                self.pending_focus = Some(self.focus.clone());
            }
            return;
        }
        let Some(back) = self.modal_return.take() else {
            return;
        };
        if self
            .pending_focus
            .as_ref()
            .is_some_and(|f| *f != self.focus)
        {
            return;
        }
        if back == self.editor_focus {
            // The message's text: the editor takes the keyboard again as it shows.
            match self.compose.as_mut().filter(|c| c.rich) {
                Some(composer) => composer.focus_body = true,
                None => return,
            }
        }
        self.pending_focus = Some(back);
    }

    /// Moves the keyboard to `focus`. GPUI's focus is its own: an email (a web view) that was
    /// clicked keeps the system's keyboard, and typing would go there, even with the email
    /// hidden under the search panel. So the email gives it back, unless the message editor
    /// (a web view too) is what gets it.
    fn apply_focus(&self, focus: &FocusHandle, window: &mut Window, cx: &mut App) {
        window.focus(focus, cx);
        if *focus != self.editor_focus {
            self.mail_views.release_keyboard();
        }
    }

    fn is_demo(&self) -> bool {
        self.status == Status::Demo
    }

    fn inbox_name(&self) -> SharedString {
        self.title(self.mailbox)
    }

    fn title(&self, view: View) -> SharedString {
        match view {
            View::ALL_INBOXES => t!("app-view-all-inboxes"),
            // Every account's: named as each account's is, a label by its shared name.
            View::Every(_) => match view.base() {
                View::Label(index) => self
                    .every_labels
                    .get(index)
                    .map(|label| SharedString::from(label.name.clone()))
                    .unwrap_or_else(|| t!("app-view-label")),
                base => self.title(base),
            },
            View::Inbox if self.is_demo() => t!("app-view-important"),
            View::Inbox => t!("app-view-inbox"),
            View::Primary => t!("app-view-primary"),
            View::Updates => t!("app-view-updates"),
            View::Promotions => t!("app-view-promotions"),
            View::Social => t!("app-view-social"),
            View::Starred => t!("app-view-starred"),
            View::Snoozed => t!("app-view-snoozed"),
            View::Reminders => t!("app-view-reminders"),
            View::Scheduled => t!("app-view-scheduled"),
            View::Drafts => t!("app-view-drafts"),
            View::Sent => t!("app-view-sent"),
            View::Done => t!("app-view-done"),
            View::AllMail => t!("app-view-all-mail"),
            View::Important => t!("app-view-important"),
            View::Spam => t!("app-view-spam"),
            View::Trash => t!("app-view-trash"),
            View::Search => t!("app-view-search"),
            View::Label(index) => self
                .labels
                .get(index)
                .map(|label| SharedString::from(label.name.clone()))
                .unwrap_or_else(|| t!("app-view-label")),
        }
    }

    fn set_hint(
        &mut self,
        hovered: bool,
        label: &'static str,
        key: impl Into<SharedString>,
        cx: &mut Context<Self>,
    ) {
        if hovered {
            self.hint = Some((label, key.into()));
        } else if self
            .hint
            .as_ref()
            .is_some_and(|(current, _)| *current == label)
        {
            // Only clear our own hint: moving straight to the next button sets its hint
            // first, and that one must stay.
            self.hint = None;
        }
        cx.notify();
    }

    /// The store record (and sync point) of a mailbox. Labels are kept by their Gmail id,
    /// so creating or deleting a label never mixes up what another label holds.
    fn record_for(&self, view: View) -> String {
        let label_id = match view {
            View::Label(index) => self.labels.get(index).map(|label| label.id.as_str()),
            _ => None,
        };
        nimbra_core::listing::record(view, label_id)
    }

    /// The yes-or-no sheet for permanent actions.
    fn confirm_view(&self, t: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let (title, body, yes): (SharedString, SharedString, SharedString) = match &self.confirm {
            Some(Ask::DeleteForever(ids)) => (
                t!("app-delete-forever-title", n = ids.len()),
                t!("app-delete-forever-body"),
                t!("app-delete-forever"),
            ),
            Some(Ask::GrantFullAccess(_)) => (
                t!("app-full-access-title"),
                t!("app-full-access-body"),
                t!("app-full-access-continue"),
            ),
            Some(Ask::EmptyBin(bin, accounts)) => {
                let bin = match bin {
                    mail::Bin::Spam => "spam",
                    mail::Bin::Trash => "trash",
                };
                (
                    t!("app-empty-bin-title", bin = bin),
                    t!("app-empty-bin-body", bin = bin, n = accounts.len()),
                    t!("app-empty-bin", bin = bin),
                )
            }
            Some(Ask::DeleteLabel(_, name)) => (
                t!("app-delete-label-title", name = short(name, 30)),
                if self.folders_hold_mail(&self.account_id) {
                    t!("app-delete-folder-body")
                } else {
                    t!("app-delete-label-body")
                },
                if self.shows_folders() {
                    t!("app-delete-folder")
                } else {
                    t!("app-delete-label")
                },
            ),
            Some(Ask::DeleteEveryLabel(name, accounts)) => (
                t!("app-delete-label-title", name = short(name, 30)),
                t!("app-delete-every-label-body", n = accounts.len()),
                if self.shows_folders() {
                    t!("app-delete-folder")
                } else {
                    t!("app-delete-label")
                },
            ),
            Some(Ask::AllowAssistant(client, _)) => (
                t!("app-allow-assistant-title", name = short(client, 30)),
                t!("app-allow-assistant-body", name = short(client, 30)),
                t!("app-allow-assistant"),
            ),
            Some(Ask::SendForAssistant(send)) => (
                t!(
                    "app-assistant-send-title",
                    name = short(&assistant_name(&send.client), 30)
                ),
                t!(
                    "app-assistant-send-body",
                    name = short(&assistant_name(&send.client), 30),
                    account = send.email.clone()
                ),
                t!("app-assistant-send"),
            ),
            None => (
                SharedString::default(),
                SharedString::default(),
                SharedString::default(),
            ),
        };
        // As wide as its message on one line (with its padding and border), from 440 up to
        // 560; a longer message wraps rather than stretching the sheet across the window.
        let width =
            (text_width(&body, 13., crate::theme::SANS, cx) + 2. * 22. + 2. + 2.).clamp(440., 560.);
        // The accounts to delete a label of every account's from, each picked or not, and
        // what deleting it there does to the mail.
        let picker = match &self.confirm {
            Some(Ask::DeleteEveryLabel(_, accounts)) => {
                Some(self.label_accounts(t, accounts, cx).into_any_element())
            }
            Some(Ask::SendForAssistant(send)) => {
                Some(assistant_send_details(t, send).into_any_element())
            }
            _ => None,
        };
        let none_picked = matches!(
            &self.confirm,
            Some(Ask::DeleteEveryLabel(_, accounts)) if !accounts.iter().any(|(_, _, on)| *on)
        );
        // Sending is not destructive: the accent's button, with Edit beside it to take the
        // message to the composer (not while one is open: it would open beneath it).
        let sending = matches!(&self.confirm, Some(Ask::SendForAssistant(_)));
        let can_edit = sending && self.compose.is_none();
        div()
            .id("confirm-scrim")
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(t.scrim)
            .occlude()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.confirm = None;
                    cx.notify();
                }),
            )
            .child(
                div()
                    .id("confirm")
                    .w(dp(width))
                    // A narrow window: narrower, its buttons wrapping (`ui::dialog_buttons`).
                    .max_w(gpui::relative(0.9))
                    .flex()
                    .flex_col()
                    .gap(dp(12.))
                    .p(dp(22.))
                    .rounded(dp(18.))
                    .bg(t.raised)
                    .border_1()
                    .border_color(t.border_strong)
                    .shadow(vec![shadow(
                        c(0x000000, if t.dark { 0.6 } else { 0.2 }),
                        30.,
                        80.,
                        -10.,
                    )])
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(serif(&title, 28., t.text))
                    .child(div().text_color(t.text2).child(body))
                    .children(picker)
                    .child(
                        crate::ui::dialog_buttons(
                            None,
                            [
                                Some(
                                    button(t, ButtonKind::Ghost, &t!("app-cancel"), Some("esc"))
                                        .id("confirm-cancel")
                                        .press_soft()
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.confirm = None;
                                            cx.notify();
                                        }))
                                        .into_any_element(),
                                ),
                                can_edit.then(|| {
                                    button(
                                        t,
                                        ButtonKind::Secondary,
                                        &t!("app-assistant-edit"),
                                        None,
                                    )
                                    .id("confirm-edit")
                                    .press_soft()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        if let Some(Ask::SendForAssistant(send)) =
                                            this.confirm.take()
                                        {
                                            this.edit_for_assistant(send, cx);
                                        }
                                        cx.notify();
                                    }))
                                    .into_any_element()
                                }),
                                Some(
                                    button(
                                        t,
                                        if sending {
                                            ButtonKind::Primary
                                        } else {
                                            ButtonKind::Secondary
                                        },
                                        &yes,
                                        None,
                                    )
                                    .id("confirm-yes")
                                    .press_soft()
                                    .when(!sending, |d| d.text_color(t.rose))
                                    // Nothing picked: nothing to delete.
                                    .when(none_picked, |d| d.opacity(0.4).cursor_default())
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if none_picked {
                                            return;
                                        }
                                        match this.confirm.take() {
                                            Some(Ask::DeleteForever(ids)) => {
                                                this.delete_forever(ids, cx)
                                            }
                                            Some(Ask::GrantFullAccess(granted)) => {
                                                this.grant_full_access(granted, cx)
                                            }
                                            Some(Ask::EmptyBin(bin, accounts)) => {
                                                this.empty_bin(bin, accounts, cx)
                                            }
                                            Some(Ask::DeleteLabel(id, _)) => {
                                                this.delete_label(id, cx)
                                            }
                                            Some(Ask::DeleteEveryLabel(_, accounts)) => {
                                                for (account, id, on) in accounts {
                                                    if on {
                                                        this.delete_label_in(account, id, cx);
                                                    }
                                                }
                                            }
                                            Some(Ask::AllowAssistant(_, answer)) => {
                                                answer.give(true)
                                            }
                                            Some(Ask::SendForAssistant(send)) => {
                                                this.send_for_assistant(send, cx)
                                            }
                                            None => {}
                                        }
                                        cx.notify();
                                    }))
                                    .into_any_element(),
                                ),
                            ]
                            .into_iter()
                            .flatten(),
                        )
                        .pt(dp(6.)),
                    ),
            )
    }

    /// Where the reading pane starts right now (following a sidebar or list slide), and
    /// where it will start once the slide ends.
    fn pane_layout(&self) -> (f32, f32) {
        self.pane_layout_at(0.)
    }

    /// `pane_layout` as it will be `ahead` seconds from now.
    fn pane_layout_at(&self, ahead: f32) -> (f32, f32) {
        const SLIDE: f32 = PANEL_SLIDE_SECONDS;
        // The same curve as the slide itself.
        let ease = panel_ease;
        let part = |open: bool, at: Option<std::time::Instant>, size: f32| {
            let to = if open { 1. } else { 0. };
            match at.map(|at| at.elapsed().as_secs_f32() + ahead) {
                Some(elapsed) if elapsed < SLIDE => {
                    let from = 1. - to;
                    size * (from + (to - from) * ease(elapsed / SLIDE))
                }
                _ => size * to,
            }
        };
        let side_now = part(self.sidebar_open, self.sidebar_toggled, self.side_w());
        let list_now = part(self.list_open, self.list_toggled, self.list_shown());
        let end = if self.sidebar_open { self.side_w() } else { 0. }
            + if self.list_open {
                self.list_shown()
            } else {
                0.
            };
        (side_now + list_now, end)
    }

    /// How far the reading pane's left edge will move during the next frame of a sidebar or
    /// list slide. The email is a native view that is placed one frame after the rest of the
    /// window is drawn; moving it by this much in advance keeps it in step with the slide.
    fn pane_lead(&self) -> f32 {
        let (now, end) = self.pane_layout();
        if (now - end).abs() < 0.5 {
            return 0.;
        }
        self.pane_layout_at(self.frame_interval.get()).0 - now
    }

    /// Where the reading pane starts right now, following any slide in progress.
    fn pane_left(&self) -> f32 {
        self.pane_layout().0
    }

    /// Full view: the open message across the whole window, without the sidebar and list
    /// (they slide away and come back with their usual animation).
    fn toggle_full_view(&mut self, cx: &mut Context<Self>) {
        match self.focus_restore.take() {
            Some((sidebar, list)) => {
                if self.sidebar_open != sidebar {
                    self.slide_sidebar(cx);
                }
                if self.list_open != list {
                    self.toggle_list(cx);
                }
            }
            None => {
                if self.visible().is_empty() {
                    return;
                }
                self.focus_restore = Some((self.sidebar_open, self.list_open));
                if self.sidebar_open {
                    self.slide_sidebar(cx);
                }
                if self.list_open {
                    self.toggle_list(cx);
                }
            }
        }
        cx.notify();
    }

    /// A conversation in a window of its own (brought forward if it already has one).
    fn open_message_window(&mut self, i: usize, cx: &mut Context<Self>) {
        let Some(mail) = self.mails.get(i).cloned() else {
            return;
        };
        let key = message_window::key_of(&mail);
        self.message_windows
            .retain(|handle| handle.read(cx).is_ok());
        let open: Vec<gpui::AnyWindowHandle> =
            self.message_windows.iter().map(|h| (*h).into()).collect();
        self.window_frames.retain(|handle, _| open.contains(handle));
        for handle in &self.message_windows {
            if handle.read(cx).is_ok_and(|w| w.key() == key) {
                handle
                    .update(cx, |_, window, _| window.activate_window())
                    .ok();
                return;
            }
        }
        let account = self.account_of(&mail).to_string();
        let owner = cx.entity();
        let original = self.settings.original_view;
        let offset = self.message_windows.len() as f32 * 24.;
        // Opened after this update: the new window reads the app as it draws.
        cx.defer(move |cx| {
            let size = gpui::size(to_screen(900.), to_screen(780.));
            // Over the main window, on its display, each further one a step down and right.
            let (display_id, mut bounds) = crate::popup::over_main_window(size, cx);
            bounds.origin.x += to_screen(offset);
            bounds.origin.y += to_screen(offset);
            let me = owner.clone();
            let opened = cx.open_window_sync(
                gpui::WindowOptions {
                    window_min_size: Some(gpui::size(to_screen(520.), to_screen(420.))),
                    ..crate::ui::app_window(
                        mail.subject.clone(),
                        gpui::WindowBounds::Windowed(bounds),
                        display_id,
                        18.,
                    )
                },
                |window, cx| {
                    // Not seen until its emails are drawn (`MessageWindow::reveal`), so it
                    // opens whole, as the main window shows an email.
                    crate::blur::set_alpha(window, 0.);
                    crate::blur::track_pointer_always(window);
                    let guard = owner.clone();
                    window.on_window_should_close(cx, move |window, cx| {
                        let handle = window.window_handle();
                        guard.update(cx, |n, cx| n.may_close_window(handle, cx))
                    });
                    // Replies are written here in a composer of its own (`desk.rs`).
                    let key = Some(window.window_handle());
                    owner.update(cx, |n, cx| n.watch_desk(window, key, cx));
                    cx.new(|cx| MessageWindow::new(owner, mail, account, original, cx))
                },
            );
            if let Ok(handle) = opened {
                me.update(cx, |n, _| n.message_windows.push(handle));
                // Shown by now whatever it drew (`MessageWindow::reveal`).
                cx.spawn(async move |cx| {
                    cx.background_executor()
                        .timer(std::time::Duration::from_millis(900))
                        .await;
                    handle
                        .update(cx, |view, window, cx| view.reveal_now(window, cx))
                        .ok();
                })
                .detach();
            }
        });
    }

    /// The account a thread is from (`None` on a mail means the one shown).
    fn account_of<'a>(&'a self, mail: &'a Mail) -> &'a str {
        mail.account.as_deref().unwrap_or(&self.account_id)
    }

    /// Where a thread is in the open mailbox's list.
    fn row_of(&self, key: &str, account: &str) -> Option<usize> {
        self.mails
            .iter()
            .position(|m| message_window::key_of(m) == key && self.account_of(m) == account)
    }

    fn thread_key(&self, mail: &Mail) -> ThreadKey {
        (
            message_window::key_of(mail),
            self.account_of(mail).to_string(),
        )
    }

    /// These rows' threads, to find or compare later, when rows may have moved.
    fn meant_for(&self, rows: &[usize]) -> MeantFor {
        let mut threads: Vec<ThreadKey> = rows
            .iter()
            .filter_map(|&i| Some(self.thread_key(self.mails.get(i)?)))
            .collect();
        threads.sort();
        MeantFor {
            mailbox: self.mailbox,
            threads,
        }
    }

    /// Whether an action on the open or picked threads would still reach the ones `meant`.
    /// If not, a notice says so, and nothing is to be done.
    fn still_meant(&mut self, meant: &Option<MeantFor>, cx: &mut Context<Self>) -> bool {
        let now = self.meant_for(&self.targets());
        let same = meant
            .as_ref()
            .is_some_and(|m| m.mailbox == now.mailbox && m.threads == now.threads);
        if !same {
            self.list_changed(cx);
        }
        same
    }

    fn list_changed(&mut self, cx: &mut Context<Self>) {
        self.notice = Some(t!("app-list-changed"));
        cx.notify();
    }

    /// ⌘⇧L and the sun/moon button: the other appearance, or following the Mac again
    /// when that is what it shows (`system_events::flipped`).
    fn toggle_theme(&mut self, cx: &mut Context<Self>) {
        let mac_dark = if self.settings.theme == crate::settings::ThemeChoice::System {
            self.dark
        } else if cfg!(target_os = "linux") {
            // The desktop's own preference, as GPUI reads it (the settings portal).
            matches!(
                cx.window_appearance(),
                gpui::WindowAppearance::Dark | gpui::WindowAppearance::VibrantDark
            )
        } else {
            crate::integration::mac_is_dark()
        };
        self.set_theme(system_events::flipped(self.dark, mac_dark), cx);
    }

    /// The first screen's hello: played once, and remembered so it never plays again.
    fn play_welcome(&mut self, cx: &mut Context<Self>) {
        if self.settings.welcomed {
            return;
        }
        self.settings.welcomed = true;
        crate::notify::welcome_sound();
        self.save_settings(cx);
    }

    /// Keeps the list's width as it was dragged to, for the next launch.
    pub(super) fn keep_list_width(&mut self, cx: &mut Context<Self>) {
        if self.settings.list_width != self.list_width {
            self.settings.list_width = self.list_width;
            self.save_settings(cx);
        }
    }

    /// Settings › Appearance: the list beside the reading pane or no split, and how dense
    /// its rows are. Switching between the two shows the list.
    pub(super) fn set_look(&mut self, look: crate::list_look::ListLook, cx: &mut Context<Self>) {
        if look.no_split != self.look.no_split {
            self.reset_list();
        }
        self.look = look;
        cx.background_spawn(async move { crate::list_look::save(look) })
            .detach();
        cx.notify();
    }

    /// Settings › General: where saved attachments go.
    pub(super) fn set_save_to(&mut self, to: crate::saving::SaveTo, cx: &mut Context<Self>) {
        self.save_to = to.clone();
        cx.background_spawn(async move { crate::saving::save(to) })
            .detach();
        cx.notify();
    }

    fn save_settings(&self, _cx: &mut Context<Self>) {
        // Written on the settings thread, newest last; quitting waits for it.
        if crate::settings::save(&self.settings).is_err() {
            eprintln!("nimbra: could not save settings");
        }
    }

    /// The accounts that can have signatures, as (id, address): every account, or with
    /// none, the sample one.
    pub(super) fn signature_accounts(&self) -> Vec<(String, String)> {
        if self.settings.accounts.is_empty() && self.is_demo() {
            return vec![(self.account_id.clone(), "luan@example.com".into())];
        }
        self.settings
            .accounts
            .iter()
            .map(|a| (a.id.clone(), a.email.clone()))
            .collect()
    }

    /// ⌘, or the account menu: the Settings window (brought forward if already open).
    fn open_settings(&mut self, cx: &mut Context<Self>) {
        self.open_settings_on(None, None, cx);
    }

    /// The sidebar's Settings row: the shown account's settings (Accounts, with that
    /// account's signatures and addresses picked), or under All inboxes the Settings window
    /// as ⌘, opens it.
    pub(super) fn open_shown_account_settings(&mut self, cx: &mut Context<Self>) {
        if self.every_mode() || self.account_id.is_empty() {
            self.open_settings(cx);
        } else {
            let account = self.account_id.clone();
            self.open_settings_on(Some(settings_window::Tab::Accounts), Some(account), cx);
        }
    }

    /// The Settings window, on `tab` (and for Composing, on `account`'s signatures) when
    /// one is given; brought forward as it is if already open and none is.
    fn open_settings_on(
        &mut self,
        tab: Option<settings_window::Tab>,
        account: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.open_settings_with(tab, account, false, cx);
    }

    /// Creates a 1-hour macOS Calendar event starting at the next rounded hour from a message.
    pub(super) fn create_event_from_row(&mut self, row: usize, cx: &mut Context<Self>) {
        let Some(mail) = self.mails.get(row) else {
            return;
        };
        let title = if mail.subject.trim().is_empty() {
            "Встреча".to_string()
        } else {
            mail.subject.to_string()
        };
        let notes = format!("От: {} <{}>", mail.sender, mail.sender_address);
        let now = chrono::Local::now().timestamp();
        let start_ts = ((now / 3600) + 1) * 3600;
        let end_ts = start_ts + 3600;
        self.menu = None;
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    crate::calendar_macos::create_event(&title, start_ts, end_ts, None, Some(&notes))
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.notice = Some(match res {
                    Ok(()) => "Встреча создана в Календаре macOS".into(),
                    Err(err) => format!("Не удалось создать встречу: {err}").into(),
                });
                cx.notify();
            });
        })
        .detach();
    }

    /// Opens Settings › Rules pre-filled with the sender and subject of `row`.
    pub(super) fn open_rule_for_row(&mut self, row: usize, cx: &mut Context<Self>) {
        let Some(mail) = self.mails.get(row) else {
            return;
        };
        let from = mail.sender_address.to_string();
        let subject = mail.subject.to_string();
        let account = Some(self.account_of(mail).to_string());
        self.menu = None;
        self.palette = false;
        if let Some(handle) = &self.settings_window
            && handle
                .update(cx, |settings, window, cx| {
                    settings.prefill_rule(from.clone(), subject.clone(), account.clone(), cx);
                    window.activate_window()
                })
                .is_ok()
        {
            return;
        }
        let owner = cx.entity();
        let dark = self.dark;
        cx.defer(move |cx| {
            let (display_id, bounds) =
                crate::popup::over_main_window(gpui::size(to_screen(860.), to_screen(620.)), cx);
            let me = owner.clone();
            let opened = cx.open_window_sync(
                gpui::WindowOptions {
                    window_min_size: Some(gpui::size(to_screen(720.), to_screen(480.))),
                    ..crate::ui::app_window(
                        t!("app-settings-window"),
                        gpui::WindowBounds::Windowed(bounds),
                        display_id,
                        16.,
                    )
                },
                |_, cx| {
                    cx.new(|cx| {
                        let mut settings = SettingsWindow::new(owner, dark, cx);
                        settings.prefill_rule(from, subject, account, cx);
                        settings
                    })
                },
            );
            if let Ok(handle) = opened {
                let _ = handle.update(cx, |_, window, _| window.activate_window());
                me.update(cx, |this, _| this.settings_window = Some(handle));
            }
        });
    }

    /// Settings › Accounts, on `account`'s page.
    pub(super) fn open_account_page(&mut self, account: String, cx: &mut Context<Self>) {
        self.open_settings_with(
            Some(settings_window::Tab::Accounts),
            Some(account),
            true,
            cx,
        );
    }

    /// `open_settings_on`; with `page`, on `account`'s page in Accounts.
    fn open_settings_with(
        &mut self,
        tab: Option<settings_window::Tab>,
        account: Option<String>,
        page: bool,
        cx: &mut Context<Self>,
    ) {
        self.menu = None;
        self.palette = false;
        self.login_item = crate::system::opens_at_login();
        if let Some(handle) = &self.settings_window
            && handle
                .update(cx, |settings, window, cx| {
                    if let Some(tab) = tab {
                        settings.show(tab, account.clone(), cx);
                    }
                    if page {
                        settings.open_account_page(account.clone());
                    }
                    window.activate_window()
                })
                .is_ok()
        {
            return;
        }
        let owner = cx.entity();
        let dark = self.dark;
        // Opened once this update is over: the new window reads the app as it draws.
        cx.defer(move |cx| {
            // Over the main window, on its display.
            let (display_id, bounds) =
                crate::popup::over_main_window(gpui::size(to_screen(860.), to_screen(620.)), cx);
            let me = owner.clone();
            let opened = cx.open_window_sync(
                gpui::WindowOptions {
                    window_min_size: Some(gpui::size(to_screen(720.), to_screen(480.))),
                    ..crate::ui::app_window(
                        t!("app-settings-window"),
                        gpui::WindowBounds::Windowed(bounds),
                        display_id,
                        16.,
                    )
                },
                |_, cx| {
                    cx.new(|cx| {
                        let mut settings = SettingsWindow::new(owner, dark, cx);
                        if let Some(tab) = tab {
                            settings.show(tab, account.clone(), cx);
                        }
                        if page {
                            settings.open_account_page(account);
                        }
                        settings
                    })
                },
            );
            me.update(cx, |n, _| n.settings_window = opened.ok());
        });
    }

    /// Toggles the right-side Calendar drawer inside the main window (remembered across restarts).
    pub(crate) fn open_calendar(&mut self, cx: &mut Context<Self>) {
        if self.calendar_open {
            self.calendar_open = false;
            let mut prefs = crate::calendar_prefs::load();
            prefs.drawer_open = false;
            crate::calendar_prefs::save(&prefs);
            cx.notify();
            return;
        }
        if let Some(panel) = &self.calendar_panel {
            panel.update(cx, |p, cx| p.refresh_on_open(cx));
        } else {
            let owner = cx.entity().downgrade();
            let panel = cx.new(|cx| {
                crate::calendar_window::CalendarWindow::new(
                    move |_, cx| {
                        let _ = owner.update(cx, |this, cx| {
                            this.calendar_open = false;
                            let mut prefs = crate::calendar_prefs::load();
                            prefs.drawer_open = false;
                            crate::calendar_prefs::save(&prefs);
                            cx.notify();
                        });
                    },
                    cx,
                )
            });
            self.calendar_panel = Some(panel);
        }
        self.calendar_open = true;
        let mut prefs = crate::calendar_prefs::load();
        prefs.drawer_open = true;
        crate::calendar_prefs::save(&prefs);
        cx.notify();
    }

    /// Puts `text` on the clipboard and marks `key` as just copied for a moment.
    fn copy_text(&mut self, key: String, text: String, cx: &mut Context<Self>) {
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
        self.copied = Some((key.clone(), std::time::Instant::now()));
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(1400))
                .await;
            this.update(cx, |this, cx| {
                if this.copied.as_ref().is_some_and(|(k, _)| *k == key) {
                    this.copied = None;
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    fn fail(&mut self, error: anyhow::Error, cx: &mut Context<Self>) {
        // Offline says what lay under it below; everything else, here, for the debug log.
        if !error.is::<mail::Offline>() {
            eprintln!("nimbra: {:?} did not load: {error:#}", self.mailbox);
        }
        // Offline is a state, not an error: keep showing what is here, and catch up later.
        if error.is::<mail::Offline>() {
            // What lay under it (a server that hung up, a timeout): "offline" alone hides it.
            eprintln!("nimbra: {error:#}");
            if self.mails.is_empty() && !matches!(self.status, Status::Ready) {
                self.status = Status::Failed(error_text(&error).into());
            }
            self.went_offline(cx);
            cx.notify();
            return;
        }
        eprintln!("nimbra: {error}");
        if let Some(out) = error.downcast_ref::<mail::SignedOut>()
            && !self.shown_signed_out(&error)
        {
            // Another account's: the mail, snoozes and sign-in of the one shown are not its.
            let whose = self
                .settings
                .accounts
                .iter()
                .find(|a| a.id == out.account)
                .map(|a| a.email.clone());
            self.notice = Some(match whose {
                Some(whose) => t!("app-other-sign-in-expired", whose = whose),
                None => t!("app-another-sign-in-expired"),
            });
            cx.notify();
            return;
        }
        if self.shown_signed_out(&error) {
            self.connection = None;
            // The stored mail belongs to that sign-in: remove it, and its key.
            self.store = None;
            self.checks.forget();
            self.offline = false;
            self.stop_retrying();
            // Whoever signs in next must not send this account's mail.
            self.outbox = Outbox::default();
            self.outbox_pending = None;
            self.inboxes_saved_empty.remove(&self.account_id);
            let shown = self.account_id.clone();
            self.forget_photo(&shown);
            self.abandon_sends(&shown);
            self.parked
                .retain(|(_, c)| c.account.as_ref().is_some_and(|a| *a != shown));
            self.next_pages.clear();
            self.forget_checked();
            let account = self.account_id.clone();
            self.forget_db(&account);
            std::thread::spawn(move || {
                crate::store::wipe(&account);
                forget_previews(&account);
            });
            self.cache.clear();
            self.mails.clear();
            self.done.clear();
            self.history.clear();
            self.picked.clear();
            self.history_groups.clear();
            self.back.clear();
            self.forward.clear();
            self.selected = 0;
            self.palette = false;
            self.status = Status::SignedOut;
            self.notice = Some(if self.is_microsoft(&self.account_id) {
                t!("app-microsoft-expired")
            } else if self.jmap_password(&self.account_id) {
                t!("app-password-refused")
            } else if self.kind_of(&self.account_id) == Some(AccountKind::Jmap) {
                t!("app-token-refused")
            } else if self.servers_of(&self.account_id).is_some() {
                t!("app-password-refused")
            } else {
                t!("app-google-expired")
            });
        // A rate limit, or a server slow to answer, before anything loaded: keep loading,
        // and try again by itself.
        } else if self.wait_out_busy(&error, cx) {
            return;
        // An error is no reason to hide a mailbox known to be empty.
        } else if self.mails.is_empty() && self.status != Status::Ready {
            self.status = Status::Failed(error_text(&error).into());
        // A rate limit while mail is shown: what asked is tried again later, quietly.
        } else if !self.limited(&self.account_id, &error) {
            self.notice = Some(error_text(&error).into());
        }
        cx.notify();
    }

    pub fn focus_handle(&self) -> FocusHandle {
        self.focus.clone()
    }

    fn account_color_of(&self, m: &Mail) -> Option<Hsla> {
        let id = self.account_of(m);
        self.settings
            .accounts
            .iter()
            .find(|a| a.id == id)
            .and_then(|a| a.color.as_deref())
            .and_then(crate::theme::hex_color)
    }

    fn theme(&self) -> Theme {
        let base = Theme::of(self.dark);
        if self.mailbox.is_every() {
            base
        } else {
            base.with_account_color(
                self.settings
                    .accounts
                    .iter()
                    .find(|a| a.id == self.account_id)
                    .and_then(|a| a.color.as_deref()),
            )
        }
    }

    fn visible(&self) -> Vec<usize> {
        let query = self.demo_query();
        let mut rows: Vec<usize> = (0..self.mails.len())
            .filter(|&i| self.shows(i, &query))
            .collect();
        // Starred first: in the list's order, a folded section's rows left out (the open
        // thread stays open), so the keys move from one section to the next.
        if self.in_sections() {
            rows.retain(|&i| {
                i == self.selected || !self.folded_away(list::Section::of(self.mails[i].starred))
            });
            rows.sort_by_key(|&i| !self.mails[i].starred);
        }
        rows
    }

    /// How many listed threads are unread, a folded section's too.
    fn unread_listed(&self) -> usize {
        let query = self.demo_query();
        (0..self.mails.len())
            .filter(|&i| self.mails[i].unread && self.shows(i, &query))
            .count()
    }

    /// The Unread filter's number: the unread listed, or while more of the mailbox is still
    /// to load, the server's count for it, as the sidebar shows (only a page or two is
    /// listed at first, and the unread can be further down). Never fewer than are listed.
    pub(super) fn unread_shown(&self) -> usize {
        let whole = self.is_demo() || self.more().is_none();
        unread_to_show(self.unread_listed(), whole, || {
            self.server_unread(self.mailbox)
        })
    }

    /// The server's count of unread threads in the mailbox, where it has one (the sidebar's
    /// numbers; every account's summed under All inboxes and the like): none for Search and
    /// mailboxes without a count.
    fn server_unread(&self, view: View) -> Option<u32> {
        if view.is_every() {
            return self
                .every_sum(view)
                .and_then(|(sum, total)| (!total).then_some(sum));
        }
        let id = match view.base() {
            View::Inbox => return Some(self.inbox_unread()),
            View::Primary => "CATEGORY_PERSONAL",
            View::Updates => "CATEGORY_UPDATES",
            View::Promotions => "CATEGORY_PROMOTIONS",
            View::Social => "CATEGORY_SOCIAL",
            View::Spam => "SPAM",
            View::Label(index) => return self.counts.get(&self.labels.get(index)?.id).map(|c| c.0),
            _ => return None,
        };
        self.counts.get(id).map(|(unread, _)| *unread)
    }

    /// Whether any thread is listed, without collecting them.
    fn any_visible(&self) -> bool {
        let query = self.demo_query();
        (0..self.mails.len()).any(|i| self.shows(i, &query))
    }

    /// The sample data is searched locally, for this.
    fn demo_query(&self) -> String {
        if self.is_demo() && self.mailbox == View::Search {
            self.typed_query()
        } else {
            String::new()
        }
    }

    fn shows(&self, i: usize, demo_query: &str) -> bool {
        // The sample's scheduled messages are in Scheduled only.
        if self.is_demo() && self.mails[i].labels.iter().any(|l| l == SCHEDULED_LABEL) {
            return self.mailbox.base() == View::Scheduled && !self.done[i];
        }
        match (self.is_demo(), self.mailbox) {
            (true, View::Done) => self.done[i] && !self.mails[i].is_sample_draft(),
            (true, View::Search) => {
                !self.done[i] && finder::sample_found(&self.mails[i], demo_query)
            }
            (true, View::Drafts) => self.mails[i].is_sample_draft(),
            (true, View::Inbox | View::ALL_INBOXES) if self.mails[i].is_sample_draft() => false,
            (true, View::Inbox | View::ALL_INBOXES) | (false, _) => {
                // The open thread stays listed under Unread even once it is read, unless it
                // was read already when Unread was picked.
                !self.done[i]
                    && (!self.attachments_only || self.mails[i].has_attachments == Some(true))
                    && (!self.unread_only
                        || self.mails[i].unread
                        || (i == self.selected
                            && self.unread_left_out.as_ref()
                                != Some(&self.thread_key(&self.mails[i]))))
            }
            (true, _) => false,
        }
    }

    fn step(&mut self, delta: isize, cx: &mut Context<Self>) {
        if self.palette {
            self.palette_step(delta, cx);
        } else if self.pane == Pane::Sidebar {
            let len = self.sidebar_now().rows().len();
            self.sidebar_cursor = keyboard::step(self.sidebar_cursor, delta, len);
            self.reveal_cursor.set(true);
        } else if delta.abs() == 1 && self.aimless() {
            // No split, no row lit: the first J or K lights the one it moves from.
            self.list_cursor = true;
            self.reveal_row.set(true);
        } else {
            self.picked.clear();
            self.pick_end = None;
            self.list_cursor = true;
            // Moved on: a thread asked for earlier does not take over when it is listed.
            self.open_when_listed = None;
            let visible = self.visible();
            if let Some(pos) = visible.iter().position(|i| *i == self.selected) {
                let next = keyboard::step(pos, delta, visible.len());
                self.open(visible[next]);
                // No split: J and K move along the list, opening nothing until Return.
                if self.list_fills() {
                    self.load_selected(cx);
                } else {
                    self.open_selected(cx);
                }
                if next == 0 {
                    // The top, with the heading above the first thread.
                    self.list_scroll.set_offset(gpui::point(px(0.), px(0.)));
                } else {
                    self.reveal_row.set(true);
                }
            }
        }
        cx.notify();
    }

    /// Home and End: the first or last thread, palette row or sidebar row.
    fn step_to_end(&mut self, last: bool, cx: &mut Context<Self>) {
        let far = if last { isize::MAX / 2 } else { isize::MIN / 2 };
        self.step(far, cx);
    }

    /// G then a letter, from anywhere in the window.
    fn go_to(&mut self, view: View, cx: &mut Context<Self>) {
        if self.window_covered() {
            return;
        }
        self.leave_sidebar(cx);
        // Under All inboxes, to every account's: G then T goes to every account's Trash.
        let view = if self.every_mode() {
            View::every(view)
        } else {
            view
        };
        self.select_mailbox(view, cx);
    }

    /// ⌘1 to ⌘9.
    fn go_number(&mut self, n: usize, cx: &mut Context<Self>) {
        if self.window_covered() {
            return;
        }
        let Some(row) = n
            .checked_sub(1)
            .and_then(|i| self.sidebar_now().numbered().get(i).cloned())
        else {
            return;
        };
        self.leave_sidebar(cx);
        self.go_to_row(row, cx);
    }

    /// Opens a thread and records the previous one so Back can return to it.
    fn open(&mut self, i: usize) {
        if i != self.selected {
            self.back.push(self.selected);
            self.forward.clear();
            self.selected = i;
        }
    }

    fn can_go_back(&self) -> bool {
        self.back.iter().any(|i| !self.done[*i])
    }

    fn can_go_forward(&self) -> bool {
        self.forward.iter().any(|i| !self.done[*i])
    }

    fn go_back(&mut self, cx: &mut Context<Self>) {
        // Skip threads that were marked done in the meantime.
        while let Some(i) = self.back.pop() {
            if !self.done[i] {
                self.forward.push(self.selected);
                self.selected = i;
                break;
            }
        }
        self.open_selected(cx);
        cx.notify();
    }

    fn go_forward(&mut self, cx: &mut Context<Self>) {
        while let Some(i) = self.forward.pop() {
            if !self.done[i] {
                self.back.push(self.selected);
                self.selected = i;
                break;
            }
        }
        self.open_selected(cx);
        cx.notify();
    }
}

// ---------------------------------------------------------------- helpers

/// Breaks a title into lines for `width` (in points) at `size`, the way a typesetter
/// would: only at spaces (so "(PR #3345)" or "owner/repo" never split), and balanced, so
/// the lines are about even and the last is never a lone word. The breaks are returned as
/// newlines in place of those spaces, so character positions do not change.
fn balance_title(text: &str, size: f32, width: f32, cx: &App) -> String {
    if width <= 0. || !text.contains(' ') {
        return text.to_string();
    }
    let measure =
        |s: &str| -> f32 { text_width_in(s, size, crate::theme::SANS, SUBJECT_WEIGHT, cx) };
    let words: Vec<&str> = text.split(' ').collect();
    let widths: Vec<f32> = words.iter().map(|w| measure(w)).collect();
    let space = measure(" ");
    // Greedy line filling at a given width: the index of the first word of each line.
    let fill = |limit: f32| -> Vec<usize> {
        let mut starts = vec![0];
        let mut line = 0.;
        for (i, w) in widths.iter().enumerate() {
            let next = if line == 0. { *w } else { line + space + w };
            if next > limit && line > 0. {
                starts.push(i);
                line = *w;
            } else {
                line = next;
            }
        }
        starts
    };
    // A little slack: the italic tail and kerning make real lines slightly wider.
    let limit = width * 0.97;
    let lines = fill(limit).len();
    if lines == 1 {
        return text.to_string();
    }
    // The narrowest width that still needs no more lines than that: balanced lines.
    let (mut lo, mut hi) = (limit * 0.4, limit);
    for _ in 0..14 {
        let mid = (lo + hi) / 2.;
        if fill(mid).len() <= lines {
            hi = mid;
        } else {
            lo = mid;
        }
    }
    // Not quite that narrow: lines fill at least four fifths of the room, so a long title
    // reads wide rather than as a tall block.
    let starts = fill(hi.max(limit * 0.8));
    let mut out = String::with_capacity(text.len());
    for (i, word) in words.iter().enumerate() {
        if i > 0 {
            out.push(if starts.contains(&i) { '\n' } else { ' ' });
        }
        out.push_str(word);
    }
    out
}

/// An open email's subject: Geist in semibold, its lines balanced by `balance_title`.
fn subject_title(text: impl IntoElement, size: f32, color: Hsla) -> Div {
    div()
        .font_family(crate::theme::SANS)
        .font_weight(SUBJECT_WEIGHT)
        .text_size(dp(size))
        .line_height(dp(subject_line(size)))
        .text_color(color)
        .child(text)
}

/// The weight of an open email's subject (`subject_title`).
const SUBJECT_WEIGHT: FontWeight = FontWeight::SEMIBOLD;

/// The height of a line of an open email's subject at `size`.
fn subject_line(size: f32) -> f32 {
    (size * 1.25).round()
}

/// The room at either side of a big centred title on an empty pane, when it wraps.
pub(crate) const EMPTY_SIDE: f32 = 48.;

fn serif(text: &str, size: f32, color: Hsla) -> Div {
    // The tail of the title (after the last comma, or the last word) is set in italic,
    // where the script has an italic.
    let start = text
        .rfind(", ")
        .map(|i| i + 2)
        .or(text.rfind(' ').map(|i| i + 1))
        .filter(|_| crate::theme::serif_italic())
        .unwrap_or(text.len());
    let italic = HighlightStyle {
        font_style: Some(FontStyle::Italic),
        ..Default::default()
    };
    div()
        .font_family(crate::theme::serif())
        .text_size(dp(size))
        .line_height(dp((size * 1.14).round()))
        .text_color(color)
        .child(StyledText::new(text.to_string()).with_highlights([(start..text.len(), italic)]))
}

/// Shortens text to `max` characters with an ellipsis.
///
/// Used instead of GPUI's own ellipsis truncation, which in 0.2.2 can panic when the cut
/// lands inside a multi-byte character such as an emoji. The element still clips whatever
/// does not fit.
/// Two signatures for the sample account (whose id is ""): a short formatted one, the
/// default, and one in HTML with a logo, a table and colours.
fn sample_signatures(settings: &mut crate::settings::Settings) {
    let simple = settings.add_signature("");
    let studio = settings.add_signature("");
    for (id, name, html) in [
        (
            simple,
            "Work",
            "<div><b>Luan Gjokaj</b></div><div>UX Engineer &amp; Designer</div>\
             <div><a href=\"https://nimbra.me\">nimbra.me</a></div>",
        ),
        (
            studio,
            "Studio",
            "<table cellpadding=\"0\" cellspacing=\"0\"><tr>\
             <td style=\"padding-right:14px\"><img src=\"https://nimbra.me/icons/android-chrome-192x192.png\" alt=\"Nimbra logo\" width=\"48\" height=\"48\"></td>\
             <td style=\"border-left:2px solid #8b7cff;padding-left:14px\">\
             <div style=\"font-weight:600;color:#16151c\">Luan Gjokaj</div>\
             <div style=\"color:#6b6878\">Design, Nimbra Studio</div>\
             <div><a href=\"https://nimbra.me\">nimbra.me</a> · <a href=\"mailto:luan@example.com\">luan@example.com</a></div>\
             </td></tr></table>",
        ),
    ] {
        let Some(signature) = id
            .as_deref()
            .and_then(|id| settings.signatures.iter_mut().find(|s| s.id == id))
        else {
            continue;
        };
        signature.name = name.into();
        signature.html = crate::signature::clean(html);
    }
}

fn short(text: &str, max: usize) -> SharedString {
    let mut chars = text.chars();
    let head: String = chars.by_ref().take(max).collect();
    if chars.next().is_some() {
        format!("{}…", head.trim_end()).into()
    } else {
        head.into()
    }
}
/// The width of `text` on one line.
fn text_width(text: &str, size: f32, family: &'static str, cx: &App) -> f32 {
    text_width_in(text, size, family, FontWeight::NORMAL, cx)
}

/// As `text_width`, in `weight` (an open mailbox's name is drawn in medium).
///
/// Each character is laid out as drawing does, in the font that has it: Geist and the
/// serif have no Japanese, Chinese or Korean (nor the serif Cyrillic), and the system's
/// font that draws them is wider than the box a missing glyph would measure. Widths are
/// kept per character, so the cache stays as small as the characters ever shown.
pub(crate) fn text_width_in(
    text: &str,
    size: f32,
    family: &'static str,
    weight: FontWeight,
    cx: &App,
) -> f32 {
    // A character, its family, weight and size (as bits): its width.
    type Widths = HashMap<(char, &'static str, u32, u32), f32>;
    thread_local! {
        static WIDTHS: std::cell::RefCell<Widths> = Default::default();
    }
    let system = cx.text_system();
    let mut font = None;
    WIDTHS.with(|widths| {
        let mut widths = widths.borrow_mut();
        text.chars()
            .map(|c| {
                *widths
                    .entry((c, family, weight.0.to_bits(), size.to_bits()))
                    .or_insert_with(|| {
                        let font = *font.get_or_insert_with(|| {
                            system.resolve_font(&gpui::Font {
                                weight,
                                ..gpui::font(family)
                            })
                        });
                        f32::from(system.layout_width(font, px(size), c))
                    })
            })
            .sum()
    })
}
/// The mailboxes that are an inbox, one account's or every account's: Done archives there,
/// Snooze and Move to take the thread out.
fn inbox_like(view: View) -> bool {
    nimbra_core::listing::inbox_like(view)
}

/// A stable number per mailbox, for element ids (the one its store record goes by).
fn view_key(view: View) -> usize {
    nimbra_core::listing::view_number(view)
}

fn card(t: &Theme) -> Div {
    div()
        .bg(t.hover)
        .border_1()
        .border_color(t.border)
        .rounded(dp(12.))
}

// ---------------------------------------------------------------- panes

impl Nimbra {
    /// Shown in place of the mail panes while signed out, signing in, loading or failed.
    fn status_screen(&self, t: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let servers = self.servers_of(&self.account_id);
        let own_servers = self.own_servers();
        let jmap = self.kind_of(&self.account_id) == Some(AccountKind::Jmap);
        let jmap_password = jmap && self.jmap_password(&self.account_id);
        let gmail_password = servers.is_some_and(|s| s.is_gmail());
        let microsoft = self.is_microsoft(&self.account_id);
        // No account yet, while Google's sign-in is closed to new accounts: Gmail comes in
        // with an app password (`add_account::GOOGLE_SIGN_IN_FOR_NEW`).
        let first_gmail = !add_account::GOOGLE_SIGN_IN_FOR_NEW && self.settings.accounts.is_empty();
        let (title, message, action): (SharedString, SharedString, Option<SharedString>) =
            match &self.status {
                Status::SignedOut if microsoft => (
                    t!("app-status-sign-in-again"),
                    t!("app-status-microsoft-ended"),
                    Some(t!("app-status-sign-in")),
                ),
                Status::SigningIn if microsoft => (
                    t!("app-status-waiting-microsoft"),
                    t!("app-status-finish-in-browser"),
                    None,
                ),
                Status::SignedOut if gmail_password => (
                    t!("app-status-sign-in-again"),
                    t!("app-status-google-app-password"),
                    Some(t!("app-status-sign-in")),
                ),
                Status::SignedOut if jmap_password => (
                    t!("app-status-sign-in-again"),
                    t!("app-status-jmap-password"),
                    Some(t!("app-status-sign-in")),
                ),
                Status::SignedOut if jmap => (
                    t!("app-status-sign-in-again"),
                    t!("app-status-jmap-token"),
                    Some(t!("app-status-sign-in")),
                ),
                Status::SignedOut if own_servers => (
                    t!("app-status-sign-in-again"),
                    t!("app-status-own-servers"),
                    Some(t!("app-status-sign-in")),
                ),
                Status::SignedOut if first_gmail => (
                    t!("app-status-connect"),
                    t!("app-status-first-gmail"),
                    Some(t!("app-status-add-gmail")),
                ),
                Status::SignedOut => (
                    t!("app-status-connect"),
                    t!("app-status-google"),
                    Some(t!("app-status-connect-gmail")),
                ),
                Status::SigningIn => (
                    t!("app-status-waiting-google"),
                    t!("app-status-finish-in-browser"),
                    None,
                ),
                Status::Failed(reason) => (
                    t!("app-status-failed"),
                    reason.clone(),
                    Some(t!("app-status-try-again")),
                ),
                _ if self.waiting_for_keychain() => {
                    (t!("app-status-waiting-secrets"), keychain_waiting(), None)
                }
                _ => (
                    t!("app-status-fetching"),
                    self.busy_note()
                        .unwrap_or_else(|| t!("app-status-few-seconds")),
                    None,
                ),
            };
        // The first thing a new user sees (signed out, no account yet): the icon, and the
        // screen coming in one part after another.
        let welcome = self.status == Status::SignedOut && self.settings.accounts.is_empty();
        // On it, the providers' cards (Add account's), in place of a button that opens them.
        let cards = welcome.then(|| self.welcome_choices(t, cx)).flatten();
        let message = if cards.is_some() {
            t!("app-welcome-private")
        } else {
            message
        };
        let action = action.filter(|_| cards.is_none());
        let motion = welcome && !crate::system::reduces_motion();
        // A new user's very first look: a hello with the animation (once, ever).
        if welcome && !self.settings.welcomed {
            cx.spawn(async move |this, cx| {
                this.update(cx, |this, cx| this.play_welcome(cx)).ok();
            })
            .detach();
        }
        let enter = |part: usize, element: AnyElement| -> AnyElement {
            if motion {
                welcome_entrance(part, element)
            } else {
                element
            }
        };
        let icon = welcome.then(|| enter(0, welcome_icon(t, motion)));
        let action_row = action.map(|label| {
            div()
                .pt(dp(10.))
                .flex()
                .gap(dp(8.))
                .child(crate::ui::glow(
                    button(t, ButtonKind::Primary, &label, None)
                        .id("status-action")
                        .press_soft()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if matches!(this.status, Status::Failed(_)) {
                                this.try_again(cx);
                            } else if first_gmail && this.status == Status::SignedOut {
                                this.open_account_sheet_for_gmail(cx);
                            } else {
                                this.sign_in(cx);
                            }
                        })),
                    "status-action",
                    true,
                ))
                // Signed out of Gmail (or never in): any other address works too.
                .when(self.status == Status::SignedOut && !own_servers, |d| {
                    d.child(
                        button(
                            t,
                            ButtonKind::Secondary,
                            &t!("app-status-other-address"),
                            None,
                        )
                        .id("status-other")
                        .press_soft()
                        .on_click(
                            cx.listener(|this, _, _, cx| this.open_account_sheet_for_address(cx)),
                        ),
                    )
                })
                .into_any_element()
        });
        // Under Add Gmail: Google's own sign-in, for a Google account that used it before
        // (it takes no new place under Google's cap). While it waits on Google: a way out,
        // as Google's page can be a dead end (its cap reached) that never comes back.
        let (dim, bright, accent) = (t.text3, t.text, t.violet);
        type OnClick = Box<dyn Fn(&gpui::ClickEvent, &mut Window, &mut App)>;
        let quiet_link =
            |id: &'static str, lead: SharedString, label: SharedString, on_click: OnClick| {
                div()
                    .pt(dp(4.))
                    .flex()
                    .gap(dp(4.))
                    .text_size(dp(13.))
                    .text_color(dim)
                    .child(lead)
                    .child(
                        div()
                            .id(id)
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(accent)
                            .cursor_pointer()
                            .hover(move |s| s.text_color(bright).underline())
                            .child(label)
                            .on_click(on_click),
                    )
                    .into_any_element()
            };
        let google_link =
            (first_gmail && self.config.is_some() && cards.is_none()).then(|| match self.status {
                Status::SignedOut => quiet_link(
                    "status-google",
                    t!("app-google-before"),
                    t!("app-use-google-sign-in"),
                    Box::new(cx.listener(|this, _, _, cx| this.sign_in(cx))),
                ),
                Status::SigningIn => quiet_link(
                    "status-app-password",
                    t!("app-google-stuck"),
                    t!("app-use-app-password"),
                    Box::new(cx.listener(|this, _, _, cx| {
                        this.status = Status::SignedOut;
                        this.open_account_sheet_for_gmail(cx);
                    })),
                ),
                _ => div().into_any_element(),
            });
        div()
            .flex_1()
            .min_w(dp(0.))
            .h_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(dp(14.))
            // A title too long for one line wraps centred, clear of the pane's edges.
            .px(dp(EMPTY_SIDE))
            .text_center()
            .bg(t.surface)
            .children(icon)
            .child(enter(1, serif(&title, 56., t.text).into_any_element()))
            .child(enter(
                2,
                div()
                    .max_w(dp(560.))
                    .text_center()
                    .text_size(dp(15.))
                    .line_height(dp(24.))
                    .text_color(t.text2)
                    .child(message)
                    .into_any_element(),
            ))
            .children(action_row.map(|row| enter(3, row)))
            .children(
                cards.map(|cards| enter(3, div().pt(dp(10.)).child(cards).into_any_element())),
            )
            .children(google_link.map(|link| enter(4, link)))
    }
}

/// How long the welcome screen takes to come in, and how far apart its parts start.
const WELCOME_IN: Duration = Duration::from_millis(2000);
const WELCOME_PART: f32 = 0.12;
/// One part's own rise, as a share of `WELCOME_IN`.
const WELCOME_RISE: f32 = 0.6;

/// A part of the welcome screen rising into place and fading in, after the ones above it.
fn welcome_entrance(part: usize, element: AnyElement) -> AnyElement {
    div()
        .relative()
        .child(element)
        .with_animation(
            ("welcome-in", part),
            Animation::new(WELCOME_IN),
            move |d, delta| {
                let start = part as f32 * WELCOME_PART;
                let local = ((delta - start) / WELCOME_RISE).clamp(0., 1.);
                // Ease out (cubic): it rises from a little way down and settles gently,
                // fading in on a slower curve (smoothstep) so it never flashes up.
                let eased = 1. - (1. - local).powi(3);
                let shown = local * local * (3. - 2. * local);
                d.opacity(shown).top(dp(24. * (1. - eased)))
            },
        )
        .into_any_element()
}

/// The app icon over a soft glow that slowly breathes (still when the Mac asks for less
/// motion).
fn welcome_icon(t: &Theme, motion: bool) -> AnyElement {
    const SIZE: f32 = 112.;
    let image = gpui::img(if t.dark {
        settings_window::APP_ICON_DARK.clone()
    } else {
        settings_window::APP_ICON.clone()
    })
    .size_full();
    let glow = |level: f32| {
        shadow(
            c(crate::theme::primary().0, 0.28 + 0.2 * level),
            16.,
            40. + 16. * level,
            -8.,
        )
    };
    let icon = div()
        .size(dp(SIZE))
        .rounded(dp(SIZE / 4.))
        .shadow(vec![glow(0.)])
        .child(image);
    let icon = if motion {
        icon.with_animation(
            "welcome-glow",
            Animation::new(Duration::from_millis(4200)).repeat(),
            move |d, delta| {
                // Up and down once a cycle, smoothly.
                let level = 0.5 - 0.5 * (delta * std::f32::consts::TAU).cos();
                d.shadow(vec![glow(level)])
            },
        )
        .into_any_element()
    } else {
        icon.into_any_element()
    };
    div().pb(dp(10.)).child(icon).into_any_element()
}

impl Render for Nimbra {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // The main window's own composer (`desk.rs`), whichever window has the keyboard.
        let main = self.on_desk(None, cx, |this, cx| this.render_main(window, cx));
        // A dragged card lands or flies back over everything once let go (`glide.rs`).
        div()
            .size_full()
            .child(main)
            .child(crate::glide::layer(window))
    }
}

impl Nimbra {
    fn render_main(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        // The window the notices are attached to (`popup::enter`), and its display, which
        // they open on as they are placed by its frame.
        crate::popup::note_main(window);
        self.display = crate::popup::display_of(window, cx);
        crate::ui::note_main_display(self.display);
        // A window that only moves is not drawn again (GPUI, `Window::bounds_changed`), so
        // its frame and display are kept here too: the Undo pill opens at once, before the
        // next frame, and placed by the old ones it showed off its window after a move to
        // another screen.
        if self._placement.is_none() {
            self._placement = Some(cx.observe_window_bounds(window, |this, window, cx| {
                this.frame = Some(window.bounds());
                let display = crate::popup::display_of(window, cx);
                if display != this.display {
                    crate::ui::note_main_display(display);
                    // Another screen: the size picked may fit now, or no longer.
                    this.refit_zoom(cx);
                }
                this.display = display;
            }));
        }
        // Every window draws at the interface zoom.
        crate::ui::apply_zoom(window);
        self.fit_panes(window, cx);
        if self._activation.is_none() {
            self._activation = Some(cx.observe_window_activation(window, |this, window, cx| {
                if window.is_window_active() {
                    this.apple_contacts_activated(cx);
                    // Back from another device or Gmail on the web: a draft open here may
                    // have been sent or deleted there.
                    this.recheck_drafts(cx);
                }
            }));
            // After the first frame: nothing of it waits on the Keychain or Contacts.
            let this = cx.weak_entity();
            window.on_next_frame(move |_, cx| {
                this.update(cx, |this, cx| this.start_apple_contacts(cx))
                    .ok();
            });
        }
        if std::mem::take(&mut self.more_on_start) {
            cx.defer_in(window, |this, window, cx| {
                this.toggle_menu(Menu::More, window, cx)
            });
        }
        if std::mem::take(&mut self.shortcuts_on_start) {
            cx.defer_in(window, |this, _, cx| this.open_shortcuts(cx));
        }
        self.save_place(cx);
        self.keep_welcome_choices(cx);
        if let Some(hours) = self.snooze_on_start.take() {
            cx.defer_in(window, move |this, window, cx| {
                let mode = if hours {
                    let today = chrono::Local::now().date_naive();
                    snooze_menu::Mode::Calendar(
                        chrono::Datelike::with_day(&today, 1).unwrap_or(today),
                        true,
                    )
                } else {
                    snooze_menu::Mode::List
                };
                this.open_snooze_in(None, mode, false, window, cx)
            });
        }
        if let Some(date) = self.send_later_on_start.take() {
            cx.defer_in(window, move |this, window, cx| {
                let mode = if date {
                    let today = chrono::Local::now().date_naive();
                    snooze_menu::Mode::Calendar(
                        chrono::Datelike::with_day(&today, 1).unwrap_or(today),
                        false,
                    )
                } else {
                    snooze_menu::Mode::List
                };
                this.open_send_later_in(mode, window, cx)
            });
        }
        // The main window's desk follows it having the keyboard (`desk.rs`).
        if !self.desk_watch.iter().any(|(key, _)| key.is_none()) {
            self.watch_desk(window, None, cx);
        }
        // A window with a message being written in it closed: the message is closed as
        // the window was (its draft kept), and its desk goes.
        self.sweep_desks(cx);
        let composing_elsewhere = self.compose.is_some() && self.compose_host.is_some();
        if !composing_elsewhere {
            self.follow_modal(window, cx);
        }
        if !composing_elsewhere && let Some(focus) = self.pending_focus.take() {
            self.apply_focus(&focus, window, cx);
        }
        if let Some(after) = self.palette_after.take() {
            cx.defer_in(window, move |this, window, cx| after(this, window, cx));
        }
        let t = self.theme();
        let viewport = window.viewport_size();
        let viewport = (from_screen(viewport.width), from_screen(viewport.height));
        // The floating composer needs a concrete position before it can be dragged: where
        // the last one was left (`composer_place.rs`), or centred near the top. Docked, the
        // card is not drawn and keeps its own height.
        let kept = self
            .composer_place
            .card_in(viewport, COMPOSER_MIN)
            .filter(|_| !self.compose_docked());
        for picture in self.editor_pictures_dropped.drain(..) {
            let _ = window.drop_image(picture);
        }
        let floating = !composing_elsewhere && !self.compose_docked();
        if let Some(composer) = &mut self.compose
            && composer.position.is_none()
            && !composing_elsewhere
        {
            if let Some((x, y, w, h)) = kept {
                composer.position = Some((x, y));
                composer.size = (w, h);
            } else {
                composer.size = fit_card(composer.size, viewport);
                composer.position = Some((
                    ((viewport.0 - composer.size.0) / 2.).max(0.),
                    96f32.min(viewport.1 - composer.size.1).max(0.),
                ));
            }
        }
        // Never larger than the window, which may have narrowed since it opened (a tiling
        // window manager, the window dragged smaller), nor left out of it further than a
        // drag may take it (`drag_composer`).
        if let Some(composer) = &mut self.compose
            && floating
            && composer.grab.is_none()
            && let Some((x, y)) = composer.position
        {
            let size = fit_card(composer.size, viewport);
            let at = (
                x.min(viewport.0 - 80.).max(80. - size.0),
                y.min(viewport.1 - 60.).max(0.),
            );
            if size != composer.size || at != (x, y) {
                composer.size = size;
                composer.position = Some(at);
            }
        }
        // Measure the display's frame interval from back-to-back frames (an animation keeps
        // them coming), smoothed; long gaps between idle frames are ignored.
        let now = std::time::Instant::now();
        let mut since_last = 0.;
        if let Some(last) = self.last_frame {
            let dt = now.duration_since(last).as_secs_f32();
            since_last = dt;
            if (0.004..0.035).contains(&dt) {
                let smooth = self.frame_interval.get() * 0.8 + dt * 0.2;
                self.frame_interval.set(smooth);
            }
        }
        self.last_frame = Some(now);
        self.roll_day(cx);
        self.pictures.drain_dropped(window);
        self.sync_html_view(window);
        if !composing_elsewhere {
            self.sync_editor(window, cx);
        }
        // Nothing to suggest any more (or no composer): the suggestions' window goes. Only
        // while this window has the keyboard: another's composer may be suggesting.
        if self.suggest_window.is_some()
            && self.desk_focus.is_none()
            && !self
                .compose
                .as_ref()
                .is_some_and(|c| c.suggest.as_ref().is_some_and(|s| !s.people.is_empty()))
        {
            cx.spawn(async move |this, cx| {
                this.update(cx, |this, cx| this.sync_suggestions(cx)).ok();
            })
            .detach();
        }
        // A new message (or none): show it in its window, after this frame. Only while
        // Nimbra is the app in use and its window is out: the pill floats above every app,
        // so one from a background check would land on top of whatever else is in use.
        // It waits until then, and goes away meanwhile.
        let notice = self
            .notice
            .clone()
            .filter(|_| crate::integration::app_is_active() && crate::blur::is_visible(window));
        if notice != self.notice_shown {
            self.notice_shown = notice.clone();
            let room = from_screen(window.bounds().size.width);
            let action = self
                .notice_action
                .as_ref()
                .filter(|(text, _)| notice.as_ref() == Some(text))
                .map(|(_, action)| *action);
            let toast = notice
                .as_ref()
                .map(|text| Toast::with_action(text, action, room, window.text_system()));
            cx.spawn(async move |this, cx| {
                this.update(cx, |this, cx| this.sync_notice_window(toast, cx))
                    .ok();
            })
            .detach();
        }
        // Empty, with more out there that did not come: asked again in a while.
        self.tend_unlisted(cx);
        // Infinite list: the next page starts loading a few screens before the end of the
        // list (or straight away when the list does not fill the pane yet), and one page is
        // kept ahead: a page that lands within that reach asks for the next one. A check
        // running meanwhile does not hold it up (`load_more` drops a page it outdated).
        // Not under a folded Everything else (Starred first): its rows are not shown.
        if self.more().is_some()
            && !self.loading_more
            && !(self.in_sections() && self.folded_away(list::Section::Rest))
            && (!self.list_laid_out()
                || self.near_list_end()
                || self.next_page_coming()
                || self.selecting_all.is_some())
        {
            // Decided once this frame is laid out: until then a list that has just arrived
            // has no height, and it would look as if its end were in view.
            let this = cx.weak_entity();
            window.on_next_frame(move |_, cx| {
                this.update(cx, |this, cx| {
                    // Select all picks each page as it lands, and asks for the next.
                    let selecting = this.keep_selecting_all(cx);
                    if selecting || this.near_list_end() || this.next_page_coming() {
                        this.load_more(cx);
                    }
                })
                .ok();
            });
        }
        // The loading lines fade out when what they waited for is there, instead of
        // vanishing.
        let zero_waiting_now = !self.any_visible() && self.zero_while_loading();
        let checking = (self.shows_checking() || self.holding_unlisted())
            && !self.pull_hold
            && self.pull == 0.;
        let reading = self.reader_loading();
        let searching = self.finder_open && self.finder_coming.server;
        if self.zero_line.update(zero_waiting_now)
            | self.checking_line.update(checking)
            | self.reader_line.update(reading)
            | self.finder_line.update(searching)
        {
            window.request_animation_frame();
        }
        self.frame = Some(window.bounds());
        // The update's progress stays on screen while Nimbra is the app in use. Asked of the
        // app, not of its key window: opening or clicking the card itself moves the key
        // window for a moment, and the card would close under the pointer, then reopen.
        // An update first; else a new account's first sync.
        let shown = self
            .update_progress
            .clone()
            .map(menus::Pill::Update)
            .or_else(|| self.first_sync_pill())
            .or_else(|| self.cooldown_pill())
            .filter(|_| crate::integration::app_is_active());
        // As big as the notice it turns into once the update is ready, so that notice takes
        // its place exactly.
        // Every stage is that size, so the card changes in place from one to the next
        // (checking, downloading, ready or up to date) rather than going and coming back.
        let placed = shown.as_ref().map(|p| {
            let room = from_screen(window.bounds().size.width);
            let ready = match p {
                menus::Pill::Update(p) => system_events::update_notice(&p.version),
                // As wide as an update's: the same card in the same place.
                menus::Pill::FirstSync { .. } | menus::Pill::Cooldown { .. } => {
                    system_events::update_notice("0.0.00")
                }
            };
            let ready = Toast::new(&ready, room, window.text_system());
            UpdatePlace {
                frame: self.popup_frame(window.bounds()),
                dark: self.dark,
                size: (ready.width, ready.height),
            }
        });
        let pushed = self
            .update_window
            .as_ref()
            .and_then(|floating| floating.read(cx).map(|pill| pill.progress.clone()));
        if !menus::UpdatePlace::holds(self.update_window_for, placed) || shown != pushed {
            cx.spawn(async move |this, cx| {
                this.update(cx, |this, cx| this.sync_update_window(shown, placed, cx))
                    .ok();
            })
            .detach();
        }
        if self.pull_hold && !self.fetching() {
            self.pull_hold = false;
            self.pull_done = true;
            // Close from wherever the strip is right now, so a fast refresh does not jump.
            let now = self
                .pull_anim
                .map_or(PULL_REST, |(from, to, start)| settle(from, to, start));
            self.pull_anim = Some((now, 0., std::time::Instant::now()));
            self.pull_gen += 1;
        }
        self.watch_edge(window, cx);
        self.open_new_unread(cx);
        let place = self.sidebar_place(0.);
        // 1 while the sidebar floats, down to 0 as it docks.
        let afloat = place.map_or(0., |place| place.inset / FLOAT_INSET);
        // The traffic lights travel with the sidebar (the inset is macOS's, the sidebar's
        // place is design points).
        crate::autohide::place_traffic_lights(window, place.map(|place| 18. + place.x * zoom()));
        if self.peek.moving() || self.sidebar_sliding() {
            window.request_animation_frame();
        }
        let empty = !self.any_visible();
        // An inbox known to be empty, checked again: the sky, waiting.
        // Also while it opens to what was empty last time.
        let zero_waiting = empty && self.zero_while_loading();
        let zero_shown = zero_waiting
            || match self.status {
                Status::Demo | Status::Ready => empty && self.is_zero(),
                _ => self.opening_to_zero() && !self.waiting_for_keychain(),
            };
        self.arrival = self
            .arrival
            .filter(|_| zero_shown)
            .and_then(|arrival| arrival.after(since_last));
        if self.arrival.is_some() {
            window.request_animation_frame();
        }
        self.move_sky(zero_shown, window, cx);
        let list_shown =
            !empty && self.list_open && matches!(self.status, Status::Demo | Status::Ready);

        let enabled = self.menu_state();
        div()
            .id("nimbra")
            .key_context(if self.modal_open() {
                crate::shortcuts::MODAL
            } else if self.compose.is_some() && !composing_elsewhere {
                "Composer"
            } else if self.pane == Pane::Sidebar {
                "Mail Sidebar"
            } else {
                "Mail"
            })
            .track_focus(&self.focus)
            .on_action(
                cx.listener(|this, _: &crate::input::Copy, _, cx| this.copy_reader_selection(cx)),
            )
            .on_action(cx.listener(|this, _: &Next, _, cx| this.step(1, cx)))
            .on_action(cx.listener(|this, _: &Prev, _, cx| this.step(-1, cx)))
            .on_action(cx.listener(|this, _: &First, _, cx| this.step_to_end(false, cx)))
            .on_action(cx.listener(|this, _: &Last, _, cx| this.step_to_end(true, cx)))
            .on_action(cx.listener(|this, _: &FocusSidebar, _, cx| this.focus_sidebar(cx)))
            .on_action(cx.listener(|this, _: &OpenSidebarRow, _, cx| {
                if this.pane == Pane::Sidebar && !this.palette {
                    this.open_sidebar_row(cx)
                }
            }))
            .on_action(cx.listener(|this, _: &PickThread, _, cx| this.pick_thread(cx)))
            .on_action(cx.listener(|this, _: &PickDown, _, cx| this.pick_more(1, cx)))
            .on_action(cx.listener(|this, _: &PickUp, _, cx| this.pick_more(-1, cx)))
            .on_action(cx.listener(|this, _: &OpenInWindow, _, cx| {
                if !this.palette && this.visible().contains(&this.selected) && this.aim(cx) {
                    // A draft opens to be written (as a double-click on it does).
                    if this.mailbox.base() == View::Drafts && !this.is_demo() {
                        this.open_draft(this.selected, true, cx)
                    } else {
                        this.open_message_window(this.selected, cx)
                    }
                }
            }))
            .on_action(cx.listener(|this, _: &PageDown, _, cx| this.page_message(true, cx)))
            .on_action(cx.listener(|this, _: &PageUp, _, cx| this.page_message(false, cx)))
            .on_action(cx.listener(|this, _: &ToggleShortcuts, _, cx| this.open_shortcuts(cx)))
            .on_action(cx.listener(|this, _: &GoInbox, _, cx| this.go_to(View::Inbox, cx)))
            .on_action(cx.listener(|this, _: &GoStarred, _, cx| this.go_to(View::Starred, cx)))
            .on_action(cx.listener(|this, _: &GoSnoozed, _, cx| this.go_to(View::Snoozed, cx)))
            .on_action(cx.listener(|this, _: &GoSent, _, cx| this.go_to(View::Sent, cx)))
            .on_action(cx.listener(|this, _: &GoDrafts, _, cx| this.go_to(View::Drafts, cx)))
            // Only while something is scheduled: Scheduled is not listed otherwise.
            .on_action(cx.listener(|this, _: &GoScheduled, _, cx| {
                if this.waiting_count() > 0 {
                    this.go_to(View::Scheduled, cx)
                }
            }))
            .on_action(cx.listener(|this, _: &SendScheduledNow, _, cx| {
                if this.in_scheduled() && !this.palette {
                    this.send_scheduled_now(cx)
                }
            }))
            .on_action(cx.listener(|this, _: &GoAllMail, _, cx| {
                if !this.is_demo() {
                    this.go_to(View::AllMail, cx)
                }
            }))
            .on_action(cx.listener(|this, go: &GoNumber, _, cx| this.go_number(go.0, cx)))
            // A click anywhere but the sidebar gives the keys back to the list.
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &gpui::MouseDownEvent, _, cx| {
                    if from_screen(event.position.x) > this.side_w() + FLOAT_INSET {
                        this.leave_sidebar(cx);
                    }
                }),
            )
            .on_action(cx.listener(|this, _: &MarkDone, _, cx| {
                if !this.palette && this.aim(cx) {
                    this.mark_done(cx)
                }
            }))
            .on_action(cx.listener(|this, _: &Undo, _, cx| this.undo(cx)))
            .on_action(
                cx.listener(|this, _: &Compose, _, cx| this.open_compose(ComposeKind::New, cx)),
            )
            .on_action(cx.listener(|this, _: &Reply, _, cx| {
                if this.aim(cx) {
                    this.open_compose(ComposeKind::Reply, cx)
                }
            }))
            .on_action(cx.listener(|this, _: &SendMail, _, cx| this.send_mail(cx)))
            .on_action(cx.listener(|this, _: &SaveDraft, _, cx| this.save_draft(cx)))
            .on_action(cx.listener(|this, _: &AttachFiles, _, cx| {
                if this.compose.is_some() {
                    this.pick_files(cx)
                }
            }))
            .on_action(
                cx.listener(|this, _: &SendLaterMenu, window, cx| this.open_send_later(window, cx)),
            )
            .on_action(cx.listener(|this, _: &ToggleOriginal, _, cx| this.toggle_original(cx)))
            .on_action(cx.listener(|this, _: &FocusSearch, _, cx| this.focus_search(cx)))
            .on_action(
                cx.listener(|this, _: &ToggleFullCompose, _, cx| this.toggle_compose_window(cx)),
            )
            .on_action(cx.listener(|this, _: &ToggleStar, _, cx| {
                if this.aim(cx) {
                    this.toggle_star(cx)
                }
            }))
            .on_action(cx.listener(|this, _: &MarkUnread, _, cx| {
                if this.aim(cx) {
                    this.toggle_unread(cx)
                }
            }))
            .on_action(cx.listener(|this, _: &Trash, _, cx| {
                if !this.palette && this.aim(cx) {
                    this.trash(cx)
                }
            }))
            .on_action(cx.listener(|this, _: &ReportSpam, _, cx| {
                if !this.palette && this.aim(cx) {
                    this.report_spam(cx)
                }
            }))
            .on_action(cx.listener(|this, _: &FindFromSender, _, cx| {
                if !this.palette && this.aim(cx) {
                    this.find_related(this.selected, finder::Related::From, cx)
                }
            }))
            .on_action(cx.listener(|this, _: &FindWithSender, _, cx| {
                if !this.palette && this.aim(cx) {
                    this.find_related(this.selected, finder::Related::With, cx)
                }
            }))
            .on_action(
                cx.listener(|this, _: &ToggleReaderImages, _, cx| this.toggle_reader_images(cx)),
            )
            .on_action(cx.listener(|this, _: &FindSameSubject, _, cx| {
                if !this.palette && this.aim(cx) {
                    this.find_related(this.selected, finder::Related::Subject, cx)
                }
            }))
            .on_action(cx.listener(|this, _: &TogglePalette, _, cx| {
                if this.palette {
                    this.close_palette(cx);
                } else {
                    this.open_palette(palette::PaletteMode::Commands, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &OpenSnooze, window, cx| {
                if !this.palette && !this.visible().is_empty() && !this.modal_open() && this.aim(cx)
                {
                    this.leave_sidebar(cx);
                    this.open_snooze(None, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &MoveTo, _, cx| {
                if !this.palette && this.aim(cx) {
                    this.open_palette(palette::PaletteMode::Move, cx);
                }
            }))
            // Menu items grey out when they would do nothing (`MenuState`).
            .when(enabled.open, |d| {
                d.on_action(cx.listener(|this, _: &Print, _, cx| {
                    this.print_selected(crate::print::Scope::Conversation, cx)
                }))
                .on_action(cx.listener(|this, _: &PrintMessage, _, cx| {
                    this.print_selected(crate::print::Scope::Message, cx)
                }))
            })
            .when(enabled.answer, |d| {
                d.on_action(cx.listener(|this, _: &MenuReply, _, cx| {
                    this.open_compose(ComposeKind::Reply, cx)
                }))
                .on_action(cx.listener(|this, _: &MenuReplyAll, _, cx| {
                    this.open_compose(ComposeKind::ReplyAll, cx)
                }))
                .on_action(cx.listener(|this, _: &MenuForwardMessage, _, cx| {
                    this.open_compose(ComposeKind::Forward, cx)
                }))
                .on_action(cx.listener(
                    |this, _: &MenuForwardAsAttachment, _, cx| {
                        this.open_compose(ComposeKind::ForwardAsAttachment, cx)
                    },
                ))
            })
            .when(enabled.done, |d| {
                d.on_action(cx.listener(|this, _: &MenuMarkDone, _, cx| this.mark_done(cx)))
            })
            .when(enabled.targets, |d| {
                d.on_action(cx.listener(|this, _: &MenuMarkUnread, _, cx| this.toggle_unread(cx)))
                    .on_action(cx.listener(|this, _: &MenuStar, _, cx| this.toggle_star(cx)))
                    .on_action(cx.listener(|this, _: &MenuTrash, _, cx| this.trash(cx)))
                    .on_action(cx.listener(|this, _: &MenuSnooze, window, cx| {
                        this.open_snooze(None, window, cx)
                    }))
                    .on_action(cx.listener(|this, _: &MenuMoveTo, _, cx| {
                        this.open_palette(palette::PaletteMode::Move, cx)
                    }))
            })
            .when(enabled.spam, |d| {
                d.on_action(cx.listener(|this, _: &MenuReportSpam, _, cx| this.report_spam(cx)))
            })
            .when(enabled.undo, |d| {
                d.on_action(cx.listener(|this, _: &MenuUndo, _, cx| this.undo(cx)))
            })
            .when(enabled.original, |d| {
                d.on_action(
                    cx.listener(|this, _: &MenuToggleOriginal, _, cx| this.toggle_original(cx)),
                )
            })
            .on_action(cx.listener(|this, _: &ReplyAll, _, cx| {
                if this.aim(cx) {
                    this.open_compose(ComposeKind::ReplyAll, cx)
                }
            }))
            .on_action(cx.listener(|this, _: &ForwardMessage, _, cx| {
                if this.aim(cx) {
                    this.open_compose(ComposeKind::Forward, cx)
                }
            }))
            .on_action(cx.listener(|this, _: &MenuToggleSidebar, _, cx| this.toggle_sidebar(cx)))
            .on_action(cx.listener(|this, _: &MenuSearch, _, cx| this.focus_search(cx)))
            .on_action(cx.listener(|this, _: &MenuCommandPalette, _, cx| {
                this.open_palette(palette::PaletteMode::Commands, cx)
            }))
            .on_action(cx.listener(|this, _: &MenuShortcuts, _, cx| this.open_shortcuts(cx)))
            .on_action(cx.listener(|this, _: &SelectAllThreads, _, cx| this.select_all(cx)))
            .on_action(cx.listener(|this, _: &Dismiss, window, cx| {
                // Esc during a mouse's swipe lets the row go, as releasing the button would.
                if this.mouse_swipe_up(window, cx) {
                    return;
                }
                if this.palette {
                    this.close_palette(cx);
                } else if this.menu.take().is_some() {
                    cx.notify();
                } else if this.finder_open {
                    this.close_finder(cx);
                } else if this.confirm.take().is_some() {
                    cx.notify();
                } else if this.new_label.is_some() {
                    this.close_new_label(cx);
                } else if this.account_sheet_over_main() {
                    this.close_account_sheet(cx);
                } else if this.pane == Pane::Sidebar && !this.palette {
                    this.leave_sidebar(cx);
                } else if !this.picked.is_empty() && !this.palette {
                    this.picked.clear();
                    cx.notify();
                } else if this.list_fills() && this.list_cursor && !this.palette {
                    // No split: the keyboard's lit row goes dark, as when the list first shows.
                    this.list_cursor = false;
                    cx.notify();
                } else if this.focus_restore.is_some() && !this.palette && this.compose.is_none() {
                    this.toggle_full_view(cx);
                } else if let Some(composer) = this.compose.as_mut()
                    && composer.suggest.take().is_some()
                {
                    cx.notify();
                } else if this.compose.is_some() {
                    this.request_close_compose(cx);
                } else if this.no_split() && !this.list_open && !this.palette {
                    this.show_list(true, cx);
                } else if this.mailbox.base() == View::Search
                    || !this.search.read(cx).text().is_empty()
                {
                    this.clear_search(cx);
                } else {
                    this.palette = false;
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|this, _: &Confirm, _, cx| {
                if this.palette {
                    this.run_palette(cx);
                } else if this.pane == Pane::Sidebar {
                    this.open_sidebar_row(cx);
                } else if this.list_fills() {
                    // No split: the thread under the cursor, in the list's place.
                    if this.visible().contains(&this.selected) && this.aim(cx) {
                        this.show_list(false, cx);
                        this.open_selected(cx);
                    }
                } else {
                    // Return: the open message in full view (and back).
                    this.toggle_full_view(cx);
                }
            }))
            .on_action(cx.listener(|this, _: &ToggleTheme, _, cx| this.toggle_theme(cx)))
            .on_action(cx.listener(|this, _: &MenuToggleTheme, _, cx| this.toggle_theme(cx)))
            // Here too, as the theme: the app-wide handlers reach this window only from
            // the others (updating it from inside its own dispatch does nothing).
            .on_action(cx.listener(|this, _: &ZoomIn, _, cx| this.step_zoom(1, cx)))
            .on_action(cx.listener(|this, _: &ZoomOut, _, cx| this.step_zoom(-1, cx)))
            .on_action(cx.listener(|this, _: &ActualSize, _, cx| this.set_interface_zoom(100, cx)))
            .on_action(cx.listener(|this, _: &OpenSettings, _, cx| this.open_settings(cx)))
            .on_action(cx.listener(|this, _: &Diagnostics, _, cx| {
                this.open_settings_on(Some(settings_window::Tab::Diagnostics), None, cx)
            }))
            .on_action(cx.listener(|this, _: &CheckForUpdates, _, cx| this.check_for_updates(cx)))
            .on_action(cx.listener(|this, _: &ToggleSidebar, _, cx| this.toggle_sidebar(cx)))
            .on_action(cx.listener(|this, _: &ToggleCalendar, _, cx| this.open_calendar(cx)))
            // Not under a sheet or dialog: what it is about would change beneath it.
            .when(!self.modal_open(), |d| {
                d.on_action(cx.listener(|this, _: &Back, _, cx| this.go_back(cx)))
                    .on_action(cx.listener(|this, _: &Forward, _, cx| this.go_forward(cx)))
            })
            .on_action(cx.listener(|this, _: &Reload, _, cx| this.reload(cx)))
            .on_action(cx.listener(|this, _: &MenuReload, _, cx| this.reload(cx)))
            // ⌘W hides the window on a Mac; elsewhere it goes to the tray, when there is one
            // to bring it back from.
            .on_action(|_: &HideWindow, window, cx: &mut App| {
                if cfg!(target_os = "macos") {
                    crate::blur::set_visible(window, false);
                } else if crate::tray::keeps(cx) {
                    let handle = window.window_handle();
                    cx.defer(move |cx| {
                        handle
                            .update(cx, |_, window, cx| crate::tray::put_away(window, cx))
                            .ok();
                    });
                }
            })
            .on_action(|_: &Minimize, window, _| window.minimize_window())
            .on_action(|_: &Quit, _, cx: &mut App| cx.quit())
            .on_mouse_move(cx.listener(|this, event: &gpui::MouseMoveEvent, _, cx| {
                if this.mail_views.pointer_moved(event.position) {
                    cx.notify();
                }
                let Some((start, width)) = this.list_grab else {
                    return;
                };
                if event.pressed_button != Some(MouseButton::Left) {
                    this.list_grab = None;
                    this.keep_list_width(cx);
                    return;
                }
                this.list_width =
                    (width + from_screen(event.position.x) - start).clamp(LIST_MIN, LIST_MAX);
                cx.notify();
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if this.list_grab.take().is_some() {
                        this.keep_list_width(cx);
                    }
                }),
            )
            .on_action(cx.listener(|this, _: &ToggleList, _, cx| this.toggle_list(cx)))
            .on_action(cx.listener(|this, _: &MenuToggleList, _, cx| this.toggle_list(cx)))
            .relative()
            .flex()
            .size_full()
            .font_family(crate::theme::SANS)
            .text_size(dp(13.))
            .line_height(dp(18.))
            .text_color(t.text)
            // The room the docked sidebar takes. The sidebar itself is drawn over it, so
            // floating in does not move or re-wrap anything. As it docks, what is around the
            // panel is filled (the panel's own shape is erased out of it).
            .child(
                div()
                    .flex_none()
                    .h_full()
                    .w(dp(self.sidebar_width(0.)))
                    .when(afloat > 0., |d| d.bg(t.surface)),
            )
            .map(|d| match self.status {
                _ if zero_shown => d.child(self.zero(&t, self.zero_line.showing(), cx)),
                Status::Ready if empty && (self.next_page_coming() || self.holding_unlisted()) => {
                    d.child(self.skeleton(&t))
                }
                Status::Demo | Status::Ready if empty => d.child(self.empty_mailbox(&t, cx)),
                Status::Demo | Status::Ready => {
                    d.children(self.list_slot(&t, window, cx)).map(|d| {
                        if self.list_fills() {
                            d
                        } else if self.picked.len() >= 2 {
                            d.child(self.bulk_pane(&t, cx))
                        } else {
                            d.child(self.reading(&t, cx))
                        }
                    })
                }
                Status::Loading if self.waiting_for_keychain() => {
                    d.child(self.status_screen(&t, cx))
                }
                Status::Loading => d.child(self.skeleton(&t)),
                _ => d.child(self.status_screen(&t, cx)),
            })
            .when_some(
                self.calendar_open
                    .then(|| self.calendar_panel.clone())
                    .flatten(),
                |d, panel| d.child(panel),
            )
            .when(self.offline && !list_shown && place.is_none(), |d| {
                // No list and no reload button to carry it.
                d.child(
                    div()
                        .id("offline-dot")
                        .absolute()
                        .left(dp(8.))
                        .top(dp(22.))
                        .size(dp(6.))
                        .rounded_full()
                        .bg(t.amber)
                        .tooltip(tip(t.dark, self.offline_label(), "")),
                )
            })
            .when_some(place, |d, place| {
                let floating = afloat > 0.;
                let radius = FLOAT_RADIUS * afloat;
                let height = viewport.1 - 2. * place.inset;
                d.when(floating, |d| {
                    // The panel is the docked sidebar's material, see-through to the blurred
                    // desktop. The window's blur is only of what is behind the window, so
                    // what is painted under the panel is erased in its exact shape: its
                    // shadow (which is filled) too, leaving it only around the outside.
                    d.child(
                        div()
                            .absolute()
                            .left(dp(place.x))
                            .top(dp(place.inset))
                            .w(dp(self.side_w()))
                            .h(dp(height))
                            .rounded(dp(radius))
                            .shadow(vec![shadow(t.shadow.opacity(afloat), 10., 30., -6.)]),
                    )
                    .child(
                        div()
                            .absolute()
                            .left(dp(place.x))
                            .top(dp(place.inset))
                            .w(dp(self.side_w()))
                            .h(dp(height))
                            .child(crate::erase::rounded(radius, t.surface)),
                    )
                })
                .child(
                    div()
                        .absolute()
                        .left(dp(place.x))
                        .top(dp(place.inset))
                        .w(dp(self.side_w()))
                        .h(dp(height))
                        .overflow_hidden()
                        .occlude()
                        .when(floating, |d| d.rounded(dp(radius)).bg(t.sidebar))
                        // Conversations dragged over it shrink, so its rows show past them.
                        .on_drag_move::<drag_threads::DraggedThreads>(|event, _, _| {
                            crate::glide::over_zone(event.bounds.contains(&event.event.position));
                        })
                        // Moved up by the gap, so that docking shifts nothing vertically.
                        .child(
                            div()
                                .absolute()
                                .left_0()
                                .top(dp(-place.inset))
                                .w(dp(self.side_w()))
                                .h(dp(viewport.1 - place.inset))
                                .child(self.sidebar(&t, floating, cx)),
                        )
                        // Over the contents, so it takes no width from them.
                        .when(floating, |d| {
                            d.child(
                                div()
                                    .absolute()
                                    .inset_0()
                                    .rounded(dp(radius))
                                    .border_1()
                                    .border_color(t.border_strong.opacity(afloat)),
                            )
                        }),
                )
                // Its right edge: drag to resize, docked or floating; double-click for the
                // usual width. Out here, over the sidebar and the pane beside it, where
                // nothing clips or covers it.
                // Dragging it follows the pointer over the whole window: the sidebar keeps its
                // moves from the window's own listeners, so shrinking would stop at once.
                .when(self.sidebar_grab.is_some(), |d| {
                    d.child(self.sidebar_drag(cx))
                })
                // Deferred: painted after the panes, which would cover its right half.
                .child(gpui::deferred(
                    div()
                        .id("sidebar-resize")
                        // Takes the press itself: what is under it (the list, under a
                        // floating sidebar) must not take it as a click.
                        .occlude()
                        .absolute()
                        .left(dp(place.x + self.side_w() - 4.))
                        .top(dp(place.inset))
                        .w(dp(8.))
                        .h(dp(height))
                        .cursor(gpui::CursorStyle::ResizeLeftRight)
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, event: &gpui::MouseDownEvent, _, cx| {
                                cx.stop_propagation();
                                if event.click_count == 2 {
                                    this.sidebar_grab = None;
                                    this.settings.sidebar_width =
                                        crate::settings::Settings::default().sidebar_width;
                                    this.save_settings(cx);
                                } else {
                                    this.sidebar_grab =
                                        Some((from_screen(event.position.x), this.side_w()));
                                }
                                cx.notify();
                            }),
                        ),
                ))
                .child(self.window_controls(&t, place.x, place.inset, cx))
                .child(self.reload_control(
                    &t,
                    place.x,
                    place.inset,
                    list_shown,
                    cx,
                ))
            })
            // A press on a row, with Swipe with the mouse on, followed anywhere in the
            // window (`swiping.rs`). Whether or not the sidebar is on screen.
            .when(self.swipes.mouse, |d| d.child(self.mouse_swipe_events(cx)))
            .when(self.palette && !empty, |d| d.child(self.palette(&t, cx)))
            .when(
                self.compose.is_some() && !composing_elsewhere && !self.compose_docked(),
                |d| d.child(self.compose_view(&t, viewport, None, cx)),
            )
            .when(self.new_label.is_some(), |d| {
                d.child(self.new_label_view(&t, cx))
            })
            .when(self.account_sheet_over_main(), |d| {
                d.child(self.account_sheet_view(&t, cx))
            })
            .when(self.confirm.is_some(), |d| {
                d.child(self.confirm_view(&t, cx))
            })
            .when(self.finder_open, |d| d.child(self.finder_view(&t, cx)))
            // On Linux the notices at the bottom are drawn here, over everything else
            // (`menus::NOTICES_IN_WINDOW`).
            .children(self.inline_notice_views(viewport))
            .children(self.inline_menu_view(window.window_handle(), cx))
    }
}

/// The floating composer's size, made to fit a window `viewport` big (design points): no
/// larger than the window less a margin, and no smaller than `COMPOSER_MIN` where there is
/// room for it.
fn fit_card(size: (f32, f32), viewport: (f32, f32)) -> (f32, f32) {
    const MARGIN: f32 = 12.;
    let fit = |length: f32, room: f32, min: f32| {
        let room = (room - 2. * MARGIN).max(1.);
        length.min(room).max(min.min(room))
    };
    (
        fit(size.0, viewport.0, COMPOSER_MIN.0),
        fit(size.1, viewport.1, COMPOSER_MIN.1),
    )
}

/// A profile photo's bytes as an image, if they are one of the formats Google serves, no
/// larger than it is drawn (`pictures::small_photo`). Off the main thread.
fn photo_image(bytes: Vec<u8>) -> Option<Arc<gpui::Image>> {
    let bytes = pictures::small_photo(bytes)?;
    let format = if bytes.starts_with(&[0x89, b'P', b'N', b'G']) {
        gpui::ImageFormat::Png
    } else if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        gpui::ImageFormat::Jpeg
    } else if bytes.len() > 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        gpui::ImageFormat::Webp
    } else if bytes.starts_with(b"GIF8") {
        gpui::ImageFormat::Gif
    } else {
        return None;
    };
    Some(Arc::new(gpui::Image::from_bytes(format, bytes)))
}

/// The signed-in account's avatar: its profile photo, or its initial.
fn me_avatar(photo: Option<&Arc<gpui::Image>>, initials: &str, size: f32) -> AnyElement {
    match photo {
        // The photo full size, the hairline over it (`ui::avatar_ring`), so it stays centred.
        Some(photo) => div()
            .relative()
            .flex_none()
            .size(dp(size))
            .child(
                gpui::img(photo.clone())
                    .absolute()
                    .top_0()
                    .left_0()
                    .size(dp(size))
                    .rounded_full(),
            )
            .child(crate::ui::avatar_ring(size))
            .into_any_element(),
        None => avatar(Tone::Graphite, initials, size).into_any_element(),
    }
}

impl Nimbra {
    /// While the sidebar's edge is dragged: its width follows the pointer anywhere in the
    /// window, and is kept when the button is let go.
    fn sidebar_drag(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let entity = cx.entity();
        gpui::canvas(
            |_, _, _| {},
            move |_, _, window, _| {
                let moved = entity.clone();
                window.on_mouse_event(move |event: &gpui::MouseMoveEvent, phase, _, cx| {
                    if phase != gpui::DispatchPhase::Bubble {
                        return;
                    }
                    moved.update(cx, |this, cx| {
                        let Some((start, width)) = this.sidebar_grab else {
                            return;
                        };
                        if event.pressed_button != Some(MouseButton::Left) {
                            this.sidebar_grab = None;
                            this.save_settings(cx);
                        } else {
                            this.settings.sidebar_width = (width + from_screen(event.position.x)
                                - start)
                                .clamp(SIDEBAR_MIN, SIDEBAR_MAX);
                        }
                        cx.notify();
                    });
                });
                let released = entity.clone();
                window.on_mouse_event(move |_: &gpui::MouseUpEvent, phase, _, cx| {
                    if phase == gpui::DispatchPhase::Bubble {
                        released.update(cx, |this, cx| {
                            if this.sidebar_grab.take().is_some() {
                                this.save_settings(cx);
                                cx.notify();
                            }
                        });
                    }
                });
            },
        )
        .absolute()
        .size_0()
    }
}

#[cfg(test)]
mod forward_tests {
    use super::*;

    #[test]
    fn a_forward_sends_the_message_as_it_was() {
        let mails = crate::data::inbox();
        let mail = mails
            .iter()
            .find(|m| m.html.as_deref().is_some_and(|h| h.contains("<table")))
            .expect("sample HTML mail");
        let source = Source::latest(mail);
        let answered = nimbra_core::composing::answer(
            nimbra_core::composing::Answer::Forward,
            &nimbra_core::composing::Source {
                subject: &source.subject,
                sender: &source.sender,
                header: &source.header,
                body: &source.body,
                html: source.html.as_deref(),
                reply_to: None,
                fallback_to: None,
                fallback_all: &[],
            },
            &["luan@example.com"],
            "Tue",
            false,
        );
        let quote = answered.quoted_html.expect("an HTML forward");
        let sent = crate::editor::message_html_quoting("<div>FYI</div>", None, &quote);
        // What was written, then Gmail's forward block with the original's markup.
        assert!(
            sent.starts_with(
                "<div dir=\"ltr\"><div>FYI</div></div><br><div class=\"gmail_quote\">"
            )
        );
        for kept in [
            "<h2>What I would keep</h2>",
            "<a href=\"https://example.com/nimbra-moodboard\">nimbra-moodboard</a>",
            "<img src=\"https://example.com/aurora-reference.png\" alt=\"Aurora reference\" width=\"560\">",
            "<th align=\"right\">Votes</th>",
            "<p>Thanks,<br>Elena</p>",
        ] {
            assert!(sent.contains(kept), "{kept} in {sent}");
        }
        // Its style sheet stays, kept to the forwarded message: its dark mode too, never
        // the page or what is written above it.
        assert!(sent.contains("<style>.nimbra-forwarded{"), "{sent}");
        assert!(sent.contains("@media (prefers-color-scheme: dark){.nimbra-forwarded{"));
        assert!(!sent.contains("body{") && !sent.contains("}a{"));
        // Found again when the draft is saved.
        assert_eq!(
            crate::editor::draft_parts(&sent)
                .map(|(own, _)| own)
                .as_deref(),
            Some("<div>FYI</div>")
        );
    }

    #[test]
    fn a_forward_as_attachment_sends_the_message_as_it_arrived() {
        let mails = crate::data::inbox();
        let mail = mails
            .iter()
            .find(|m| m.html.as_deref().is_some_and(|h| h.contains("<table")))
            .expect("sample HTML mail");
        let mut source = Source::latest(mail);
        let forward = |source: &Source| {
            nimbra_core::composing::answer(
                ComposeKind::ForwardAsAttachment.answer(),
                &nimbra_core::composing::Source {
                    subject: &source.subject,
                    sender: &source.sender,
                    header: &source.header,
                    body: &source.body,
                    html: source.html.as_deref(),
                    reply_to: None,
                    fallback_to: None,
                    fallback_all: &[],
                },
                &["luan@example.com"],
                "Tue",
                false,
            )
        };
        // Sample mail has no key: forwarded as Forward is, quoted, with its own files.
        let fallback = forward(&source);
        assert!(fallback.quoted.is_some() && fallback.quoted_html.is_some());
        assert_eq!(fallback.kept, source.header.attachments);
        // With its key: one file, the message as it arrived, and nothing quoted.
        source.header.key = "18c2f".into();
        let answered = forward(&source);
        assert_eq!(answered.subject, format!("Fwd: {}", source.subject));
        assert!(answered.quoted.is_none() && answered.quoted_html.is_none());
        assert!(answered.to.is_empty() && answered.reply.is_none());
        let [eml] = answered.kept.as_slice() else {
            panic!("one attachment: {:?}", answered.kept);
        };
        assert_eq!(eml.message_id, "18c2f");
        assert_eq!(eml.attachment_id, mail::ORIGINAL);
        assert_eq!(eml.mime, "message/rfc822");
        assert!(eml.name.ends_with(".eml"), "{}", eml.name);
        // Not known until it is read at send (`file_size` shows nothing for it).
        assert_eq!(eml.size, 0);
        assert_eq!(file_size(eml.size), "");
    }
}

#[cfg(test)]
mod header_tests {
    use super::*;

    #[test]
    fn a_pop_up_shadow_fades_inside_its_window() {
        // On Linux a pop-up draws no shadow and its window is its card (`POPUP_OWN_SHADOW`).
        if !POPUP_OWN_SHADOW {
            assert_eq!(MENU_MARGIN, 0.);
            assert!(popup_shadows(&Theme::of(true)).is_empty());
            return;
        }
        let (down, blur, spread) = POPUP_SHADOW;
        // How far the shadow reaches past the card, below and to the sides.
        // GPUI's shader draws a shadow out to 3 times its blur (see `shaders.metal`).
        let below = down + spread + 3. * blur;
        let sides = spread + 3. * blur;
        assert!(
            below <= MENU_MARGIN && sides <= MENU_MARGIN,
            "{below} {sides}"
        );
    }

    #[test]
    fn the_list_header_fits_at_every_width() {
        let used = |fit: HeaderFit, switch: f32, offline: Option<f32>| {
            let pill = offline.map_or(0., |w| HEADER_GAP + if fit.words { w } else { 22. });
            switch + pill + HEADER_GAP + fit.compose.width()
        };
        for list in 300..=720 {
            let room = list as f32 - 1. - LIST_LEFT - LIST_RIGHT;
            for digits in 1..=4 {
                let switch = 124. + 7. * digits as f32;
                for offline in [None, Some(67.), Some(140.)] {
                    let fit = HeaderFit::new(room, switch, offline);
                    assert!(
                        used(fit, switch, offline) <= room,
                        "{list} {digits} {offline:?}"
                    );
                }
            }
        }
        // At the default width there is room for all of it.
        let full = HeaderFit::new(452. - 1. - LIST_LEFT - LIST_RIGHT, 131., Some(126.));
        assert_eq!((full.words, full.compose), (true, ComposeLook::Keyed));
    }
}

/// The Unread filter's number (`Nimbra::unread_shown`): the unread `listed` when the whole
/// mailbox is, else the server's count for it, and never fewer than are listed.
fn unread_to_show(listed: usize, whole: bool, server: impl FnOnce() -> Option<u32>) -> usize {
    if whole {
        return listed;
    }
    server().map_or(listed, |unread| listed.max(unread as usize))
}

#[cfg(test)]
mod unread_tests {
    use super::unread_to_show;

    #[test]
    fn the_unread_filter_counts_what_the_server_has_until_all_is_listed() {
        // A big inbox: one unread in the first pages, 244 on the server.
        assert_eq!(unread_to_show(1, false, || Some(244)), 244);
        // All listed: what is listed is the count.
        assert_eq!(unread_to_show(3, true, || panic!("not asked")), 3);
        // Never fewer than are listed (a count from before new mail came in).
        assert_eq!(unread_to_show(5, false, || Some(2)), 5);
        // No count for the mailbox: what is listed.
        assert_eq!(unread_to_show(4, false, || None), 4);
    }
}

#[cfg(test)]
mod assistant_name_tests {
    use super::assistant_name;

    #[test]
    fn assistants_go_by_the_names_people_know() {
        assert_eq!(assistant_name("claude"), "Claude");
        assert_eq!(assistant_name("claude-ai"), "Claude");
        assert_eq!(assistant_name("claude-code"), "Claude Code");
        assert_eq!(assistant_name("cursor-vscode"), "Cursor");
        assert_eq!(assistant_name("my_mail-helper"), "My Mail Helper");
        assert_eq!(assistant_name(""), "");
    }
}
