//! The Settings window: its own window with a sidebar of sections. It reads and changes the
//! app's state (the `Nimbra` entity) and saves the preferences as they change.

use std::time::Instant;

use super::PhotoAnswer;
use super::settings_keys::{
    FocusNext, FocusPrev, IntoPage, Keyed, ListChoose, ListDown, ListUp, MoveDown, MoveUp,
    OptionNext, OptionPrev, PageNext, PagePrev, ShowPage, Stops,
};
use super::*;
use crate::list_look::{Density, ListLook};
use crate::settings::{
    BadgeCount, MarkRead, NotificationAction, NotifyAbout, TextSize, ThemeChoice,
};
use crate::theme::Colors;

#[path = "swipe_settings.rs"]
mod swipe_settings;

#[path = "settings_backup.rs"]
mod settings_backup;

#[path = "settings_assistants.rs"]
mod settings_assistants;

/// The app's icon on About, in points.
const ABOUT_ICON: f32 = 96.;
/// Above the sidebar's sections and the pane's heading. On a Mac the window's title bar is
/// transparent and its traffic lights sit over the sidebar, so both start below them. Off a
/// Mac the window has the system's title bar (or none, in a tiling window manager): the
/// first section is as far from the top as from the sides (with the list's own 3 and 12),
/// and the heading a little lower, clear of the window's edge.
const SIDEBAR_TOP: f32 = if cfg!(target_os = "macos") { 49. } else { 9. };
const PANE_TOP: f32 = if cfg!(target_os = "macos") { 44. } else { 16. };
/// The sections' width beside the page.
const SECTIONS_W: f32 = 210.;
/// The narrowest page beside the sections: a window narrower shows one or the other
/// (`SettingsWindow::single`).
const PAGE_MIN: f32 = 400.;
/// The narrowest a page is drawn: a window narrower still (a tiling window manager can make
/// one, whatever the window's minimum size) scrolls it sideways rather than squeezing its
/// text to a few letters a line.
const PAGE_FLOOR: f32 = 360.;
/// The Default mail app row's control, in every state (the Make default button, the badge,
/// or nothing yet): the height that keeps it a 48 pt row like the others (see `row`).
const MAIL_APP_CONTROL: f32 = 28.;

/// The app's icon in its light (Default) and Dark appearances, rendered from
/// `assets/AppIcon.icon` (docs/development.md: how to render them again).
pub(super) static APP_ICON: std::sync::LazyLock<std::sync::Arc<gpui::Image>> =
    std::sync::LazyLock::new(|| crate::ui::png(include_bytes!("../assets/app-icon.png")));
pub(super) static APP_ICON_DARK: std::sync::LazyLock<std::sync::Arc<gpui::Image>> =
    std::sync::LazyLock::new(|| crate::ui::png(include_bytes!("../assets/app-icon-dark.png")));

/// The screenshot states that open Settings (`NIMBRA_SCREEN`), and the section each opens
/// on. One list, read both where the app opens the window and where it picks the section:
/// a state named in one place and not the other opened the window on General.
const SCREENS: &[(&str, Tab)] = &[
    ("settings", Tab::General),
    ("settings-account", Tab::Accounts),
    ("settings-accounts", Tab::Accounts),
    ("settings-accounts-picture", Tab::Accounts),
    ("settings-remove", Tab::Accounts),
    ("settings-appearance", Tab::Appearance),
    ("settings-reading", Tab::Reading),
    ("settings-composing", Tab::Composing),
    ("settings-composing-html", Tab::Composing),
    ("settings-composing-preview", Tab::Composing),
    ("settings-notifications", Tab::Notifications),
    ("settings-rules", Tab::Rules),
    ("settings-calendar", Tab::Calendar),
    ("settings-appearance", Tab::Appearance),
    ("settings-privacy", Tab::Privacy),
    ("settings-assistants", Tab::Assistants),
    ("settings-shortcuts", Tab::Shortcuts),
    ("settings-shortcuts-record", Tab::Shortcuts),
    ("settings-shortcuts-replace", Tab::Shortcuts),
    ("settings-shortcuts-search", Tab::Shortcuts),
    ("settings-shortcuts-reset", Tab::Shortcuts),
    ("settings-about", Tab::About),
];

/// The section a screenshot state opens Settings on, when it opens Settings.
pub(super) fn screen_tab(screen: &str) -> Option<Tab> {
    SCREENS
        .iter()
        .find(|(name, _)| *name == screen)
        .map(|(_, tab)| *tab)
}

/// How a signature is edited in Settings › Composing.
#[derive(Clone, Copy, PartialEq)]
enum SigMode {
    /// Formatted text, in the composer's own editor.
    Text,
    /// The HTML source.
    Html,
    /// Drawn natively, read-only, as a reader would see it (images as placeholders).
    Preview,
}

/// The chip picked among an account's signatures.
#[derive(Clone, PartialEq)]
enum SigPick {
    Signature(String),
    /// "No signature".
    Nothing,
}

/// The signature editor's height: room for a long signature without the page scrolling.
const SIG_EDITOR_HEIGHT: f32 = 190.;
/// How far in the signature editor's native view sits from its frame's edge (points): past
/// the frame's rounded corners, which the square view would otherwise cover.
const SIG_EDITOR_INSET: f32 = 4.;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Tab {
    General,
    Accounts,
    Appearance,
    Reading,
    Composing,
    Notifications,
    Rules,
    Calendar,
    Privacy,
    Assistants,
    Shortcuts,
    About,
    Diagnostics,
}

impl Tab {
    const ALL: [Tab; 13] = [
        Tab::General,
        Tab::Accounts,
        Tab::Appearance,
        Tab::Reading,
        Tab::Composing,
        Tab::Notifications,
        Tab::Rules,
        Tab::Calendar,
        Tab::Privacy,
        Tab::Assistants,
        Tab::Shortcuts,
        Tab::About,
        Tab::Diagnostics,
    ];

    fn label(self) -> SharedString {
        match self {
            Tab::General => t!("settings-tab-general"),
            Tab::Accounts => t!("settings-tab-accounts"),
            Tab::Appearance => t!("settings-tab-appearance"),
            Tab::Reading => t!("settings-tab-reading"),
            Tab::Composing => t!("settings-tab-composing"),
            Tab::Notifications => t!("settings-tab-notifications"),
            Tab::Rules => t!("extras-tab-rules"),
            Tab::Calendar => t!("extras-tab-calendar"),
            Tab::Privacy => t!("settings-tab-privacy"),
            Tab::Assistants => t!("settings-tab-assistants"),
            Tab::Shortcuts => t!("settings-tab-shortcuts"),
            Tab::About => t!("settings-tab-about"),
            Tab::Diagnostics => t!("settings-tab-diagnostics"),
        }
    }

    fn icon(self) -> &'static str {
        match self {
            Tab::General => "zap",
            Tab::Accounts => "users",
            Tab::Appearance => "sun",
            Tab::Reading => "mail",
            Tab::Composing => "draft",
            Tab::Notifications => "bell",
            Tab::Rules => "folder-input",
            Tab::Calendar => "calendar",
            Tab::Privacy => "lock",
            Tab::Assistants => "link",
            Tab::Shortcuts => "list",
            Tab::About => "sparkles",
            Tab::Diagnostics => "pulse",
        }
    }
}

/// Where Check for JMAP is for an account in Settings › Accounts.
enum JmapCheck {
    /// Its server is being asked.
    Checking,
    /// The server offers JMAP: the account can switch to it.
    Found(crate::jmap::Discovered),
    /// The server answered without JMAP.
    Missing,
    /// The server could not be asked (offline, or it did not answer).
    Failed,
}

pub(super) struct SettingsWindow {
    owner: Entity<Nimbra>,
    /// Settings › Accounts › Check for JMAP, by account id: asked only when the user
    /// presses it, never on opening the tab.
    jmap_checks: std::collections::HashMap<String, JmapCheck>,
    /// The language the window's title is in: picking another in General retitles it.
    titled_in: crate::i18n::Language,
    tab: Tab,
    /// Appearance › Mail text size's slider.
    text_slider: super::text_size::SliderState,
    pending_focus: Option<FocusHandle>,
    /// Signatures (Composing): the account shown, `None` for the default account (or the
    /// first).
    sig_account: Option<String>,
    /// The chip picked; `None` until one is, which shows the account's default.
    sig_pick: Option<SigPick>,
    sig_mode: SigMode,
    /// The picked signature's name, and which signature it holds.
    sig_name: Entity<TextInput>,
    sig_name_for: Option<String>,
    /// Composing › Addresses: the name mail from the shown account's own address goes out
    /// with (`AccountRef::name`), and which account it holds.
    own_name: Entity<TextInput>,
    own_name_for: Option<String>,
    /// Accounts › an account's page (its pencil): the account, by id.
    editing_account: Option<String>,
    /// The account page's Name field (`AccountRef::nickname`), and whose it holds.
    nickname: Entity<TextInput>,
    nickname_for: Option<String>,
    /// The HTML source as typed, for the signature it belongs to: what is kept is that,
    /// cleaned, and the source view is not loaded again with the cleaned copy while typing.
    sig_source: Option<(String, String)>,
    /// The signature asking to be deleted (id, name), in a dialog.
    confirm_delete: Option<(String, String)>,
    /// The formatted text and HTML editor: the composer's (a web view), a second one, made
    /// the first time it is needed.
    sig_editor: Option<std::rc::Rc<crate::editor::EditorView>>,
    sig_editor_failed: bool,
    sig_editor_ready: bool,
    /// The signature editor's page has drawn since it was made (hidden until then, so its
    /// blank first frames never flash).
    sig_painted: bool,
    sig_editor_dark: Option<bool>,
    /// What the editor shows (signature id, mode), and the session it was loaded as.
    sig_loaded: Option<(String, SigMode)>,
    sig_session: u64,
    /// Bold, italic, underline (then bullets, numbers) at the editor's cursor: its toolbar's
    /// buttons show which are on.
    sig_format: [bool; 5],
    sig_shown: bool,
    /// GPUI's keyboard focus while typing in the editor (its "Editor" key context), and
    /// whether it had it at the last frame.
    sig_editor_focus: FocusHandle,
    sig_keys: bool,
    /// Escape in the editor: it gave up the keyboard, its stop keeping the focus, until the
    /// focus moves on (Tab) or a click goes back in.
    sig_parked: bool,
    /// The editor's stop has the focus (typing in it, or parked there): its frame shows it,
    /// a ring outside being cut off by the card.
    sig_focused: bool,
    /// Tab (`Some(false)`) or Shift-Tab and ↑ at the very start (`Some(true)`) in the
    /// editor: the next control or the one before, at the next frame (the editor's events
    /// come without the window).
    sig_tab: Option<bool>,
    /// The account field's place in the window (left, bottom, width), where its list opens.
    sig_anchor: std::rc::Rc<std::cell::Cell<(f32, f32, f32)>>,
    /// The signature chips' row, scrolled sideways when they do not fit, and whether it has
    /// been drawn once since Composing opened (its width is known from the second frame).
    sig_chips_scroll: gpui::ScrollHandle,
    sig_chips_measured: bool,
    /// A press on the chips that may drag them sideways, and whether the last press did
    /// (then letting go picks nothing).
    sig_drag: Option<crate::drag_scroll::DragScroll>,
    sig_dragged: bool,
    sig_picker: Option<gpui::WindowHandle<AccountPicker>>,
    /// Addresses (Composing): the account shown, `None` for the default account (or the
    /// first); the add row's fields; why the last address typed was refused; and the
    /// account field's place in the window, as `sig_anchor`.
    alias_account: Option<String>,
    alias_address: Entity<TextInput>,
    alias_name: Entity<TextInput>,
    /// The account whose domain the address field's placeholder shows.
    alias_placeholder_for: Option<String>,
    alias_error: Option<crate::settings::AliasRefused>,
    alias_anchor: std::rc::Rc<std::cell::Cell<(f32, f32, f32)>>,
    /// Appearance › Colors › Custom: the theme whose colours are edited (None: the one
    /// shown), the colour picked to change (`theme::CUSTOM_ROLES`), and its hex field with
    /// the colour it was last filled with.
    custom_dark: Option<bool>,
    custom_role: usize,
    custom_hex: Entity<TextInput>,
    custom_hex_for: Option<(bool, usize, u32)>,
    /// The width a card's row has inside its padding, at the window's width now: what a
    /// segmented choice must fit in (beside its label), or it is drawn as a list field.
    room: f32,
    /// The window is too narrow for the sections beside the page, so it shows one of them.
    single: bool,
    /// In a narrow window, the sections are shown rather than the page.
    listing: bool,
    /// The window's device pixels per screen point, for pictures made to its pixels.
    scale: f32,
    /// The app icons' thumbnails being made, for the appearance and pixels asked.
    thumbs_making: Option<(bool, u32)>,
    /// Each list field's place in the window (left, bottom, width), by the choice's id.
    choice_anchors: std::cell::RefCell<HashMap<&'static str, ChoiceAnchor>>,
    /// The "Send new messages from" field's place in the window, as `sig_anchor`.
    send_anchor: std::rc::Rc<std::cell::Cell<(f32, f32, f32)>>,
    /// A first click on a destructive button arms it; a second within 4 s does it.
    armed: Option<(&'static str, Instant)>,
    /// Settings › Assistants, once read (`settings_assistants`), and whether it is being.
    assistants: Option<settings_assistants::Assistants>,
    assistants_loading: bool,
    /// Privacy & Security › Blocked senders: each account's blocked addresses (account id,
    /// address, its senders), read from the account's store when the section shows (and
    /// again whenever this window is brought forward); `None` until read.
    blocked: Option<Vec<(String, String, Vec<String>)>>,
    blocked_reading: bool,
    /// Accounts and Privacy & Security › storage: each account's mail on this device and
    /// the drive it is on, measured in the background when a section showing it opens (and
    /// again whenever this window is brought forward or mail is cleared); `None` until
    /// measured.
    usage: Option<std::rc::Rc<crate::storage::Usage>>,
    usage_reading: bool,
    /// Counts each time `usage` is forgotten, so a measure begun before is dropped.
    usage_asked: u64,
    /// Privacy & Security shows its Blocked senders page (with Back) instead of itself.
    blocked_page: bool,
    /// Assistants MCP shows every assistant's activity (with Back) instead of itself.
    activity_page: bool,
    /// Diagnostics: the report as shown, made when the section shows (`read_diagnostics`);
    /// `None` while it is made.
    diagnostics: Option<SharedString>,
    /// Diagnostics: what the last button did ("Copied"), or why it could not.
    diagnostics_note: Option<SharedString>,
    /// Backup: what Export or Import did last, or why it could not.
    backup_note: Option<SharedString>,
    /// Backup: a file read and checked, waiting for the dialog's Replace.
    confirm_import: Option<settings_backup::Import>,
    /// The account whose Remove asks for confirmation (id, address), in a dialog.
    confirm_remove: Option<(String, String)>,
    /// The dialog's keyboard focus, for Esc and Return.
    dialog_focus: FocusHandle,
    /// The dialog's Cancel and its confirming button, which Tab goes between while it is
    /// open; and the control that opened it, which has the focus again once it closes.
    dialog_buttons: [FocusHandle; 2],
    dialog_return: Option<FocusHandle>,
    /// Every control's keyboard focus, and the content's scroll (`settings_keys`).
    stops: Stops,
    /// The sections' focus: on the section shown, ↑ and ↓ going through them.
    sidebar_focus: FocusHandle,
    /// A segmented choice that just changed: the option it slides from, when, and a
    /// count that keys the slide.
    slides: std::collections::HashMap<&'static str, (usize, Instant, usize)>,
    /// Which app opens email links, as last read (read again whenever this window is
    /// brought forward: it is changed in other apps too).
    mail_app: Option<crate::integration::MailApp>,
    making_default: bool,
    /// Shortcuts: the action whose key is being typed (with a first step typed so far, for
    /// a two-step key like G then I), the keyboard focus that takes it, a question before a
    /// key moves from another action, and why a key was refused.
    record: Option<Record>,
    /// Shortcuts: the field that finds actions by name.
    sc_search: Entity<TextInput>,
    /// Rules tab draft fields.
    rule_from: Entity<TextInput>,
    rule_to: Entity<TextInput>,
    rule_subject: Entity<TextInput>,
    rule_snippet: Entity<TextInput>,
    rule_exclude: Entity<TextInput>,
    rule_folder: Entity<TextInput>,
    rule_account: Option<String>,
    rule_has_att: bool,
    rule_stop: bool,
    rule_archive: bool,
    rule_move: bool,
    rule_mark_read: bool,
    rule_star: bool,
    rule_trash: bool,
    rule_editing: Option<String>,
    rule_folder_open: bool,
    rule_preview: Option<SharedString>,
    rule_error: Option<SharedString>,
    /// Calendar preferences & Exchange Out-of-Office state.
    cal_prefs: crate::calendar_prefs::CalendarPrefs,
    cal_sources: Vec<crate::calendar_macos::CalendarSource>,
    oof_loaded_for: Option<String>,
    oof_enabled: bool,
    oof_text: Entity<TextInput>,
    oof_status: Option<SharedString>,
    record_focus: FocusHandle,
    /// The shortcut whose key was typed last, whose field has the keyboard after.
    last_record: Option<&'static str>,
    /// Whether the recorder had the keyboard at the last frame.
    record_held: bool,
    record_epoch: usize,
    ask: Option<Ask>,
    refused: Option<(&'static str, SharedString)>,
    /// Reset all shortcuts, or choosing a preset over keys changed by hand, asks first, in
    /// a dialog: `reset_to` is the preset the keys go back to.
    confirm_reset_shortcuts: bool,
    reset_to: crate::shortcuts::Preset,
    _activation: Option<gpui::Subscription>,
    _subscriptions: Vec<gpui::Subscription>,
}

impl SettingsWindow {
    /// `dark` comes from the app (which is busy opening this window, so it cannot be read
    /// here). The window opens on General; `show` moves it to another section.
    pub(super) fn new(owner: Entity<Nimbra>, dark: bool, cx: &mut Context<Self>) -> Self {
        let t = Theme::of(dark);
        let subscriptions = vec![cx.observe(&owner, |_, _, cx| cx.notify())];
        let screen = std::env::var("NIMBRA_SCREEN").unwrap_or_default();
        // NIMBRA_SCREEN=settings-remove opens Accounts asking to remove the first one.
        let asking = (screen == "settings-remove")
            .then(|| owner.read(cx).settings.accounts.first().cloned())
            .flatten()
            .map(|a| (a.id, a.email));
        // The HTML and Preview screenshots show the sample's signature in HTML (its second).
        let sig_mode = match screen.as_str() {
            "settings-composing-html" => SigMode::Html,
            "settings-composing-preview" => SigMode::Preview,
            _ => SigMode::Text,
        };
        let sig_pick = (sig_mode != SigMode::Text)
            .then(|| owner.read(cx).settings.signatures.get(1).cloned())
            .flatten()
            .map(|s| SigPick::Signature(s.id));
        // Settings' own fields are stops in its Tab order like its other controls.
        let field = |cx: &mut Context<Self>, hint: fn() -> SharedString| {
            cx.new(|cx| {
                let mut input = TextInput::translated(cx, hint, t.faint, t.violet);
                input.tab_moves_focus();
                input
            })
        };
        let sig_name = field(cx, || t!("settings-signature-name-placeholder"));
        let own_name = field(cx, || t!("settings-address-name-placeholder"));
        let nickname = field(cx, SharedString::default);
        let alias_address = field(cx, || "name@domain".into());
        let alias_name = field(cx, || t!("settings-alias-name-placeholder"));
        let custom_hex = field(cx, || "#6e5cf6".into());
        let rule_from = field(cx, || "Отправитель или домен (например, @jira.ru, @corp.ru)".into());
        let rule_to = field(cx, || "Кому / Копия (необязательно)".into());
        let rule_subject = field(cx, || "Слово в теме (через запятую = ИЛИ)".into());
        let rule_snippet = field(cx, || "Слово в тексте письма (необязательно)".into());
        let rule_exclude = field(cx, || "Исключить слова (НЕ содержит, необязательно)".into());
        let rule_folder = field(cx, || "Название папки (например, Отчёты)".into());
        let oof_text = field(cx, || "Текст автоответа Exchange (например, В отпуске до 10 числа)".into());
        let cal_prefs = crate::calendar_prefs::load();
        let cal_sources = crate::calendar_macos::list_calendars();
        let sidebar_focus = cx.focus_handle().tab_stop(true);
        let mut subscriptions = subscriptions;
        let record_focus = cx.focus_handle();
        let dialog_focus = cx.focus_handle();
        let sc_search = cx.new(|cx| {
            let mut input =
                TextInput::translated(cx, || t!("settings-shortcuts-search"), t.faint, t.violet);
            input.tab_moves_focus();
            // The screenshot of a search: NIMBRA_SEARCH typed, or "reply".
            if screen == "settings-shortcuts-search" {
                let typed = std::env::var("NIMBRA_SEARCH").unwrap_or_else(|_| "reply".into());
                input.set(typed, usize::MAX, cx);
            }
            input
        });
        subscriptions.push(cx.subscribe(&sc_search, |_, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Changed) {
                cx.notify();
            }
        }));
        // Closed while a key was being typed: the app's keys come back.
        let window = cx.entity_id();
        subscriptions.push(cx.on_release(move |this: &mut SettingsWindow, cx| {
            this.owner
                .update(cx, |owner, cx| owner.cancel_jmap_conversion(window, cx));
            if this.record.is_some() {
                crate::apply_shortcuts(cx);
            }
        }));
        // Return in either field adds the address; typing clears why the last was refused.
        for field in [&alias_address, &alias_name] {
            subscriptions.push(cx.subscribe(
                field,
                |this, _, event: &InputEvent, cx| match event {
                    InputEvent::Enter => this.add_alias(cx),
                    InputEvent::Changed if this.alias_error.take().is_some() => cx.notify(),
                    _ => {}
                },
            ));
        }
        subscriptions.push(cx.subscribe(&sig_name, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Changed) {
                this.name_changed(cx);
            }
        }));
        subscriptions.push(
            cx.subscribe(&custom_hex, |this, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Changed) {
                    this.custom_hex_changed(cx);
                }
            }),
        );
        subscriptions.push(cx.subscribe(&own_name, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Changed) {
                this.own_name_changed(cx);
            }
        }));
        subscriptions.push(cx.subscribe(&nickname, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Changed) {
                this.nickname_changed(cx);
            }
        }));
        SettingsWindow {
            text_slider: Default::default(),
            owner,
            jmap_checks: Default::default(),
            // A screenshot state opens on its own section (`SCREENS`); otherwise General.
            tab: screen_tab(&screen).unwrap_or(Tab::General),
            // The screenshot of a key being typed holds the keyboard, as a click would.
            pending_focus: match screen.as_str() {
                "settings-shortcuts-record" => Some(record_focus.clone()),
                "settings-shortcuts-reset" => Some(dialog_focus.clone()),
                // The keyboard starts in the sections.
                _ => Some(sidebar_focus.clone()),
            },
            sig_account: None,
            sig_pick,
            sig_mode,
            sig_name,
            sig_name_for: None,
            own_name,
            own_name_for: None,
            editing_account: None,
            nickname,
            nickname_for: None,
            sig_source: None,
            confirm_delete: None,
            sig_editor: None,
            sig_editor_failed: false,
            sig_editor_ready: false,
            sig_painted: false,
            sig_editor_dark: None,
            sig_loaded: None,
            sig_session: 0,
            sig_format: [false; 5],
            sig_shown: false,
            // A stop in the Tab order: Tab into it puts the keys in the editor.
            sig_editor_focus: cx.focus_handle().tab_stop(true),
            sig_keys: false,
            sig_parked: false,
            sig_focused: false,
            sig_tab: None,
            sig_anchor: Default::default(),
            sig_chips_scroll: gpui::ScrollHandle::new(),
            sig_chips_measured: false,
            sig_drag: None,
            sig_dragged: false,
            sig_picker: None,
            alias_account: None,
            alias_address,
            alias_name,
            alias_placeholder_for: None,
            alias_error: None,
            alias_anchor: Default::default(),
            custom_dark: None,
            custom_role: 0,
            custom_hex,
            custom_hex_for: None,
            rule_from,
            rule_to,
            rule_subject,
            rule_snippet,
            rule_exclude,
            rule_folder,
            rule_account: None,
            rule_has_att: false,
            rule_stop: false,
            rule_archive: true,
            rule_move: false,
            rule_mark_read: false,
            rule_star: false,
            rule_trash: false,
            rule_editing: None,
            rule_folder_open: false,
            rule_preview: None,
            rule_error: None,
            cal_prefs,
            cal_sources,
            oof_loaded_for: None,
            oof_enabled: false,
            oof_text,
            oof_status: None,
            room: f32::MAX,
            single: false,
            listing: false,
            scale: 2.,
            thumbs_making: None,
            choice_anchors: Default::default(),
            send_anchor: Default::default(),
            armed: None,
            assistants: None,
            assistants_loading: false,
            confirm_remove: asking,
            dialog_focus,
            dialog_buttons: [cx.focus_handle(), cx.focus_handle()],
            dialog_return: None,
            stops: Stops::new(),
            sidebar_focus,
            slides: std::collections::HashMap::new(),
            mail_app: None,
            making_default: false,
            record: (screen == "settings-shortcuts-record").then_some(Record {
                id: "next",
                first: None,
            }),
            sc_search,
            record_focus,
            last_record: None,
            record_held: false,
            record_epoch: 0,
            // The screenshot of the question: G typed for Next conversation (every Go to has it),
            // under Previous conversation left with no key (in memory only, never saved).
            ask: (screen == "settings-shortcuts-replace").then(|| {
                crate::shortcuts::set_current(crate::shortcuts::clear(
                    &crate::shortcuts::current(),
                    "prev",
                ));
                Ask {
                    id: "next",
                    keys: vec!["g".into()],
                    losers: vec![
                        "go-inbox",
                        "go-starred",
                        "go-snoozed",
                        "go-sent",
                        "go-drafts",
                        "go-all-mail",
                    ],
                    reset: false,
                }
            }),
            refused: None,
            // The screenshot of Reset all asking, with two shortcuts changed (in memory only).
            confirm_reset_shortcuts: screen == "settings-shortcuts-reset" && {
                use crate::shortcuts::{clear, current, replace, set_current};
                set_current(replace(&clear(&current(), "prev"), "mark-done", "d"));
                true
            },
            reset_to: crate::shortcuts::Preset::Nimbra,
            blocked: None,
            blocked_reading: false,
            usage: None,
            usage_reading: false,
            usage_asked: 0,
            diagnostics: None,
            diagnostics_note: None,
            backup_note: None,
            confirm_import: None,
            blocked_page: false,
            activity_page: false,
            _activation: None,
            titled_in: crate::i18n::language(),
            _subscriptions: subscriptions,
        }
    }

    /// Moves to a section; for Composing, to `account`'s addresses and signatures when one
    /// is given.
    pub(super) fn show(&mut self, tab: Tab, account: Option<String>, cx: &mut Context<Self>) {
        if self.tab == Tab::Accounts && tab != Tab::Accounts {
            let id = cx.entity_id();
            let owner = self.owner.clone();
            cx.defer(move |cx| owner.update(cx, |owner, cx| owner.cancel_jmap_conversion(id, cx)));
        }
        if tab != self.tab {
            self.end_record(cx);
            self.sig_chips_measured = false;
            self.editing_account = None;
        }
        self.tab = tab;
        self.listing = false;
        if tab == Tab::Diagnostics {
            self.read_diagnostics(cx);
        }
        self.armed = None;
        self.blocked = None;
        self.forget_usage();
        self.blocked_page = false;
        self.activity_page = false;
        if let Some(account) = account {
            if self.alias_account.as_ref() != Some(&account) {
                self.alias_account = Some(account.clone());
                self.alias_error = None;
            }
            if self.sig_account.as_ref() != Some(&account) {
                self.sig_account = Some(account);
                self.sig_pick = None;
            }
        }
        cx.notify();
    }

    /// Accounts shows `account`'s page (`account_page`).
    pub(super) fn open_account_page(&mut self, account: Option<String>) {
        self.editing_account = account;
    }

    /// Makes the Diagnostics report anew: the app's state now, and the log read off the
    /// main thread.
    fn read_diagnostics(&mut self, cx: &mut Context<Self>) {
        self.diagnostics = None;
        self.diagnostics_note = None;
        // Read once this update is over: the app may be the one asking (Help ›
        // Diagnostics… with Settings open), and it cannot be read while it is updating.
        cx.spawn(async move |this, cx| {
            let Ok(summary) = this.update(cx, |this, cx| this.owner.read(cx).diagnostics_summary())
            else {
                return;
            };
            let report = cx
                .background_executor()
                .spawn(async move { super::diagnostics::report(&summary) })
                .await;
            this.update(cx, |this, cx| {
                this.diagnostics = Some(report.into());
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Settings › Diagnostics: the report, and what can be done with it.
    fn diagnostics(&mut self, t: &Theme, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let report = self.diagnostics.clone();
        let ready = report.is_some();
        let preview = div()
            .id("diagnostics-report")
            .h(dp(300.))
            .overflow_y_scroll()
            .px(dp(16.))
            .py(dp(12.))
            .font_family(crate::theme::MONO)
            .text_size(dp(11.5))
            .line_height(dp(17.))
            .text_color(t.text2)
            .child(
                report
                    .clone()
                    .unwrap_or_else(|| t!("settings-diagnostics-making")),
            );
        let actions = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(dp(8.))
            .child(
                button(
                    t,
                    ButtonKind::Primary,
                    &t!("settings-diagnostics-email"),
                    None,
                )
                .id("diagnostics-email")
                .stop(self.stops.get("diagnostics-email", cx), t)
                .press_soft()
                .when(!ready, |b| b.opacity(0.6))
                .on_click(cx.listener(|this, _, _, cx| {
                    let Some(report) = this.diagnostics.clone() else {
                        return;
                    };
                    let sent = this
                        .owner
                        .update(cx, |n, cx| n.email_diagnostics(report.to_string(), cx));
                    if sent.is_ok() {
                        // Once the app's update is over: its window is the app's.
                        cx.defer(super::diagnostics::show_main);
                    }
                    this.diagnostics_note = Some(match sent {
                        Ok(()) => t!(
                            "settings-diagnostics-emailed",
                            address = super::diagnostics::SUPPORT
                        ),
                        Err(why) => why,
                    });
                    cx.notify();
                })),
            )
            .child(
                button(
                    t,
                    ButtonKind::Secondary,
                    &t!("settings-diagnostics-copy"),
                    None,
                )
                .id("diagnostics-copy")
                .stop(self.stops.get("diagnostics-copy", cx), t)
                .press_soft()
                .when(!ready, |b| b.opacity(0.6))
                .on_click(cx.listener(|this, _, _, cx| {
                    let Some(report) = this.diagnostics.clone() else {
                        return;
                    };
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(report.to_string()));
                    this.diagnostics_note = Some(t!(
                        "settings-diagnostics-copied",
                        address = super::diagnostics::SUPPORT
                    ));
                    cx.notify();
                })),
            )
            .child(div().flex_1())
            .child(
                button(
                    t,
                    ButtonKind::Secondary,
                    &t!("settings-diagnostics-log"),
                    None,
                )
                .id("diagnostics-file")
                .stop(self.stops.get("diagnostics-file", cx), t)
                .press_soft()
                .on_click(|_, _, _| crate::logging::reveal()),
            )
            .child(
                button(
                    t,
                    ButtonKind::Secondary,
                    &t!("settings-diagnostics-refresh"),
                    None,
                )
                .id("diagnostics-refresh")
                .stop(self.stops.get("diagnostics-refresh", cx), t)
                .press_soft()
                .on_click(cx.listener(|this, _, _, cx| this.read_diagnostics(cx))),
            );
        vec![
            meta(t!("settings-diagnostics-detail").to_string(), t.text3).into_any_element(),
            group(t, None, vec![preview.into_any_element()]),
            actions.into_any_element(),
        ]
        .into_iter()
        .chain(
            self.diagnostics_note
                .clone()
                .map(|note| meta(note.to_string(), t.text3).into_any_element()),
        )
        .collect()
    }

    /// Reads each account's blocked senders from its store (open stores only), off the
    /// main thread. Blocking (disk), in the background.
    fn read_blocked(&mut self, cx: &mut Context<Self>) {
        if self.blocked_reading {
            return;
        }
        self.blocked_reading = true;
        let n = self.owner.read(cx);
        let stores: Vec<(String, String, Option<std::sync::Arc<crate::store::Store>>)> = n
            .settings
            .accounts
            .iter()
            .map(|a| (a.id.clone(), a.email.clone(), n.store_of(&a.id)))
            .collect();
        cx.spawn(async move |this, cx| {
            let lists = cx
                .background_spawn(async move {
                    stores
                        .into_iter()
                        .filter_map(|(id, email, store)| {
                            let mut senders = crate::blocking::load(&*store?).senders;
                            senders.sort();
                            senders.dedup();
                            Some((id, email, senders))
                        })
                        .collect::<Vec<_>>()
                })
                .await;
            this.update(cx, |this, cx| {
                this.blocked_reading = false;
                this.blocked = Some(lists);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Measures each account's mail on this device and the drive it is on, off the main
    /// thread (`storage::measure`), once; `usage` holds the answer. Blocking (disk), in the
    /// background.
    fn read_usage(&mut self, cx: &mut Context<Self>) {
        if self.usage_reading {
            return;
        }
        self.usage_reading = true;
        let asked = self.usage_asked;
        let n = self.owner.read(cx);
        let accounts: Vec<_> = n
            .settings
            .accounts
            .iter()
            .map(|a| (a.id.clone(), n.store_of(&a.id), n.db_of(&a.id)))
            .collect();
        cx.spawn(async move |this, cx| {
            let usage = cx
                .background_spawn(async move { crate::storage::measure(accounts) })
                .await;
            this.update(cx, |this, cx| {
                this.usage_reading = false;
                if this.usage_asked == asked {
                    this.usage = Some(std::rc::Rc::new(usage));
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Drops the measure, and any still running, so the next look measures again.
    fn forget_usage(&mut self) {
        self.usage = None;
        self.usage_asked += 1;
    }

    /// The measure, starting one when there is none yet (it shows once it is done).
    fn usage(&mut self, cx: &mut Context<Self>) -> Option<std::rc::Rc<crate::storage::Usage>> {
        if self.usage.is_none() {
            self.read_usage(cx);
        }
        self.usage.clone()
    }

    /// Unblocks `address` in `account`: off its block list, and never learnt again from
    /// their mail still in the Blocked label (`blocking::set`). Their mail already there
    /// stays. Blocking (disk), in the background.
    fn unblock(&mut self, account: String, address: String, cx: &mut Context<Self>) {
        let n = self.owner.read(cx);
        let Some(store) = n.store_of(&account) else {
            return;
        };
        let working = n.writes.begin();
        if let Some(lists) = &mut self.blocked {
            for (id, _, senders) in lists.iter_mut() {
                if *id == account {
                    senders.retain(|s| *s != address);
                }
            }
        }
        cx.notify();
        cx.spawn(async move |this, cx| {
            let saved = cx
                .background_spawn(async move {
                    let _working = working;
                    crate::blocking::set(&store, &address, false)
                })
                .await;
            if !matches!(saved, Ok(true)) {
                eprintln!("nimbra: could not save the blocked senders");
                // Show the list as it is kept.
                this.update(cx, |this, cx| {
                    this.blocked = None;
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
    }

    /// Privacy & Security › Blocked senders: a card per account with someone blocked, each
    /// address with Unblock; a line saying so when no one is.
    fn blocked_senders(&mut self, t: &Theme, cx: &mut Context<Self>) -> Vec<AnyElement> {
        if self.blocked.is_none() {
            self.read_blocked(cx);
        }
        let how = t!("settings-blocked-how");
        let lists: Vec<(String, String, Vec<String>)> = self
            .blocked
            .iter()
            .flatten()
            .filter(|(_, _, senders)| !senders.is_empty())
            .cloned()
            .collect();
        if lists.is_empty() {
            // Still reading: nothing yet, rather than a flash of "No one".
            if self.blocked.is_none() {
                return Vec::new();
            }
            return vec![group(
                t,
                None,
                vec![row(t, &t!("settings-blocked-none"), &how, div())],
            )];
        }
        // With more than one account, each card says whose list it is.
        let several = self.blocked.as_ref().is_some_and(|all| all.len() > 1);
        let mut out = Vec::new();
        let mut i: usize = 0;
        for (account, email, senders) in lists {
            let rows = senders
                .into_iter()
                .map(|address| {
                    i += 1;
                    let account = account.clone();
                    let unblocking = address.clone();
                    row(
                        t,
                        &address,
                        "",
                        button(
                            t,
                            ButtonKind::Secondary,
                            &t!("settings-blocked-unblock"),
                            None,
                        )
                        .id(("unblock-sender", i))
                        .stop(self.stops.get(("unblock-sender", i), cx), t)
                        .press_soft()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.unblock(account.clone(), unblocking.clone(), cx);
                        })),
                    )
                })
                .collect();
            out.push(group(t, several.then_some(email.as_str()), rows));
        }
        out.push(
            div()
                .px(dp(4.))
                .mt(dp(-4.))
                .child(meta(
                    format!("{} {how}", t!("settings-blocked-what")),
                    t.text3,
                ))
                .into_any_element(),
        );
        out
    }

    /// Privacy & Security's row that opens Blocked senders: how many there are, and a
    /// chevron.
    fn blocked_row(&mut self, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        if self.blocked.is_none() {
            self.read_blocked(cx);
        }
        let count: Option<usize> = self
            .blocked
            .as_ref()
            .map(|lists| lists.iter().map(|(_, _, senders)| senders.len()).sum());
        let shown = match count {
            None => String::new(),
            Some(0) => t!("settings-blocked-count-none").to_string(),
            Some(n) => n.to_string(),
        };
        let hover = t.hover;
        group(
            t,
            None,
            vec![
                div()
                    .id("blocked-senders")
                    .stop(self.stops.get("blocked-senders", cx), t)
                    .rounded(dp(14.))
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover))
                    .child(row(
                        t,
                        &t!("settings-blocked"),
                        &t!("settings-blocked-what"),
                        div()
                            .flex()
                            .items_center()
                            .gap(dp(6.))
                            .text_color(t.text3)
                            .child(shown)
                            .child(icon("next", 14., t.text3)),
                    ))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.blocked_page = true;
                        cx.notify();
                    }))
                    .into_any_element(),
            ],
        )
    }

    /// Asks macOS which app opens email links, off the main thread.
    fn read_mail_app(&mut self, cx: &mut Context<Self>) {
        // A Windows toast permission can change even without a default mail app picker.
        crate::notify::refresh_settings();
        if !bundled() {
            return;
        }
        cx.spawn(async move |this, cx| {
            let app = cx
                .background_spawn(async { crate::integration::default_mail_app() })
                .await;
            this.update(cx, |this, cx| {
                if this.mail_app != app {
                    this.mail_app = app;
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    fn make_default_mail_app(&mut self, cx: &mut Context<Self>) {
        if self.making_default {
            return;
        }
        self.making_default = true;
        cx.notify();
        // This copy, by its own path: GPUI's register_url_scheme takes whichever copy macOS
        // finds for the bundle id, which may be an older one.
        let done = crate::integration::make_default_mail_app();
        cx.spawn(async move |this, cx| {
            let result = done.await.unwrap_or_else(|_| Err("failed".into()));
            this.update(cx, |this, cx| {
                this.making_default = false;
                // Empty: the user chose to keep their current app when macOS asked.
                if matches!(&result, Err(message) if !message.is_empty()) {
                    this.owner.update(cx, |n, cx| {
                        n.notice = Some(t!("settings-mail-app-not-made"));
                        cx.notify();
                    });
                }
                this.read_mail_app(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Changes a preference and saves it.
    fn set(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut Nimbra)) {
        self.owner.update(cx, |n, cx| {
            change(n);
            n.save_settings(cx);
            cx.notify();
        });
    }

    /// `set` for the badge's settings: what it counts is asked for (or let go) at once.
    fn set_badge(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut Nimbra)) {
        self.owner.update(cx, |n, cx| {
            change(n);
            n.save_settings(cx);
            n.badge_changed(cx);
            cx.notify();
        });
    }

    fn is_armed(&self, key: &str) -> bool {
        self.armed
            .is_some_and(|(k, at)| k == key && at.elapsed().as_secs() < 4)
    }

    /// Remove: asks first, in a dialog.
    fn ask_remove(&mut self, id: String, email: String, cx: &mut Context<Self>) {
        self.confirm_remove = Some((id, email));
        self.pending_focus = Some(self.dialog_focus.clone());
        cx.notify();
    }

    fn cancel_remove(&mut self, cx: &mut Context<Self>) {
        self.confirm_remove = None;
        self.dialog_closed();
        cx.notify();
    }

    fn confirm_remove(&mut self, cx: &mut Context<Self>) {
        if let Some((id, _)) = self.confirm_remove.take() {
            self.owner.update(cx, |n, cx| n.remove_account(id, cx));
        }
        self.dialog_closed();
        cx.notify();
    }

    /// A dialog closed: the control that opened it has the keyboard again.
    fn dialog_closed(&mut self) {
        if let Some(focus) = self.dialog_return.take() {
            self.pending_focus = Some(focus);
        }
    }

    /// A dialog's Cancel (`0`) or its other button (`1`): in the dialog's Tab order (see
    /// `tab_on`), with the ring.
    fn dialog_button(&self, button: Stateful<Div>, which: usize, t: &Theme) -> Stateful<Div> {
        let focus = &self.dialog_buttons[which];
        button
            .track_focus(focus)
            .relative()
            .child(super::settings_keys::ring(focus, 9., t))
    }

    /// The dialog over the window: what goes and what stays, Cancel and Remove.
    fn remove_dialog(&self, t: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (_, email) = self.confirm_remove.as_ref()?;
        let danger = div()
            .id("confirm-remove")
            .flex()
            .flex_none()
            .items_center()
            .px(dp(14.))
            .py(dp(6.))
            .rounded(dp(9.))
            .bg(t.rose)
            .text_color(gpui::white())
            .font_weight(FontWeight::SEMIBOLD)
            .cursor_pointer()
            .hover(|s| s.opacity(0.9))
            .child(t!("settings-sign-out"))
            .on_click(cx.listener(|this, _, _, cx| this.confirm_remove(cx)));
        Some(
            div()
                .id("remove-dialog-scrim")
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .bg(t.scrim)
                .occlude()
                .track_focus(&self.dialog_focus)
                // Escape is the app's Dismiss (bound before the keys get here): the dialog
                // takes it first, being deeper than the window's own.
                .on_action(cx.listener(|this, _: &Dismiss, _, cx| this.cancel_remove(cx)))
                .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                    match event.keystroke.key.as_str() {
                        // Return does the button with the focus: Cancel, or the other.
                        "enter" if this.dialog_buttons[0].is_focused(window) => {
                            this.cancel_remove(cx)
                        }
                        "enter" => this.confirm_remove(cx),
                        _ => {}
                    }
                }))
                .on_mouse_down(
                    gpui::MouseButton::Left,
                    cx.listener(|this, _, _, cx| this.cancel_remove(cx)),
                )
                .child(
                    div()
                        .id("remove-dialog")
                        .w(dp(400.))
                        .max_w(gpui::relative(0.9))
                        .flex()
                        .flex_col()
                        .gap(dp(10.))
                        .p(dp(24.))
                        .rounded(dp(16.))
                        .bg(t.raised)
                        .border_1()
                        .border_color(t.border_strong)
                        .shadow(vec![shadow(
                            c(0x000000, if t.dark { 0.6 } else { 0.2 }),
                            24.,
                            60.,
                            -10.,
                        )])
                        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(
                            div()
                                .text_size(dp(15.))
                                .line_height(dp(20.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(t!("settings-sign-out-title", email = email)),
                        )
                        .child(
                            div()
                                .text_color(t.text2)
                                .child(t!("settings-sign-out-detail")),
                        )
                        .child(
                            crate::ui::dialog_buttons(
                                None,
                                [
                                    button(t, ButtonKind::Secondary, &t!("settings-cancel"), None)
                                        .id("cancel-remove")
                                        .map(|b| self.dialog_button(b, 0, t))
                                        .press_soft()
                                        .on_click(
                                            cx.listener(|this, _, _, cx| this.cancel_remove(cx)),
                                        )
                                        .into_any_element(),
                                    self.dialog_button(danger, 1, t).into_any_element(),
                                ],
                            )
                            .pt(dp(10.)),
                        ),
                )
                .into_any_element(),
        )
    }

    fn arm(&mut self, key: &'static str, cx: &mut Context<Self>) -> bool {
        if self.is_armed(key) {
            self.armed = None;
            return true;
        }
        self.armed = Some((key, Instant::now()));
        cx.notify();
        false
    }
}

impl Render for SettingsWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Every window draws at the interface zoom.
        crate::ui::apply_zoom(window);
        if self.titled_in != crate::i18n::language() {
            self.titled_in = crate::i18n::language();
            window.set_window_title(&t!("app-settings-window"));
        }
        if self._activation.is_none() {
            self.read_mail_app(cx);
            self._activation = Some(cx.observe_window_activation(window, |this, window, cx| {
                if window.is_window_active() {
                    this.read_mail_app(cx);
                    // Senders may have been blocked or unblocked in the main window, and
                    // mail kept or cleared there.
                    this.blocked = None;
                    this.forget_usage();
                    cx.notify();
                }
            }));
        }
        if let Some(focus) = self.pending_focus.take() {
            window.focus(&focus, cx);
        }
        // The Add account form (it belongs to the app) wants the keyboard.
        let form = self.owner.update(cx, |n, _| n.account_form_in_settings());
        if let Some(Some(focus)) = &form {
            window.focus(focus, cx);
        }
        self.sig_focused = self.sig_editor_focus.is_focused(window);
        self.sync_signature_editor(window, cx);
        if self.tab == Tab::Composing && !self.sig_chips_measured {
            self.sig_chips_measured = true;
            cx.on_next_frame(window, |_, _, cx| cx.notify());
        }
        let dark = self.owner.read(cx).dark;
        let t = Theme::of(dark);
        let tab = self.tab;
        // The pane beside the sections (210), at most 680 wide, inside its padding (40 a
        // side), then inside a card's border (1 a side) and a row's padding (16 a side).
        let width = from_screen(window.viewport_size().width);
        self.single = width < SECTIONS_W + PAGE_MIN;
        let (single, listing) = (self.single, self.single && self.listing);
        let pane = if single { width } else { width - SECTIONS_W }.max(PAGE_FLOOR);
        // Less room at the sides in a narrow window.
        let side = if single { 24. } else { 40. };
        self.room = pane.min(680.) - 2. * side - 2. * 1. - 2. * 16.;
        self.scale = window.scale_factor();
        let content = match tab {
            Tab::General => self.general(&t, cx),
            Tab::Accounts => self.accounts(&t, cx),
            Tab::Appearance => self.appearance(&t, cx),
            Tab::Reading => self.reading(&t, cx),
            Tab::Composing => self.composing(&t, cx),
            Tab::Notifications => self.notifications(&t, cx),
            Tab::Rules => self.rules_tab(&t, cx),
            Tab::Calendar => self.calendar_tab(&t, cx),
            Tab::Privacy => self.privacy(&t, cx),
            Tab::Assistants => self.assistants(&t, cx),
            Tab::Shortcuts => self.shortcuts(&t, window, cx),
            Tab::About => self.about(&t, cx),
            Tab::Diagnostics => self.diagnostics(&t, cx),
        };
        let hover = t.hover;
        // A page under the section: the back link's label and the page's title.
        let subpage = match tab {
            Tab::Privacy if self.blocked_page => Some((tab.label(), t!("settings-blocked"))),
            Tab::Assistants if self.activity_page => {
                Some((tab.label(), t!("settings-assistants-activity-all")))
            }
            Tab::Accounts => self.owner.read(cx).account_settings_title().or_else(|| {
                let id = self.editing_account.as_ref()?;
                let n = self.owner.read(cx);
                let account = n.settings.accounts.iter().find(|a| &a.id == id)?;
                Some((tab.label(), account.shown_name().to_string().into()))
            }),
            _ => None,
        };
        let dialog = self
            .remove_dialog(&t, cx)
            .or_else(|| self.delete_dialog(&t, cx))
            .or_else(|| self.reset_shortcuts_dialog(&t, cx))
            .or_else(|| self.import_dialog(&t, cx));
        let sidebar_focus = self.sidebar_focus.clone();
        let back_stop = self.stops.get("settings-back", cx);
        let sections_stop = self.stops.get("settings-sections-back", cx);
        div()
            .key_context("Settings")
            // A click puts the focus ring away until a key moves the focus again.
            .capture_any_mouse_down(cx.listener(|_, _, _, cx| {
                if crate::ui::set_keyboard_focus(false) {
                    cx.notify();
                }
            }))
            .on_action(
                cx.listener(|this, _: &FocusNext, window, cx| this.tab_on(false, window, cx)),
            )
            .on_action(cx.listener(|this, _: &FocusPrev, window, cx| this.tab_on(true, window, cx)))
            .on_action(cx.listener(|this, _: &PageNext, window, cx| this.step_page(1, window, cx)))
            .on_action(cx.listener(|this, _: &PagePrev, window, cx| this.step_page(-1, window, cx)))
            .on_action(cx.listener(|this, page: &ShowPage, window, cx| {
                if let Some(&tab) = Tab::ALL.get(page.0) {
                    this.go_to_page(tab, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &IntoPage, window, cx| {
                crate::ui::set_keyboard_focus(true);
                if this.single {
                    this.focus_into_page(cx);
                    return;
                }
                this.stops.reveal();
                window.focus_next(cx);
                cx.notify();
            }))
            // A key typed for a shortcut (Shortcuts): the app's keys are let go meanwhile,
            // so every key arrives here, Escape included.
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                if this.record.is_some() {
                    cx.stop_propagation();
                    this.record_key(&event.keystroke, cx);
                }
            }))
            .child(div().absolute().track_focus(&self.record_focus))
            // Escape goes back from a page, as its back link does, and closes the window
            // from a section, as ⌘W does.
            .on_action(cx.listener(|this, _: &Dismiss, window, cx| {
                if !this.page_back(cx) && !this.back_to_sections(cx) {
                    // After this key press is handled: the window is busy dispatching it.
                    window.defer(cx, |window, _| window.remove_window());
                }
            }))
            .relative()
            .flex()
            .size_full()
            .bg(t.surface)
            .font_family(crate::theme::SANS)
            .text_size(dp(13.))
            .line_height(dp(18.))
            .text_color(t.text)
            // The sections: each at its height, the list scrolling where the window is too
            // short for all of them (a large interface size).
            .child(
                div()
                    .flex()
                    .flex_col()
                    .map(|d| {
                        if listing {
                            d.flex_1()
                        } else {
                            d.flex_none().w(dp(SECTIONS_W))
                        }
                    })
                    .when(single && !listing, |d| d.hidden())
                    .h_full()
                    .pt(dp(SIDEBAR_TOP))
                    .bg(t.sidebar)
                    .border_r_1()
                    .border_color(t.border)
                    .child(
                        div()
                            .id("settings-sections")
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_h(dp(0.))
                            .overflow_y_scroll()
                            .px(dp(12.))
                            .pt(dp(3.))
                            .pb(dp(12.))
                            .gap(dp(2.))
                            .children(Tab::ALL.iter().enumerate().map(|(i, item)| {
                                let t = t.in_sidebar();
                                let item = *item;
                                let on = item == tab;
                                div()
                                    .id(("settings-tab", i))
                                    .flex()
                                    .flex_none()
                                    .items_center()
                                    .gap(dp(10.))
                                    .px(dp(10.))
                                    .h(dp(32.))
                                    .rounded(dp(8.))
                                    .cursor_pointer()
                                    .when(on, |d| d.bg(t.selected).font_weight(FontWeight::MEDIUM))
                                    // The section shown holds the sections' focus: ↑ and ↓ move it.
                                    .when(on, |d| {
                                        d.key_context("SettingsSidebar")
                                            .track_focus(&sidebar_focus)
                                            .relative()
                                            .child(super::settings_keys::ring(
                                                &sidebar_focus,
                                                8.,
                                                &t,
                                            ))
                                    })
                                    .when(!on, |d| d.hover(move |s| s.bg(hover)))
                                    .press(&t)
                                    .child(icon(
                                        item.icon(),
                                        16.,
                                        if on { t.violet } else { t.text2 },
                                    ))
                                    // A long name (some languages' Privacy & Security) ends in … within
                                    // the row instead of running past it.
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w(dp(0.))
                                            .overflow_hidden()
                                            .whitespace_nowrap()
                                            .text_ellipsis()
                                            .text_color(if on { t.text } else { t.text2 })
                                            .child(item.label()),
                                    )
                                    // The sections keep the focus, so ↑ ↓, Tab and the page keys go on from
                                    // here after a click too.
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.show(item, None, cx);
                                        this.pending_focus = Some(if this.single {
                                            this.stops.handle("settings-sections-back", cx)
                                        } else {
                                            this.sidebar_focus.clone()
                                        });
                                    }))
                            })),
                    ),
            )
            // The section itself.
            .child(
                div()
                    .id("settings-content")
                    .when(listing, |d| d.hidden())
                    .flex_1()
                    .min_w(dp(0.))
                    .h_full()
                    .overflow_y_scroll()
                    .when(single, |d| d.overflow_x_scroll())
                    .track_scroll(&self.stops.scroll)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(dp(18.))
                            // A definite width, so wrapped text is measured at its real width.
                            .w_full()
                            .min_w(dp(PAGE_FLOOR))
                            .px(dp(side))
                            .map(|d| match tab {
                                // In the middle of the pane, whatever the window's size
                                // (and scrolling when it is too short).
                                // (A percentage height does not resolve inside a scroll.)
                                Tab::About => d
                                    .min_h(window.viewport_size().height)
                                    .justify_center()
                                    .py(dp(40.)),
                                // A definite width rather than a maximum: text wrapped
                                // inside is measured at the width it is drawn at (under
                                // `max_w` GPUI measured it wider, a line short, and a card
                                // with two lines ran into the gap under it).
                                // In the middle of a wider pane (its padding kept), so a
                                // large window has the page in its middle, not at its left.
                                _ => d
                                    .w(dp(pane.min(680.)))
                                    .mx_auto()
                                    .pt(dp(PANE_TOP))
                                    .pb(dp(40.)),
                            })
                            // In a window too narrow for the sections beside the page, the way
                            // back to them (Escape too).
                            .when(single && subpage.is_none(), |d| {
                                d.child(
                                    div()
                                        .id("settings-sections-back")
                                        .flex()
                                        .items_center()
                                        .gap(dp(4.))
                                        .mb(dp(-10.))
                                        .ml(dp(-4.))
                                        .cursor_pointer()
                                        .text_color(t.text2)
                                        .hover(|s| s.text_color(t.text))
                                        .child(icon("back", 14., t.text2))
                                        .child(t!("app-settings-window"))
                                        .stop_text(sections_stop, &t)
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.back_to_sections(cx);
                                        })),
                                )
                            })
                            .when_some(subpage.clone(), |d, (back, _)| {
                                d.child(
                                    div()
                                        .id("settings-back")
                                        .flex()
                                        .items_center()
                                        .gap(dp(4.))
                                        .mb(dp(-10.))
                                        .ml(dp(-4.))
                                        .cursor_pointer()
                                        .text_color(t.text2)
                                        .hover(|s| s.text_color(t.text))
                                        .child(icon("back", 14., t.text2))
                                        .child(back)
                                        .stop_text(back_stop, &t)
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.page_back(cx);
                                        })),
                                )
                            })
                            .when(tab != Tab::About, |d| {
                                d.child(serif(
                                    &subpage.map_or(tab.label(), |(_, title)| title),
                                    34.,
                                    t.text,
                                ))
                            })
                            .children(content),
                    ),
            )
            .children(dialog)
            // A dragged card lands or flies back over everything once let go (`glide.rs`).
            .child(crate::glide::layer(window))
    }
}

// ---------------------------------------------------------------- building blocks

/// A group of rows on a card.
fn group(t: &Theme, title: Option<&str>, rows: Vec<AnyElement>) -> AnyElement {
    let count = rows.len();
    let rows = rows
        .into_iter()
        .enumerate()
        .map(|(i, row)| {
            div()
                .when(i + 1 < count, |d| d.border_b_1().border_color(t.border))
                .child(row)
                .into_any_element()
        })
        .collect();
    group_divided(t, title, rows)
}

/// A group whose rows draw their own lines between them (`divided`): rows that slide while
/// another is dragged past them (`glide::slot`) take their line with them, instead of
/// sliding under one that stays.
fn group_divided(t: &Theme, title: Option<&str>, rows: Vec<AnyElement>) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap(dp(8.))
        .children(title.map(|title| {
            div()
                .pl(dp(4.))
                .child(overline(crate::i18n::upper(title), t.text3))
        }))
        .child(
            div()
                .flex()
                .flex_col()
                .rounded(dp(14.))
                .bg(t.raised)
                .border_1()
                .border_color(t.border)
                .children(rows),
        )
        .into_any_element()
}

/// A row of a `group_divided`, with the line above it when `lined` (none above the first:
/// `glide::lined` for a row that can be dragged).
fn divided(t: &Theme, lined: bool, row: impl IntoElement) -> gpui::Div {
    div()
        .w_full()
        .when(lined, |d| d.border_t_1().border_color(t.border))
        .child(row)
}

/// A row: label and explanation on the left, the control on the right.
fn row(t: &Theme, label: &str, detail: &str, control: impl IntoElement) -> AnyElement {
    row_with(
        t,
        div()
            .font_weight(FontWeight::MEDIUM)
            .child(label.to_string())
            .into_any_element(),
        detail,
        control,
    )
}

/// A storage row: label and explanation with the size on the right, then a bar of the drive
/// cut into `parts` (a color and its share, from 0 to 1) and a key naming each.
fn storage_row(
    t: &Theme,
    label: &str,
    detail: &str,
    size: &str,
    parts: Vec<(Hsla, f32, String)>,
) -> AnyElement {
    // Rounded at its two ends only, as one bar cut in parts (the parts meet square).
    let shown: Vec<_> = parts
        .iter()
        .filter(|(_, share, _)| *share > 0.)
        .map(|(color, share, _)| (*color, *share))
        .collect();
    let last = shown.len().saturating_sub(1);
    let bar =
        div()
            .flex()
            .w_full()
            .h(dp(8.))
            .gap(dp(2.))
            .children(shown.into_iter().enumerate().map(|(at, (color, share))| {
                div()
                    .h_full()
                    .flex_basis(gpui::relative(share))
                    .flex_shrink(1.)
                    .bg(color)
                    // An end is at least as wide as its curve, or the curve comes out
                    // smaller (a thin part of mail).
                    .when(at == 0 || at == last, |d| d.min_w(dp(8.)))
                    .when(at == 0, |d| d.rounded_l(dp(4.)))
                    .when(at == last, |d| d.rounded_r(dp(4.)))
            }));
    let key = div()
        .flex()
        .flex_wrap()
        .gap_x(dp(14.))
        .gap_y(dp(6.))
        .children(parts.into_iter().map(|(color, _, name)| {
            div()
                .flex()
                .items_center()
                .gap(dp(6.))
                .child(div().size(dp(8.)).rounded_full().bg(color))
                .child(meta(name, t.text3))
        }));
    div()
        .flex()
        .flex_col()
        .gap(dp(12.))
        .px(dp(16.))
        .py(dp(12.))
        .child(
            div()
                .flex()
                .items_center()
                .gap(dp(16.))
                .child(
                    div()
                        .flex_1()
                        .min_w(dp(0.))
                        .flex()
                        .flex_col()
                        .gap(dp(2.))
                        .child(
                            div()
                                .font_weight(FontWeight::MEDIUM)
                                .child(label.to_string()),
                        )
                        .when(!detail.is_empty(), |d| {
                            d.child(meta(detail.to_string(), t.text3))
                        }),
                )
                .child(
                    div()
                        .font_weight(FontWeight::MEDIUM)
                        .child(size.to_string()),
                ),
        )
        .child(bar)
        .child(key)
        .into_any_element()
}

/// The storage bar's parts: `this` mail (every account's on Privacy, one account's on its
/// page, with `others` the rest), other apps, and free space, each with its key's words.
fn storage_parts(
    t: &Theme,
    this: (u64, String),
    others: Option<(u64, String)>,
    drive: crate::storage::Drive,
) -> Vec<(Hsla, f32, String)> {
    let shares = crate::storage::Shares::of(this.0, others.as_ref().map_or(0, |o| o.0), drive);
    let mail = this.0 + others.as_ref().map_or(0, |o| o.0);
    let other_apps = drive.total.saturating_sub(drive.free).saturating_sub(mail);
    let mut parts = vec![(t.violet, shares.this, this.1)];
    if let Some((_, name)) = others {
        parts.push((t.violet.opacity(0.35), shares.others, name));
    }
    parts.push((
        t.faint,
        shares.other_apps,
        t!(
            "settings-storage-other-apps",
            size = crate::storage::size(other_apps)
        )
        .to_string(),
    ));
    parts.push((
        t.border_strong,
        shares.free,
        t!(
            "settings-storage-free",
            free = crate::storage::size(drive.free),
            total = crate::storage::size(drive.total)
        )
        .to_string(),
    ));
    parts
}

/// "31,904 messages".
fn messages(n: u64) -> String {
    t!("settings-messages", n = n, count = crate::i18n::number(n)).to_string()
}

/// A row whose control is too wide to sit beside its label: the label and explanation on a
/// line each, the control under them at its own width, all at the row's left padding.
fn stacked_row(t: &Theme, label: &str, detail: &str, control: impl IntoElement) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .items_start()
        .gap(dp(10.))
        .min_h(dp(48.))
        .px(dp(16.))
        .py(dp(12.))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(dp(2.))
                .child(
                    div()
                        .font_weight(FontWeight::MEDIUM)
                        .child(label.to_string()),
                )
                .when(!detail.is_empty(), |d| {
                    d.child(meta(detail.to_string(), t.text3))
                }),
        )
        .child(control)
        .into_any_element()
}

/// How far mail is kept (`fill_hint`), with a bar while messages download (`bar`, the
/// marks it glides between).
fn kept_status(t: &Theme, hint: &str, bar: Option<(f32, f32)>) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(dp(6.))
        .w_full()
        .child(meta(hint.to_string(), t.text3))
        .when_some(bar, |d, bar| {
            d.child(
                div()
                    .w_full()
                    .max_w(dp(320.))
                    .child(crate::ui::progress_bar(t, "kept-bar", bar, 4.)),
            )
        })
}

/// A row whose label is more than its words (a button beside them, say).
fn row_with(t: &Theme, label: AnyElement, detail: &str, control: impl IntoElement) -> AnyElement {
    div()
        .flex()
        .items_center()
        .gap(dp(16.))
        // One height for every row of a card, whatever its control.
        .min_h(dp(48.))
        .px(dp(16.))
        .py(dp(10.))
        .child(
            div()
                .flex_1()
                .min_w(dp(0.))
                .flex()
                .flex_col()
                .gap(dp(2.))
                .child(label)
                .when(!detail.is_empty(), |d| {
                    d.child(meta(detail.to_string(), t.text3))
                }),
        )
        .child(control)
        .into_any_element()
}

/// An on/off switch.
fn switch(t: &Theme, on: bool) -> Div {
    div()
        .flex()
        .flex_none()
        .w(dp(36.))
        .h(dp(21.))
        // A border either way, so the knob keeps the same inset on and off.
        .p(dp(1.))
        .border_1()
        .rounded_full()
        .cursor_pointer()
        .when(on, |d| {
            d.justify_end()
                .bg(t.violet)
                .border_color(gpui::transparent_black())
        })
        .when(!on, |d| d.bg(t.hover).border_color(t.border_strong))
        .child(
            div()
                .size(dp(17.))
                .rounded_full()
                .bg(gpui::white())
                .shadow(vec![shadow(c(0x000000, 0.25), 1., 2., 0.)]),
        )
}

impl SettingsWindow {
    /// A switch row that flips a preference.
    #[allow(clippy::too_many_arguments)]
    fn toggle(
        &self,
        t: &Theme,
        id: &'static str,
        label: &str,
        detail: &str,
        on: bool,
        cx: &mut Context<Self>,
        flip: impl Fn(&mut Nimbra) + 'static,
    ) -> AnyElement {
        row(
            t,
            label,
            detail,
            switch(t, on)
                .id(id)
                .stop(self.stops.get(id, cx).round(10.5), t)
                .on_click(cx.listener(move |this, _, _, cx| this.set(cx, |n| flip(n)))),
        )
    }

    /// A segmented choice of a preference; `pick` receives the index chosen and the
    /// preference is saved.
    #[allow(clippy::too_many_arguments)]
    fn choice(
        &self,
        t: &Theme,
        id: &'static str,
        beside: &str,
        options: &[&str],
        selected: usize,
        cx: &mut Context<Self>,
        pick: impl Fn(&mut Nimbra, usize) + Clone + 'static,
    ) -> AnyElement {
        self.choice_with(t, id, beside, options, selected, cx, move |this, i, cx| {
            let pick = pick.clone();
            this.set(cx, move |n| pick(n, i))
        })
    }

    /// A segmented choice; `pick` receives the index chosen. Like the inbox's All/Unread
    /// switch, the highlight slides from the old option to the new one. `beside` is the
    /// label it sits next to in its row ("" when it has the row's width): when it does not
    /// fit there at the window's width, it is a field showing the option picked, with a
    /// list of them all.
    #[allow(clippy::too_many_arguments)]
    fn choice_with(
        &self,
        t: &Theme,
        id: &'static str,
        beside: &str,
        options: &[&str],
        selected: usize,
        cx: &mut Context<Self>,
        pick: impl Fn(&mut Self, usize, &mut Context<Self>) + Clone + 'static,
    ) -> AnyElement {
        const SIZE: f32 = 12.5;
        const H: f32 = 22.;
        const GAP: f32 = 2.;
        const SLIDE: Duration = Duration::from_millis(260);
        // Each option is as wide as its label (measured) plus padding, so the highlight
        // can move between known places.
        let widths: Vec<f32> = options
            .iter()
            .map(|label| (label_width(cx, label, SIZE) + 22.).ceil())
            .collect();
        let spot = |i: usize| -> (f32, f32) {
            let x: f32 = widths[..i].iter().map(|w| w + GAP).sum();
            (x, widths[i])
        };
        // Its own width (the options, their gaps, its padding and border), and the label's
        // with the row's gap when it sits beside one.
        let natural: f32 = widths.iter().sum::<f32>()
            + GAP * (options.len().saturating_sub(1)) as f32
            + 2. * 2.
            + 2. * 1.;
        let label = if beside.is_empty() {
            0.
        } else {
            16. + label_width(cx, beside, 13.).ceil()
        };
        if natural + label > self.room {
            return self.choice_list(t, id, options, selected, cx, pick);
        }
        let (to_x, to_w) = spot(selected.min(options.len() - 1));
        let pill = div()
            .absolute()
            .top(dp(2.))
            .h(dp(H))
            .rounded(dp(6.))
            .bg(t.raised)
            .border_1()
            .border_color(t.border_strong)
            .shadow(vec![shadow(
                c(0x000000, if t.dark { 0.25 } else { 0.08 }),
                1.,
                3.,
                0.,
            )]);
        let pill = match self.slides.get(id) {
            Some(&(from, at, n))
                if at.elapsed() < SLIDE && from != selected && !crate::system::reduces_motion() =>
            {
                let (from_x, from_w) = spot(from.min(options.len() - 1));
                pill.with_animation(
                    (id, n),
                    Animation::new(SLIDE).with_easing(ease_out_quint()),
                    move |d, delta| {
                        d.left(dp(2. + from_x + (to_x - from_x) * delta))
                            .w(dp(from_w + (to_w - from_w) * delta))
                    },
                )
                .into_any_element()
            }
            _ => pill.left(dp(2. + to_x)).w(dp(to_w)).into_any_element(),
        };
        let hover = t.hover;
        let count = options.len();
        // One stop for the whole control: ← and → pick the option beside the one picked.
        let step = {
            let pick = pick.clone();
            move |this: &mut Self, by: isize, cx: &mut Context<Self>| {
                let to = (selected as isize + by).clamp(0, count as isize - 1) as usize;
                if to != selected {
                    let n = this.slides.get(id).map_or(0, |s| s.2) + 1;
                    this.slides.insert(id, (selected, Instant::now(), n));
                    pick(this, to, cx)
                }
            }
        };
        let back = step.clone();
        div()
            .id((id, usize::MAX))
            .stop(self.stops.get(id, cx), t)
            .key_context("SettingsChoice")
            .on_action(cx.listener(move |this, _: &OptionNext, _, cx| step(this, 1, cx)))
            .on_action(cx.listener(move |this, _: &OptionPrev, _, cx| back(this, -1, cx)))
            .flex()
            .flex_none()
            .gap(dp(GAP))
            .p(dp(2.))
            .rounded(dp(8.))
            .bg(t.hover)
            .border_1()
            .border_color(t.border)
            .child(pill)
            .children(options.iter().enumerate().map(|(i, label)| {
                let on = i == selected;
                let pick = pick.clone();
                div()
                    .id((id, i))
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .w(dp(widths[i]))
                    .h(dp(H))
                    .rounded(dp(6.))
                    .cursor_pointer()
                    .text_size(dp(SIZE))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(if on { t.text } else { t.text2 })
                    .when(!on, |d| d.hover(move |s| s.bg(hover)))
                    .child(label.to_string())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if i != selected {
                            let n = this.slides.get(id).map_or(0, |s| s.2) + 1;
                            this.slides.insert(id, (selected, Instant::now(), n));
                        }
                        pick(this, i, cx)
                    }))
            }))
            .into_any_element()
    }

    /// A choice too wide for its row: a field with the option picked and a chevron, opening
    /// the list of options under it (the account fields' list), the picked one checked.
    fn choice_list(
        &self,
        t: &Theme,
        id: &'static str,
        options: &[&str],
        selected: usize,
        cx: &mut Context<Self>,
        pick: impl Fn(&mut Self, usize, &mut Context<Self>) + Clone + 'static,
    ) -> AnyElement {
        let anchor = self
            .choice_anchors
            .borrow_mut()
            .entry(id)
            .or_default()
            .clone();
        let labels: Vec<String> = options.iter().map(|o| o.to_string()).collect();
        let current = labels.get(selected).cloned().unwrap_or_default();
        let place = anchor.clone();
        div()
            .id(id)
            .stop(self.stops.get(id, cx), t)
            .flex()
            .flex_none()
            .items_center()
            .gap(dp(8.))
            .h(dp(30.))
            .pl(dp(12.))
            .pr(dp(10.))
            .rounded(dp(8.))
            .bg(t.hover)
            .border_1()
            .border_color(t.border)
            .cursor_pointer()
            .hover(|s| s.border_color(t.border_strong))
            .press(t)
            .text_size(dp(12.5))
            .font_weight(FontWeight::MEDIUM)
            .whitespace_nowrap()
            .child(current)
            .child(icon("down", 14., t.text2))
            .child(
                gpui::canvas(
                    move |bounds, _, _| {
                        place.set((
                            from_screen(bounds.origin.x),
                            from_screen(bounds.origin.y + bounds.size.height),
                            from_screen(bounds.size.width),
                        ));
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                let pick = pick.clone();
                let pick: OptionPick = std::rc::Rc::new(move |this, i, cx| pick(this, i, cx));
                let options = labels
                    .iter()
                    .enumerate()
                    .map(|(i, label)| (label.clone(), i == selected))
                    .collect();
                this.open_list(
                    ListPick::Option(pick),
                    Vec::new(),
                    options,
                    anchor.get(),
                    window,
                    cx,
                );
            }))
            .into_any_element()
    }

    // ------------------------------------------------------------ sections

    fn general(&mut self, t: &Theme, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let n = self.owner.read(cx);
        let (login, every, updating, save_to) = (
            n.login_item,
            n.settings.check_every,
            n.settings.auto_update,
            n.save_to.clone(),
        );
        let login_row = row(
            t,
            &t!("settings-login"),
            "",
            switch(t, login)
                .id("login")
                .stop(self.stops.get("login", cx).round(10.5), t)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.owner.update(cx, |n, cx| {
                        match crate::system::set_open_at_login(!n.login_item) {
                            Ok(()) => n.login_item = !n.login_item,
                            Err(message) => n.notice = Some(message.into()),
                        }
                        cx.notify();
                    });
                })),
        );
        let every_options = [
            t!("settings-seconds", n = 10),
            t!("settings-seconds", n = 30),
            t!("settings-minutes", n = 1),
            t!("settings-minutes", n = 5),
        ];
        let every_options: Vec<&str> = every_options.iter().map(|o| o.as_ref()).collect();
        let every_label = t!("settings-check-every");
        let every_row = row(
            t,
            &every_label,
            "",
            self.choice(
                t,
                "every",
                &every_label,
                &every_options,
                match every {
                    0..=20 => 0,
                    21..=45 => 1,
                    46..=150 => 2,
                    _ => 3,
                },
                cx,
                |n, i| n.settings.check_every = [10, 30, 60, 300][i],
            ),
        );
        // Downloads, the folder chosen (its name; picking it again changes it), or the
        // system's Save dialog for each file.
        let other = match &save_to.folder {
            Some(folder) => short(&crate::saving::folder_name(folder), 18).to_string(),
            None => t!("settings-save-other").to_string(),
        };
        let save_detail = match (&save_to.folder, save_to.ask) {
            (_, true) => t!(
                "settings-save-ask-detail",
                folder = match &save_to.folder {
                    Some(folder) => crate::saving::folder_name(folder),
                    None => t!("settings-save-downloads").to_string(),
                }
            )
            .to_string(),
            (Some(folder), false) => folder.display().to_string(),
            (None, false) => String::new(),
        };
        let save_label = t!("settings-save-to");
        let (downloads, ask) = (t!("settings-save-downloads"), t!("settings-save-ask"));
        let save_row = row(
            t,
            &save_label,
            &save_detail,
            self.choice_with(
                t,
                "save-to",
                &save_label,
                &[downloads.as_ref(), other.as_str(), ask.as_ref()],
                match (&save_to.folder, save_to.ask) {
                    (_, true) => 2,
                    (Some(_), false) => 1,
                    (None, false) => 0,
                },
                cx,
                |this, i, cx| this.pick_save_to(i, cx),
            ),
        );
        // Nimbra in the tray (the menu bar on a Mac): its own preference (`tray`), saved at
        // once, and the icon comes or goes with it.
        let kept = crate::tray::kept_in_tray();
        let tray_detail = if crate::tray::available() {
            t!("settings-tray-detail")
        } else {
            t!("settings-tray-none")
        };
        let tray_row = row(
            t,
            &t!("settings-tray"),
            &tray_detail,
            switch(t, kept)
                .id("tray")
                .stop(self.stops.get("tray", cx).round(10.5), t)
                .on_click(cx.listener(move |_, _, _, cx| {
                    crate::tray::set_kept_in_tray(!kept);
                    cx.notify();
                })),
        );
        let update_row = self.toggle(
            t,
            "auto-update",
            &t!("settings-auto-update"),
            &t!("settings-auto-update-detail"),
            updating,
            cx,
            |n| n.settings.auto_update = !n.settings.auto_update,
        );
        // Opening at login needs macOS 13 on a Mac. Updating is everywhere; on Linux only the
        // .deb's Nimbra has a package source to update from.
        let mut rows = vec![tray_row, every_row, save_row];
        if crate::system::can_open_at_login() {
            rows.insert(0, login_row);
        }
        if !cfg!(target_os = "linux") || crate::update::enabled() {
            rows.push(update_row);
        }
        if bundled() {
            rows.insert(0, self.mail_app_row(t, cx));
        }
        rows.insert(0, self.language_row(t, cx));
        // Swipe Actions (`swipe_settings.rs`).
        vec![
            group(t, None, rows),
            self.swipe_settings(t, cx),
            self.backup_settings(t, cx),
        ]
    }

    /// Settings › General › Language: System (the system's preferred language Nimbra
    /// speaks), then each language by its own name. Switches every window at once.
    fn language_row(&self, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        use crate::i18n::Language;
        let kept = self.owner.read(cx).settings.language.clone();
        let system = t!("settings-language-system");
        let mut options: Vec<&str> = vec![system.as_ref()];
        options.extend(Language::ALL.iter().map(|language| language.label()));
        let selected = kept
            .as_deref()
            .and_then(Language::from_id)
            .and_then(|kept| Language::ALL.iter().position(|l| *l == kept))
            .map_or(0, |at| at + 1);
        row(
            t,
            &t!("settings-language"),
            &t!("settings-language-detail"),
            self.choice_list(t, "language", &options, selected, cx, |this, i, cx| {
                let picked = i
                    .checked_sub(1)
                    .and_then(|at| Language::ALL.get(at))
                    .map(|language| language.id().to_string());
                this.owner.update(cx, |n, cx| n.set_language(picked, cx));
                cx.notify();
            }),
        )
    }

    /// Settings › General › Save attachments to: Downloads (0), a folder picked in the
    /// system's folder picker (1; cancelling keeps what was there), or the Save dialog for
    /// each file (2), which starts in the folder.
    fn pick_save_to(&mut self, i: usize, cx: &mut Context<Self>) {
        let now = self.owner.read(cx).save_to.clone();
        match i {
            0 => self.owner.update(cx, |n, cx| {
                n.set_save_to(crate::saving::SaveTo::default(), cx)
            }),
            2 => self.owner.update(cx, |n, cx| {
                n.set_save_to(crate::saving::SaveTo { ask: true, ..now }, cx)
            }),
            _ => {
                let picked = cx.prompt_for_paths(gpui::PathPromptOptions {
                    files: false,
                    directories: true,
                    multiple: false,
                    prompt: Some(t!("settings-save-choose")),
                });
                cx.spawn(async move |this, cx| {
                    let Ok(Ok(Some(mut folders))) = picked.await else {
                        return;
                    };
                    let Some(folder) = folders.pop().filter(|f| f.is_dir()) else {
                        return;
                    };
                    this.update(cx, |this, cx| {
                        this.owner.update(cx, |n, cx| {
                            n.set_save_to(
                                crate::saving::SaveTo {
                                    folder: Some(folder),
                                    ask: false,
                                },
                                cx,
                            )
                        });
                        cx.notify();
                    })
                    .ok();
                })
                .detach();
            }
        }
        cx.notify();
    }

    fn mail_app_row(&mut self, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let control = match &self.mail_app {
            None => div(),
            // Done: a soft mint badge, a check in a filled circle and the name.
            Some(app) if app.ours => div()
                .flex()
                .items_center()
                .gap(dp(7.))
                .h(dp(28.))
                .pl(dp(5.))
                .pr(dp(12.))
                .rounded_full()
                .bg(t.mint.opacity(0.1))
                .border_1()
                .border_color(t.mint.opacity(0.28))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_center()
                        .size(dp(18.))
                        .rounded_full()
                        .bg(t.mint)
                        .child(icon("done", 11., t.surface)),
                )
                .child(
                    div()
                        .text_size(dp(13.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(t.text)
                        .child("Nimbra"),
                ),
            Some(app) => div()
                .flex()
                .items_center()
                .gap(dp(12.))
                .when(!app.name.is_empty(), |d| {
                    d.child(meta(app.name.clone(), t.text3))
                })
                .child(
                    button(
                        t,
                        ButtonKind::Secondary,
                        &t!("settings-mail-app-make-default"),
                        None,
                    )
                    .id("default-mail-app")
                    .stop(self.stops.get("default-mail-app", cx), t)
                    .h(dp(MAIL_APP_CONTROL))
                    .press_soft()
                    .when(self.making_default, |b| b.opacity(0.5))
                    .on_click(cx.listener(|this, _, _, cx| this.make_default_mail_app(cx))),
                ),
        };
        // As tall as the button in every state, so the row keeps its height when it goes.
        let control = div()
            .flex()
            .items_center()
            .h(dp(MAIL_APP_CONTROL))
            .child(control);
        row(t, &t!("settings-mail-app"), "", control)
    }

    /// ↑ or ↓ on an account's grip (at `at` of `count`): the account moves a place, and its
    /// grip, now at the new place, keeps the focus.
    fn move_account_by(
        &mut self,
        id: &str,
        at: usize,
        by: isize,
        count: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let to = at as isize + by;
        if to < 0 || to as usize >= count {
            return;
        }
        let to = to as usize;
        self.owner.update(cx, |n, cx| n.move_account(id, to, cx));
        crate::ui::set_keyboard_focus(true);
        self.stops.reveal();
        window.focus(&self.stops.handle(("account-grip", to), cx), cx);
        cx.notify();
    }

    /// ↑ or ↓ on a picture source's grip: it takes the place `to` (the source shown above
    /// or below), its grip keeping the focus.
    fn move_source_to(
        &mut self,
        id: &str,
        to: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(to) = to else { return };
        self.owner.update(cx, |n, cx| {
            let sources = super::pictures::moved(&n.settings.avatar_sources, id, to);
            if sources != n.settings.avatar_sources {
                n.set_avatar_sources(sources, cx);
            }
        });
        crate::ui::set_keyboard_focus(true);
        self.stops.reveal();
        window.focus(&self.stops.handle(("picture-source-grip", to), cx), cx);
        cx.notify();
    }

    /// Tab (`back`: Shift-Tab): the next control, or the control before; while a dialog is
    /// open, its Cancel and its other button in turn.
    fn tab_on(&mut self, back: bool, window: &mut Window, cx: &mut Context<Self>) {
        crate::ui::set_keyboard_focus(true);
        if self.dialog_open() {
            let [cancel, confirm] = &self.dialog_buttons;
            let next = if cancel.is_focused(window) {
                confirm
            } else if confirm.is_focused(window) || back {
                cancel
            } else {
                confirm
            };
            window.focus(next, cx);
        } else {
            self.stops.reveal();
            if back {
                window.focus_prev(cx);
            } else {
                window.focus_next(cx);
            }
        }
        cx.notify();
    }

    fn dialog_open(&self) -> bool {
        self.confirm_remove.is_some()
            || self.confirm_delete.is_some()
            || self.confirm_reset_shortcuts
            || self.confirm_import.is_some()
    }

    /// A section from the keyboard (⌘1-9 or Ctrl+1-9), the sections keeping the focus.
    fn go_to_page(&mut self, tab: Tab, window: &mut Window, cx: &mut Context<Self>) {
        if self.dialog_open() || self.record.is_some() {
            return;
        }
        crate::ui::set_keyboard_focus(true);
        let listing = self.listing;
        self.show(tab, None, cx);
        if self.single && !listing {
            // The sections are hidden: the page's way back to them takes the focus.
            self.focus_into_page(cx);
        } else {
            self.listing = listing;
            window.focus(&self.sidebar_focus, cx);
        }
    }

    /// From the sections, in a window too narrow for both: the page in their place, its
    /// link back to them focused, so Tab goes on into the page.
    fn focus_into_page(&mut self, cx: &mut Context<Self>) {
        self.listing = false;
        self.pending_focus = Some(self.stops.handle("settings-sections-back", cx));
        self.stops.reveal();
        cx.notify();
    }

    /// Back from a page to the sections, in a window too narrow for both: false when they
    /// are shown already, or beside the page.
    fn back_to_sections(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.single || self.listing {
            return false;
        }
        self.listing = true;
        self.pending_focus = Some(self.sidebar_focus.clone());
        cx.notify();
        true
    }

    /// The next section (`by` 1) or the one before (-1), stopping at the ends.
    fn step_page(&mut self, by: isize, window: &mut Window, cx: &mut Context<Self>) {
        let at = Tab::ALL.iter().position(|&t| t == self.tab).unwrap_or(0) as isize;
        let to = (at + by).clamp(0, Tab::ALL.len() as isize - 1) as usize;
        self.go_to_page(Tab::ALL[to], window, cx);
    }

    /// Back from a page under a section (its back link, or Escape): from Blocked senders
    /// to Privacy & Security, and a step back through Add account.
    /// False when no page was open: a section is shown already.
    fn page_back(&mut self, cx: &mut Context<Self>) -> bool {
        let adding = self
            .owner
            .read(cx)
            .account_sheet
            .as_ref()
            .is_some_and(|sheet| sheet.in_settings);
        // From the form opened on an account's page, back to that page; from the page, back
        // to the list.
        let editing = !adding && self.editing_account.take().is_some();
        let on_page = self.blocked_page || self.activity_page || adding || editing;
        self.blocked_page = false;
        self.activity_page = false;
        self.owner.update(cx, |n, cx| n.account_settings_back(cx));
        cx.notify();
        on_page
    }

    /// An account's page › Sign-in › Protocol, for a password IMAP account: Check for JMAP
    /// asks its server whether it offers JMAP, only when pressed. Found, Switch to JMAP
    /// opens the sign-in form; not found, the line says so and the check can be asked again.
    fn jmap_row(
        &mut self,
        t: &Theme,
        account: &crate::settings::AccountRef,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        super::add_account::upgrade_domain(account)?;
        let host = account.servers.as_ref()?.imap.host.clone();
        let owner = self.owner.read(cx);
        if owner.is_demo() || owner.store_of(&account.id).is_none() {
            return None;
        }
        let selected = account.clone();
        let check = self.jmap_checks.get(&account.id);
        let detail = match check {
            Some(JmapCheck::Found(_)) => t!("accounts-jmap-found").to_string(),
            Some(JmapCheck::Missing) => t!("accounts-jmap-missing").to_string(),
            Some(JmapCheck::Failed) => t!("accounts-jmap-unreachable").to_string(),
            Some(JmapCheck::Checking) | None => format!("IMAP · {host}"),
        };
        let action = match check {
            Some(JmapCheck::Checking) => button(
                t,
                ButtonKind::Secondary,
                &t!("accounts-checking-jmap"),
                None,
            )
            .opacity(crate::theme::DISABLED)
            .cursor_default()
            .into_any_element(),
            Some(JmapCheck::Found(found)) => {
                let found = found.clone();
                button(t, ButtonKind::Primary, &t!("accounts-convert-jmap"), None)
                    .id("account-jmap")
                    .stop(self.stops.get("account-jmap", cx), t)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.open_jmap_conversion(&selected, found.clone(), cx);
                    }))
                    .into_any_element()
            }
            Some(JmapCheck::Missing | JmapCheck::Failed) | None => {
                button(t, ButtonKind::Secondary, &t!("accounts-check-jmap"), None)
                    .id("account-jmap")
                    .stop(self.stops.get("account-jmap", cx), t)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.check_jmap(&selected, cx);
                    }))
                    .into_any_element()
            }
        };
        Some(row(t, &t!("accounts-protocol"), &detail, action))
    }

    /// Asks the account's server whether it offers JMAP: the one network request of the
    /// switch before the user signs in, made only when Check for JMAP is pressed.
    fn check_jmap(&mut self, account: &crate::settings::AccountRef, cx: &mut Context<Self>) {
        if matches!(self.jmap_checks.get(&account.id), Some(JmapCheck::Checking)) {
            return;
        }
        self.jmap_checks
            .insert(account.id.clone(), JmapCheck::Checking);
        cx.notify();
        let selected = account.clone();
        cx.spawn(async move |this, cx| {
            let address = selected.email.clone();
            let found = cx
                .background_executor()
                .spawn(async move { crate::jmap::discover(&address) })
                .await;
            this.update(cx, |this, cx| {
                let check = match found {
                    Ok(Some(found)) => JmapCheck::Found(found),
                    Ok(None) => JmapCheck::Missing,
                    Err(_) => JmapCheck::Failed,
                };
                // Found, Switch to JMAP waits on the account's page to be pressed.
                this.jmap_checks.insert(selected.id.clone(), check);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn open_jmap_conversion(
        &mut self,
        account: &crate::settings::AccountRef,
        found: crate::jmap::Discovered,
        cx: &mut Context<Self>,
    ) {
        let window = cx.entity_id();
        self.owner.update(cx, |owner, cx| {
            owner.open_jmap_conversion(account, found, window, cx)
        });
        cx.notify();
    }

    fn accounts(&mut self, t: &Theme, cx: &mut Context<Self>) -> Vec<AnyElement> {
        // Adding an account: the form, here in Settings, instead of the list.
        if self
            .owner
            .read(cx)
            .account_sheet
            .as_ref()
            .is_some_and(|s| s.in_settings)
        {
            return self
                .owner
                .update(cx, |n, cx| n.account_settings_page(t, cx));
        }
        // An account's page, while it is still here.
        if let Some(id) = self.editing_account.clone() {
            let account = self
                .owner
                .read(cx)
                .settings
                .accounts
                .iter()
                .find(|a| a.id == id)
                .cloned();
            match account {
                Some(account) => return self.account_page(t, account, cx),
                None => self.editing_account = None,
            }
        }
        let usage = self.usage(cx);
        let n = self.owner.read(cx);
        let accounts = n.settings.accounts.clone();
        let active = n.account_id.clone();
        let connected = n.connection.is_some();
        // Google's sign-in needs its setup; any other address does not.
        let can_add = true;
        let photos = n.photos.clone();
        let chosen = n.chosen_photos.clone();
        let picture_error = n.picture_error.clone();
        let account_hint = n.account_hint.clone();
        let photo_answers = n.photo_answers.clone();
        let active_provider = accounts
            .iter()
            .find(|a| a.id == active)
            .map(|a| provider_of(a).0);
        // A chosen picture answers for the account: nothing to say about the provider's.
        let photo_answer = n
            .photo_answers
            .get(&active)
            .copied()
            .filter(|_| connected && !chosen.contains(&active));
        let several = accounts.len() >= 2;
        let count = accounts.len();
        // A row about the photo goes under the accounts (see the end).
        let google = matches!(active_provider, Some(Provider::Gmail));
        let microsoft = matches!(active_provider, Some(Provider::Microsoft));
        let mut rows: Vec<AnyElement> = accounts
            .iter()
            .enumerate()
            .map(|(i, account)| {
                // The account whose mail the window has: its avatar is drawn as the user's own.
                let current = account.id == active;
                let remove = (account.id.clone(), account.email.clone());
                let choose_for = account.id.clone();
                let unchoose_for = account.id.clone();
                let has_chosen = chosen.contains(&account.id);
                // A Microsoft sign-in made before Nimbra asked for the profile: signing in
                // again lets Microsoft share the photo.
                let photo_refused = provider_of(account).0 == Provider::Microsoft
                    && !has_chosen
                    && photo_answers.get(&account.id) == Some(&PhotoAnswer::NotAllowed);
                let sign_in_for = account.id.clone();
                // A JMAP account takes a new API token here (the old one revoked, or
                // refused), as the main window's Sign in again does.
                // Fastmail's takes a new API token; any other JMAP server a password or API key.
                let token_for = account
                    .jmap
                    .as_ref()
                    .map(|server| (account.id.clone(), server.is_fastmail()));
                let hint = account_hint
                    .as_ref()
                    .filter(|(id, _)| *id == account.id)
                    .map(|(_, hint)| hint.clone());
                let error = picture_error
                    .as_ref()
                    .filter(|(id, _)| *id == account.id)
                    .map(|(_, error)| error.clone());
                let initials = account
                    .email
                    .chars()
                    .next()
                    .map(|c| c.to_uppercase().to_string())
                    .unwrap_or_default();
                let grip_id = account.id.clone();
                let (kind, provider) = provider_of(account);
                // What it keeps on this device, once measured: after the provider, in the row
                // and in its look while dragged.
                let kept_here: String = usage
                    .as_ref()
                    .and_then(|u| u.of(&account.id))
                    .map(|mine| {
                        let size = crate::storage::size(mine.bytes);
                        match mine.kept {
                            Some(kept) => format!(" · {} · {size}", messages(kept.messages)),
                            None => format!(" · {size}"),
                        }
                    })
                    .unwrap_or_default();
                let provider_line = format!("{provider}{kept_here}");
                // The row as it shows, for its card while it is dragged (`glide::lifted`):
                // its photo and badge, address, provider, any note, Sign out and the grip.
                let look: crate::glide::Look = {
                    let dark = t.dark;
                    let photo = photos.get(&account.id).cloned();
                    let (email, initials, provider) = (
                        account.email.clone(),
                        initials.clone(),
                        provider_line.clone(),
                    );
                    let (error, hint) = (error.clone(), hint.clone());
                    std::rc::Rc::new(move || {
                        let t = Theme::of(dark);
                        let face = match &photo {
                            Some(photo) => me_avatar(Some(photo), &initials, 36.),
                            None if current => me_avatar(None, &initials, 36.),
                            None => avatar(crate::data::tone_for(&email), &initials, 36.)
                                .into_any_element(),
                        };
                        let badge = div()
                            .absolute()
                            .right(dp(-4.))
                            .bottom(dp(-4.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(dp(18.))
                            .rounded_full()
                            .bg(t.raised)
                            .border_1()
                            .border_color(t.border_strong)
                            .child(provider_logo(&t, kind, 10.));
                        div()
                            .flex()
                            .items_center()
                            .gap(dp(14.))
                            .px(dp(16.))
                            .py(dp(14.))
                            .child(
                                div()
                                    .relative()
                                    .flex_none()
                                    .size(dp(36.))
                                    .child(face)
                                    .child(badge),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .flex_1()
                                    .min_w(dp(0.))
                                    .gap(dp(4.))
                                    .child(
                                        div().flex().items_center().h(dp(22.)).min_w(dp(0.)).child(
                                            div()
                                                .min_w(dp(0.))
                                                .truncate()
                                                .font_weight(FontWeight::MEDIUM)
                                                .child(email.clone()),
                                        ),
                                    )
                                    .child(meta(provider.clone(), t.text3))
                                    .children(error.clone().map(|error| {
                                        div().text_size(dp(12.5)).text_color(t.rose).child(error)
                                    }))
                                    .children(hint.clone().map(|hint| {
                                        div().text_size(dp(12.5)).text_color(t.text3).child(hint)
                                    })),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_none()
                                    .items_center()
                                    .gap(dp(4.))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .size(dp(30.))
                                            .child(icon("sign-out", 15., t.text3)),
                                    )
                                    .child(div().p(dp(6.)).child(icon("grip", 16., t.text3))),
                            )
                            .into_any_element()
                    })
                };
                let dragged = DraggedAccount {
                    id: account.id.clone(),
                    look,
                    dark: t.dark,
                };
                // The photo, with where its mail comes from in a badge on its corner. Hovered,
                // it says it can be changed: a click chooses a picture of the user's own
                // (kept on this Mac, sent nowhere), and on one chosen an × takes the provider
                // badge's place to remove it.
                let hover_group = SharedString::from(format!("account-photo-{i}"));
                let scrim = t.scrim;
                let photo = div()
                    .id(("account-photo", i))
                    .stop(self.stops.get(("account-photo", i), cx), t)
                    .group(hover_group.clone())
                    .relative()
                    .flex_none()
                    .size(dp(36.))
                    .cursor_pointer()
                    .tooltip(tip(t.dark, t!("settings-account-choose-picture"), ""))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let id = choose_for.clone();
                        this.owner
                            .update(cx, |n, cx| n.choose_account_picture(id, cx));
                    }))
                    .child(if let Some(photo) = photos.get(&account.id) {
                        me_avatar(Some(photo), &initials, 36.)
                    } else if current {
                        me_avatar(None, &initials, 36.)
                    } else {
                        avatar(crate::data::tone_for(&account.email), &initials, 36.)
                            .into_any_element()
                    })
                    .child(
                        div()
                            .absolute()
                            .inset_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_full()
                            .bg(scrim)
                            .invisible()
                            .group_hover(hover_group.clone(), |s| s.visible())
                            .child(icon("image", 14., t.text)),
                    )
                    .child(
                        div()
                            .id(("account-provider", i))
                            .absolute()
                            .right(dp(-4.))
                            .bottom(dp(-4.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(dp(18.))
                            .rounded_full()
                            .bg(t.raised)
                            .border_1()
                            .border_color(t.border_strong)
                            .when(has_chosen, |d| {
                                d.group_hover(hover_group.clone(), |s| s.invisible())
                            })
                            .tooltip(tip(t.dark, provider.clone(), ""))
                            .child(provider_logo(t, kind, 10.)),
                    )
                    .when(has_chosen, |d| {
                        d.child(
                            div()
                                .id(("remove-picture", i))
                                .absolute()
                                .right(dp(-4.))
                                .bottom(dp(-4.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .size(dp(18.))
                                .rounded_full()
                                .bg(t.raised)
                                .border_1()
                                .border_color(t.border_strong)
                                .cursor_pointer()
                                .invisible()
                                .group_hover(hover_group, |s| s.visible())
                                .tooltip(tip(t.dark, t!("settings-account-remove-picture"), ""))
                                .child(icon("x", 10., t.text2))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    // The photo under it would choose a picture.
                                    cx.stop_propagation();
                                    let id = unchoose_for.clone();
                                    this.owner
                                        .update(cx, |n, cx| n.remove_account_picture(id, cx));
                                })),
                        )
                    });
                // Small text buttons, quieter than the card's other buttons.
                let quiet = |label: SharedString| {
                    let hover = t.hover;
                    let text = t.text;
                    div()
                        .flex()
                        .items_center()
                        .h(dp(24.))
                        .px(dp(8.))
                        .rounded(dp(6.))
                        .cursor_pointer()
                        .text_size(dp(12.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(t.text2)
                        .hover(move |s| s.bg(hover).text_color(text))
                        .child(label)
                };
                let details = div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(dp(2.))
                    // The provider in words (after the address, when a nickname is the
                    // title), then what can be done with it. Wraps rather than running
                    // under the row's buttons when the text is large.
                    .child(div().min_w(dp(0.)).mr(dp(6.)).child(meta(
                        if account.nickname.is_empty() {
                            provider_line.clone()
                        } else {
                            format!("{} · {}", account.email, provider_line)
                        },
                        t.text3,
                    )))
                    .when(photo_refused, |d| {
                        d.child(
                            quiet(t!("settings-account-sign-in-again"))
                                .id(("photo-sign-in", i))
                                .stop(self.stops.get(("photo-sign-in", i), cx), t)
                                .tooltip(tip(t.dark, t!("settings-account-photo-sign-in-tip"), ""))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    let id = sign_in_for.clone();
                                    this.owner
                                        .update(cx, |n, cx| n.sign_in_again_for_photo(id, cx));
                                })),
                        )
                    })
                    .when_some(token_for, |d, (id, fastmail)| {
                        let (label, hint) = if fastmail {
                            (
                                t!("settings-account-new-token"),
                                t!("settings-account-new-token-tip"),
                            )
                        } else {
                            (
                                t!("settings-account-sign-in-again"),
                                t!("settings-account-sign-in-again-tip"),
                            )
                        };
                        d.child(
                            quiet(label)
                                .id(("account-token", i))
                                .stop(self.stops.get(("account-token", i), cx), t)
                                .tooltip(tip(t.dark, hint, ""))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    let id = id.clone();
                                    this.owner
                                        .update(cx, |n, cx| n.open_token_form_in_settings(id, cx));
                                })),
                        )
                    });
                let text = div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w(dp(0.))
                    .gap(dp(4.))
                    // The address.
                    .child(
                        div().flex().items_center().h(dp(22.)).min_w(dp(0.)).child(
                            div()
                                .min_w(dp(0.))
                                .truncate()
                                .font_weight(FontWeight::MEDIUM)
                                .child(account.shown_name().to_string()),
                        ),
                    )
                    .child(details)
                    .when_some(error, |d, error| {
                        d.child(div().text_size(dp(12.5)).text_color(t.rose).child(error))
                    })
                    .when_some(hint, |d, hint| {
                        d.child(div().text_size(dp(12.5)).text_color(t.text3).child(hint))
                    });
                let rose = t.rose;
                let hover = t.hover;
                let edit_for = account.id.clone();
                let ends = div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(dp(4.))
                    // Its page: name, colour, and signing in again.
                    .child(
                        div()
                            .id(("edit-account", i))
                            .stop(self.stops.get(("edit-account", i), cx), t)
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(dp(30.))
                            .rounded(dp(8.))
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover))
                            .tooltip(tip(t.dark, t!("settings-account-edit"), ""))
                            .child(icon("draft", 15., t.text3))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.editing_account = Some(edit_for.clone());
                                cx.notify();
                            })),
                    )
                    // Sign out asks first, in a dialog.
                    .child(
                        div()
                            .id(("remove-account", i))
                            .stop(self.stops.get(("remove-account", i), cx), t)
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(dp(30.))
                            .rounded(dp(8.))
                            .cursor_pointer()
                            .hover(move |s| s.bg(rose.opacity(0.12)))
                            .tooltip(tip(t.dark, t!("settings-sign-out"), ""))
                            .group(SharedString::from(format!("remove-account-{i}")))
                            .child(icon("sign-out", 15., t.text3).group_hover(
                                SharedString::from(format!("remove-account-{i}")),
                                move |s| s.text_color(rose),
                            ))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let (id, email) = remove.clone();
                                this.dialog_return =
                                    Some(this.stops.handle(("remove-account", i), cx));
                                this.ask_remove(id, email, cx);
                            })),
                    )
                    // A handle that says the row can be dragged to another place.
                    .when(several, |d| {
                        d.child(
                            div()
                                .id(("account-grip", i))
                                .stop(self.stops.get(("account-grip", i), cx).round(6.), t)
                                // ↑ and ↓ move the account, its grip keeping the focus.
                                .key_context("SettingsGrip")
                                .on_action(cx.listener({
                                    let id = grip_id.clone();
                                    move |this, _: &MoveUp, window, cx| {
                                        this.move_account_by(&id, i, -1, count, window, cx)
                                    }
                                }))
                                .on_action(cx.listener({
                                    let id = grip_id.clone();
                                    move |this, _: &MoveDown, window, cx| {
                                        this.move_account_by(&id, i, 1, count, window, cx)
                                    }
                                }))
                                .flex_none()
                                .p(dp(6.))
                                .rounded(dp(6.))
                                .cursor(gpui::CursorStyle::OpenHand)
                                .tooltip(tip(t.dark, t!("settings-drag-to-reorder"), ""))
                                .child(icon("grip", 16., t.text3)),
                        )
                    });
                let content = div()
                    .id(("account-row", i))
                    .flex()
                    .items_center()
                    .gap(dp(14.))
                    .px(dp(16.))
                    .py(dp(14.))
                    .child(photo)
                    .child(text)
                    .child(ends);
                if !several {
                    return content.into_any_element();
                }
                // Dragged onto another row, it takes that row's place; the rows it passes make
                // room for it (`glide::slot`).
                let key = crate::glide::key_of(&account.id);
                crate::glide::slot::<DraggedAccount>(
                    "settings-accounts",
                    key,
                    divided(t, crate::glide::lined("settings-accounts", key, i), content),
                )
                .on_drag(dragged, move |dragged, grab, window, cx| {
                    crate::glide::start_in(
                        "settings-accounts",
                        key,
                        true,
                        dragged,
                        grab,
                        window,
                        cx,
                    )
                })
                .on_drop(cx.listener(move |this, dragged: &DraggedAccount, _, cx| {
                    crate::glide::landed();
                    let id = dragged.id.clone();
                    this.owner.update(cx, |n, cx| n.move_account(&id, i, cx));
                }))
                .into_any_element()
            })
            .collect();
        if rows.is_empty() {
            rows.push(row(t, &t!("settings-no-account"), "", div()));
        }
        let actions = div().flex().gap(dp(8.)).when(can_add, |d| {
            d.child(
                button(t, ButtonKind::Secondary, &t!("settings-account-add"), None)
                    .id("add-account")
                    .stop(self.stops.get("add-account", cx), t)
                    .press_soft()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.tab = Tab::Accounts;
                        this.owner
                            .update(cx, |n, cx| n.open_account_form_in_settings(cx));
                    })),
            )
        });
        let check_again = |cx: &mut Context<Self>| {
            button(
                t,
                ButtonKind::Secondary,
                &t!("settings-account-photo-check-again"),
                None,
            )
            .id("check-photo")
            .stop(self.stops.get("check-photo", cx), t)
            .press_soft()
            .on_click(cx.listener(|this, _, _, cx| {
                this.owner.update(cx, |n, cx| n.check_photo_again(cx));
            }))
        };
        match photo_answer {
            Some(PhotoAnswer::NotAllowed) if microsoft => rows.push(row(
                t,
                &t!("settings-account-photo-microsoft"),
                &t!("settings-account-photo-microsoft-detail"),
                div(),
            )),
            _ if !google => {}
            Some(PhotoAnswer::NotAllowed) => rows.push(row(
                t,
                &t!("settings-account-photo-google"),
                &t!("settings-account-photo-google-detail"),
                button(
                    t,
                    ButtonKind::Secondary,
                    &t!("settings-account-photo-allow"),
                    None,
                )
                .id("allow-photo")
                .stop(self.stops.get("allow-photo", cx), t)
                .press_soft()
                .on_click(cx.listener(|this, _, _, cx| {
                    this.owner.update(cx, |n, cx| n.allow_profile_photo(cx));
                })),
            )),
            Some(PhotoAnswer::Unchecked) => rows.push(row(
                t,
                &t!("settings-account-photo-letter"),
                &t!("settings-account-photo-letter-detail"),
                check_again(cx),
            )),
            Some(PhotoAnswer::None) => rows.push(row(
                t,
                &t!("settings-account-photo-none"),
                &t!("settings-account-photo-none-detail"),
                check_again(cx),
            )),
            Some(PhotoAnswer::Theirs) | None => {}
        }
        // The accounts' rows draw their lines as they slide (`divided`); the rows under them
        // get theirs here.
        let rows = rows
            .into_iter()
            .enumerate()
            .map(|(at, row)| {
                if several && at < count {
                    row
                } else {
                    divided(t, at > 0, row).into_any_element()
                }
            })
            .collect();
        vec![
            group_divided(t, None, rows),
            div()
                .flex()
                .flex_col()
                .gap(dp(8.))
                .child(actions)
                // The consequence, at the moment it matters.
                .into_any_element(),
        ]
    }

    fn appearance(&mut self, t: &Theme, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let n = self.owner.read(cx);
        let (theme, colors, size, zoom, newest_first, subject_own_line, look) = (
            n.settings.theme,
            n.settings.theme_colors,
            n.settings.reader_text,
            // The size drawn at: what was picked, or the largest that fits below it.
            (crate::ui::zoom() * 100.).round() as u16,
            n.settings.newest_first,
            n.settings.subject_own_line,
            n.look,
        );
        // Small previews of each look.
        // GPUI clips to a rectangle, not to the rounded tile: the preview's own outer corners
        // are rounded to fit inside the border (`picture_tiles`).
        let half = |th: Theme, left: bool, right: bool| {
            div()
                .flex_1()
                // Its share of the tile, whatever it holds: wider, its rounded corner would
                // fall outside the tile and the square middle show.
                .min_w(dp(0.))
                .overflow_hidden()
                .h_full()
                .flex()
                .bg(th.surface)
                .when(left, |d| d.rounded_l(dp(INNER)))
                .when(right, |d| d.rounded_r(dp(INNER)))
                // Its parts are shares of it, not points: a narrow window's tiles are half as
                // wide, and lines of a set length ran out of the half, cut off at its edge.
                .child(
                    div()
                        .flex_none()
                        .w(gpui::relative(0.3))
                        .h_full()
                        .bg(th.sidebar)
                        .when(left, |d| d.rounded_l(dp(INNER)))
                        .border_r_1()
                        .border_color(th.border)
                        .px(dp(5.))
                        .py(dp(6.))
                        .child(bar(th.violet).w_full()),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(dp(0.))
                        .flex()
                        .flex_col()
                        .gap(dp(5.))
                        .px(dp(7.))
                        .py(dp(8.))
                        .child(bar(th.text2).w(gpui::relative(0.7)).h(dp(5.)))
                        .child(bar(th.border_strong).w_full())
                        .child(bar(th.border_strong).w(gpui::relative(0.85))),
                )
        };
        let both = |colors: Colors, light: bool, dark: bool| {
            let th = |dark| Theme::of_colors(colors, dark);
            div()
                .flex()
                .size_full()
                .when(light, |d| d.child(half(th(false), true, !dark)))
                .when(dark, |d| d.child(half(th(true), !light, true)))
        };
        const THEMES: [ThemeChoice; 3] =
            [ThemeChoice::System, ThemeChoice::Light, ThemeChoice::Dark];
        let tiles = self.picture_tiles(
            t,
            "theme-tile",
            vec![
                (t!("settings-theme-system"), both(colors, true, true)),
                (t!("settings-theme-light"), both(colors, true, false)),
                (t!("settings-theme-dark"), both(colors, false, true)),
            ],
            THEMES.iter().position(|c| *c == theme).unwrap_or(0),
            cx,
            |this, i, cx| this.owner.update(cx, |n, cx| n.set_theme(THEMES[i], cx)),
        );
        // Each in light and dark, as the Theme above shows it.
        let shown = (theme != ThemeChoice::Dark, theme != ThemeChoice::Light);
        // Custom stands apart from the presets' windows: a fan of colours over them, its
        // own once made, else a spectrum of the label colours.
        let made = self.owner.read(cx).settings.custom_colors.is_some();
        let fan: Vec<gpui::Hsla> = if made {
            let th = Theme::of_colors(Colors::Custom, t.dark);
            vec![th.violet, th.rose, th.amber, th.mint, th.sky]
        } else {
            [0, 1, 3, 6, 7]
                .iter()
                .filter_map(|&i| crate::theme::hex_color(nimbra_core::label_colors::PALETTE[i].1))
                .collect()
        };
        let fan = || {
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .children(fan.iter().copied().enumerate().map(|(i, color)| {
                    div()
                        .size(dp(20.))
                        .when(i > 0, |d| d.ml(dp(-6.)))
                        .rounded_full()
                        .border_2()
                        .border_color(t.raised)
                        .bg(color)
                }))
        };
        let picture = |c: Colors| {
            let window = both(c, shown.0, shown.1);
            if c == Colors::Custom {
                div().relative().size_full().child(window).child(fan())
            } else {
                window
            }
        };
        let colors_tiles = self.picture_tiles(
            t,
            "colors-tile",
            Colors::ALL
                .iter()
                .map(|c| (colors_name(*c), picture(*c)))
                .collect(),
            Colors::ALL.iter().position(|c| *c == colors).unwrap_or(0),
            cx,
            |this, i, cx| {
                this.owner
                    .update(cx, |n, cx| n.set_theme_colors(Colors::ALL[i], cx))
            },
        );
        // The same slider as the Aa button's over each message: beside its words where
        // both fit, under them where they don't.
        let size_row = if self.room < 220. + 16. + 240. {
            stacked_row
        } else {
            row
        };
        let size_row = size_row(
            t,
            &t!("settings-text-size"),
            &t!(
                "settings-text-size-detail",
                size = super::text_size::size_name(size).to_lowercase()
            ),
            div()
                .id("settings-text-size-keys")
                // One stop for the slider: ← and → a size smaller or bigger.
                .stop(self.stops.get("settings-text-size", cx), t)
                .key_context("SettingsChoice")
                .on_action(cx.listener(move |this, _: &OptionPrev, _, cx| {
                    this.owner
                        .update(cx, |n, cx| n.set_text_size(size.step(-1), cx));
                    cx.notify();
                }))
                .on_action(cx.listener(move |this, _: &OptionNext, _, cx| {
                    this.owner
                        .update(cx, |n, cx| n.set_text_size(size.step(1), cx));
                    cx.notify();
                }))
                // As wide as it was, or the card's width when that is less (a large
                // interface size).
                .w_full()
                .max_w(dp(220.))
                .child(super::text_size::slider(
                    t,
                    "settings-text-size",
                    size,
                    &self.text_slider,
                    cx,
                    |this: &mut Self, size: TextSize, cx| {
                        this.owner.update(cx, |n, cx| n.set_text_size(size, cx));
                        cx.notify();
                    },
                )),
        );
        // Only the sizes the main window fits on its screen at (`ui::sizes_that_fit`).
        let steps = crate::ui::sizes_that_fit(crate::ui::main_screen_room(cx));
        let labels: Vec<String> = steps.iter().map(|s| format!("{s}%")).collect();
        let zoom_row = row(
            t,
            &t!("settings-interface-size"),
            &t!("settings-interface-size-detail"),
            self.choice_with(
                t,
                "interface-size",
                &t!("settings-interface-size"),
                &labels.iter().map(String::as_str).collect::<Vec<_>>(),
                steps.iter().position(|s| *s == zoom).unwrap_or(1),
                cx,
                move |this, i, cx| {
                    this.owner
                        .update(cx, |n, cx| n.set_interface_zoom(steps[i], cx));
                },
            ),
        );
        let order_row = self.toggle(
            t,
            "newest-first",
            &t!("settings-newest-first"),
            &t!("settings-newest-first-detail"),
            newest_first,
            cx,
            |n| n.settings.newest_first = !n.settings.newest_first,
        );
        let pick_look = |change: fn(&mut ListLook, usize)| {
            move |this: &mut Self, i: usize, cx: &mut Context<Self>| {
                let mut next = look;
                change(&mut next, i);
                this.owner.update(cx, |n, cx| n.set_look(next, cx));
            }
        };
        // Each picture shows the other settings as they are: the pane's at the density
        // chosen, the density's in the pane chosen, and so on.
        let pane = |no_split: bool, density: Density| {
            window_picture(
                t,
                ListLook {
                    no_split,
                    density,
                    ..look
                },
            )
        };
        let inbox = |starred_first: bool| {
            window_picture(
                t,
                ListLook {
                    starred_first,
                    ..look
                },
            )
        };
        let inbox_tiles = self.picture_tiles(
            t,
            "inbox-type",
            vec![
                (t!("settings-inbox-default"), inbox(false)),
                (t!("settings-inbox-starred-first"), inbox(true)),
            ],
            usize::from(look.starred_first),
            cx,
            pick_look(|look, i| look.starred_first = i == 1),
        );
        let pane_tiles = self.picture_tiles(
            t,
            "reading-pane",
            vec![
                (t!("settings-pane-right"), pane(false, look.density)),
                (t!("settings-pane-no-split"), pane(true, look.density)),
            ],
            usize::from(look.no_split),
            cx,
            pick_look(|look, i| look.no_split = i == 1),
        );
        let density_tiles = self.picture_tiles(
            t,
            "density",
            vec![
                (
                    t!("settings-density-default"),
                    pane(look.no_split, Density::Default),
                ),
                (
                    t!("settings-density-comfortable"),
                    pane(look.no_split, Density::Comfortable),
                ),
                (
                    t!("settings-density-compact"),
                    pane(look.no_split, Density::Compact),
                ),
            ],
            Density::ALL
                .iter()
                .position(|d| *d == look.density)
                .unwrap_or(0),
            cx,
            pick_look(|look, i| look.density = Density::ALL[i]),
        );
        // On one line, the subject has no line of its own to take.
        let lines_row = (look.density == Density::Default || !look.no_split).then(|| {
            self.toggle(
                t,
                "subject-own-line",
                &t!("settings-subject-own-line"),
                &t!("settings-subject-own-line-detail"),
                subject_own_line,
                cx,
                |n| n.settings.subject_own_line = !n.settings.subject_own_line,
            )
        });
        let row_buttons = self.row_buttons(t, cx);
        let pictures = self.profile_pictures(t, cx);
        // Only the Mac's Dock takes another icon from a running app: Windows' shortcuts and a
        // Linux desktop's dock read the installed program's own.
        let icons = cfg!(target_os = "macos").then(|| {
            group(
                t,
                Some(&t!("settings-app-icon")),
                vec![self.app_icons(t, cx)],
            )
        });
        [
            group(t, Some(&t!("settings-theme")), vec![tiles]),
            group(
                t,
                Some(&t!("settings-colors")),
                std::iter::once(colors_tiles)
                    .chain(
                        (colors == Colors::Custom)
                            .then(|| self.custom_editor(t, cx))
                            .into_iter()
                            .flatten(),
                    )
                    .collect(),
            ),
            group(t, None, vec![zoom_row, size_row]),
        ]
        .into_iter()
        .chain(icons)
        .chain([
            group(t, Some(&t!("settings-inbox-type")), vec![inbox_tiles]),
            group(t, Some(&t!("settings-reading-pane")), vec![pane_tiles]),
            group(t, Some(&t!("settings-density")), vec![density_tiles]),
            group(t, None, lines_row.into_iter().chain([order_row]).collect()),
            group(t, Some(&t!("settings-row-buttons")), row_buttons),
            group_divided(t, Some(&t!("settings-pictures")), pictures),
        ])
        .chain(self.sidebar_groups(t, cx))
        .collect()
    }

    /// Settings › Appearance › Sidebar: each mailbox of the Split Inbox and Mailbox
    /// sections, shown or hidden (as its right-click does), and whether a section ends with
    /// its "4 hidden" row. The inbox can only go while the accounts lead to it.
    fn sidebar_groups(&mut self, t: &Theme, cx: &mut Context<Self>) -> Vec<AnyElement> {
        /// The switches' ids, one per mailbox (ids are static).
        const IDS: [&str; 24] = [
            "sidebar-show-0",
            "sidebar-show-1",
            "sidebar-show-2",
            "sidebar-show-3",
            "sidebar-show-4",
            "sidebar-show-5",
            "sidebar-show-6",
            "sidebar-show-7",
            "sidebar-show-8",
            "sidebar-show-9",
            "sidebar-show-10",
            "sidebar-show-11",
            "sidebar-show-12",
            "sidebar-show-13",
            "sidebar-show-14",
            "sidebar-show-15",
            "sidebar-show-16",
            "sidebar-show-17",
            "sidebar-show-18",
            "sidebar-show-19",
            "sidebar-show-20",
            "sidebar-show-21",
            "sidebar-show-22",
            "sidebar-show-23",
        ];
        let (entries, hidden_row) = {
            let owner = self.owner.read(cx);
            let bar = owner.sidebar_now();
            let entries: Vec<(View, SharedString, bool, bool)> = ["split", "mailbox"]
                .into_iter()
                .flat_map(|section| bar.all_views(section))
                .map(|view| {
                    (
                        view,
                        owner.title(view),
                        !bar.is_hidden(view),
                        bar.can_hide(view),
                    )
                })
                .collect();
            (entries, owner.sidebar_prefs.hidden_row)
        };
        let mut rows = Vec::new();
        for (index, (view, title, shown, can)) in entries.into_iter().enumerate() {
            let Some(id) = IDS.get(index).copied() else {
                break;
            };
            if !can {
                // The only way to the inbox (one account): on, and not to be turned off.
                rows.push(row(
                    t,
                    &title,
                    &t!("settings-sidebar-inbox-stays"),
                    switch(t, true).opacity(0.4),
                ));
                continue;
            }
            rows.push(self.toggle(t, id, &title, "", shown, cx, move |n| {
                let hidden = n.sidebar_now().is_hidden(view);
                n.mark_hidden(view, !hidden);
            }));
        }
        let row_switch = self.toggle(
            t,
            "sidebar-hidden-row",
            &t!("settings-sidebar-hidden-row"),
            &t!("settings-sidebar-hidden-row-detail"),
            hidden_row,
            cx,
            |n| {
                let mut prefs = n.sidebar_prefs;
                prefs.hidden_row = !prefs.hidden_row;
                n.sidebar_prefs = prefs;
                crate::sidebar_prefs::save(prefs);
            },
        );
        vec![
            group(t, Some(&t!("settings-sidebar")), rows),
            group(t, None, vec![row_switch]),
        ]
    }

    /// The buttons a row in the list shows under the pointer, each on or off. Once
    /// `MAX_ROW_BUTTONS` are on, the others are inert until one is turned off.
    fn row_buttons(&mut self, t: &Theme, cx: &mut Context<Self>) -> Vec<AnyElement> {
        use nimbra_core::settings::{MAX_ROW_BUTTONS, RowButton};
        let shown = self.owner.read(cx).settings.row_buttons.clone();
        let full = shown.len() >= MAX_ROW_BUTTONS;
        RowButton::ALL
            .into_iter()
            .map(|button| {
                let (id, label) = match button {
                    RowButton::Done => ("row-done", t!("settings-row-button-done")),
                    RowButton::Snooze => ("row-snooze", t!("settings-row-button-snooze")),
                    RowButton::Remind => ("row-remind", t!("settings-row-button-remind")),
                    RowButton::Read => ("row-read", t!("settings-row-button-read")),
                    RowButton::Star => ("row-star", t!("settings-row-button-star")),
                    RowButton::Trash => ("row-trash", t!("settings-row-button-trash")),
                    RowButton::Spam => ("row-spam", t!("settings-row-button-spam")),
                };
                let on = shown.contains(&button);
                if on || !full {
                    self.toggle(t, id, &label, "", on, cx, move |n| {
                        n.settings.set_row_button(button, !on);
                    })
                } else {
                    row(
                        t,
                        &label,
                        "",
                        switch(t, false).opacity(0.45).cursor_default(),
                    )
                }
            })
            .collect()
    }

    /// Appearance › Colors with Custom picked: a preset to start from, light or dark, the
    /// eight colours beside a picture of them, and the hex of the one picked with others
    /// to choose from. Each change shows at once, everywhere.
    fn custom_editor(&mut self, t: &Theme, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let dark = self.custom_dark.unwrap_or(t.dark);
        let custom = self
            .owner
            .read(cx)
            .settings
            .custom_colors
            .clone()
            .unwrap_or_default();
        let side = if dark { &custom.dark } else { &custom.light };
        let hexes = crate::theme::custom_hexes(side, dark);
        let role = self.custom_role.min(crate::theme::CUSTOM_ROLES - 1);
        // The field follows the colour picked, unless it is what was typed.
        if self.custom_hex_for.map(|(d, r, _)| (d, r)) != Some((dark, role)) {
            self.custom_hex_for = Some((dark, role, hexes[role]));
            let text = format!("#{:06x}", hexes[role]);
            self.custom_hex
                .update(cx, |input, cx| input.set(text, usize::MAX, cx));
        }
        const PRESETS: [Colors; 6] = [
            Colors::Nimbra,
            Colors::Mono,
            Colors::One,
            Colors::Nord,
            Colors::JetBrains,
            Colors::Meridian,
        ];
        let names: Vec<SharedString> = std::iter::once(t!("settings-custom-start-pick"))
            .chain(PRESETS.iter().map(|c| colors_name(*c)))
            .collect();
        let names: Vec<&str> = names.iter().map(|n| n.as_ref()).collect();
        let start = row(
            t,
            &t!("settings-custom-start"),
            &t!("settings-custom-start-detail"),
            self.choice_list(t, "custom-start", &names, 0, cx, |this, i, cx| {
                if let Some(preset) = i.checked_sub(1).and_then(|i| PRESETS.get(i)) {
                    this.custom_hex_for = None;
                    this.owner
                        .update(cx, |n, cx| n.start_custom_from(*preset, cx));
                }
            }),
        );
        let light = t!("settings-theme-light");
        let dark_name = t!("settings-theme-dark");
        let editing_name = t!("settings-custom-editing");
        let editing = row(
            t,
            &editing_name,
            &t!("settings-custom-editing-detail"),
            self.choice_with(
                t,
                "custom-editing",
                &editing_name,
                &[light.as_ref(), dark_name.as_ref()],
                dark as usize,
                cx,
                |this, i, cx| {
                    this.custom_dark = Some(i == 1);
                    cx.notify();
                },
            ),
        );
        let in_color = t!("settings-custom-icons-color");
        let one_color = t!("settings-custom-icons-plain");
        let icons_name = t!("settings-custom-icons");
        let icons = row(
            t,
            &icons_name,
            &t!("settings-custom-icons-detail"),
            self.choice_with(
                t,
                "custom-icons",
                &icons_name,
                &[in_color.as_ref(), one_color.as_ref()],
                side.sidebar_icons_plain as usize,
                cx,
                move |this, i, cx| {
                    this.owner
                        .update(cx, |n, cx| n.set_custom_icons_plain(dark, i == 1, cx));
                },
            ),
        );
        let role_names = custom_role_names();
        let chips = div().w_full().flex().flex_wrap().gap(dp(6.)).children(
            role_names.iter().enumerate().map(|(i, name)| {
                let on = i == role;
                div()
                    .id(("custom-role", i))
                    .stop(self.stops.get(("custom-role", i), cx), t)
                    .flex()
                    .items_center()
                    .gap(dp(7.))
                    .w(dp(150.))
                    .px(dp(8.))
                    .py(dp(6.))
                    .rounded(dp(8.))
                    .border_1()
                    .border_color(if on { t.violet } else { t.border })
                    .when(on, |d| d.bg(t.hover))
                    .cursor_pointer()
                    .hover(|s| s.border_color(t.border_strong))
                    .child(
                        div()
                            .flex_none()
                            .size(dp(18.))
                            .rounded_full()
                            .border_1()
                            .border_color(t.border_strong)
                            .bg(crate::theme::c(hexes[i], 1.)),
                    )
                    .child(
                        div()
                            .whitespace_nowrap()
                            .text_color(if on { t.text } else { t.text2 })
                            .child(name.clone()),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.custom_role = i;
                        cx.notify();
                    }))
            }),
        );
        let th = Theme::of_colors(Colors::Custom, dark);
        // Beside two columns of the colours where they fit (as in Settings' first size),
        // else above them.
        let mut preview = div().flex_1().min_w(dp(180.)).max_w(dp(280.));
        preview.style().aspect_ratio = Some(240. / 164.);
        let pictured = div()
            .w_full()
            .flex()
            .flex_wrap()
            .items_start()
            .gap(dp(16.))
            .p(dp(16.))
            .child(
                preview
                    .flex()
                    .rounded(dp(10.))
                    .border_1()
                    .border_color(t.border)
                    .child(custom_preview(&th, (hexes[4], hexes[5]))),
            )
            .child(div().flex_none().w(dp(2. * 150. + 6.)).child(chips));
        // Others to choose from: each preset's for this colour, then the label colours.
        let mut offered: Vec<u32> = PRESETS
            .iter()
            .map(|p| crate::theme::preset_hexes(*p, dark)[role])
            .chain(
                nimbra_core::label_colors::PALETTE
                    .iter()
                    .filter_map(|(_, hex)| {
                        u32::from_str_radix(hex.trim_start_matches('#'), 16).ok()
                    }),
            )
            .collect();
        let mut seen = std::collections::HashSet::new();
        offered.retain(|hex| seen.insert(*hex));
        let dots =
            div()
                .flex()
                .flex_wrap()
                .gap(dp(5.))
                .children(offered.into_iter().enumerate().map(|(n, hex)| {
                    div()
                        .id(("custom-offer", n))
                        .size(dp(20.))
                        .rounded_full()
                        .border_1()
                        .border_color(if hex == hexes[role] { t.text } else { t.border })
                        .bg(crate::theme::c(hex, 1.))
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.custom_hex_for = None;
                            this.owner
                                .update(cx, |n, cx| n.set_custom_color(dark, role, hex, cx));
                        }))
                }));
        let readable = contrast(hexes[1], hexes[0]).min(contrast(hexes[3], hexes[2])) >= 4.5;
        let focus = self.custom_hex.read(cx).focus_handle(cx);
        let field = div()
            .relative()
            .flex()
            .items_center()
            .w(dp(110.))
            .h(dp(34.))
            .px(dp(12.))
            .rounded(dp(9.))
            .bg(t.hover)
            .border_1()
            .border_color(t.border)
            .font_family(crate::theme::MONO)
            .child(div().w_full().child(self.custom_hex.clone()))
            .child(self.stops.reveal_for(&focus));
        let hex_row = div()
            .flex()
            .flex_col()
            .child(row_with(
                t,
                div()
                    .font_weight(FontWeight::MEDIUM)
                    .child(role_names[role].clone())
                    .into_any_element(),
                &t!("settings-custom-hex-detail"),
                field,
            ))
            .child(div().px(dp(16.)).pb(dp(16.)).child(dots))
            .when(!readable, |d| {
                d.child(
                    div()
                        .px(dp(16.))
                        .pb(dp(16.))
                        .flex()
                        .items_center()
                        .gap(dp(6.))
                        .text_color(t.rose)
                        .child(icon("alert", 13., t.rose))
                        .child(t!("settings-custom-low-contrast")),
                )
            });
        vec![
            start,
            editing,
            pictured.into_any_element(),
            hex_row.into_any_element(),
            icons,
        ]
    }

    /// A whole `#rrggbb` typed in the custom colour's field shows at once.
    fn custom_hex_changed(&mut self, cx: &mut Context<Self>) {
        let Some((dark, role, shown)) = self.custom_hex_for else {
            return;
        };
        let text = self.custom_hex.read(cx).text();
        let Some(hex) = text
            .trim()
            .trim_start_matches('#')
            .get(..)
            .filter(|h| h.len() == 6)
            .and_then(|h| u32::from_str_radix(h, 16).ok())
        else {
            return;
        };
        if hex == shown {
            return;
        }
        self.custom_hex_for = Some((dark, role, hex));
        self.owner
            .update(cx, |n, cx| n.set_custom_color(dark, role, hex, cx));
    }

    /// Choices shown as small pictures of what each looks like (Settings › Appearance), an
    /// equal share of the row each, keeping their shape as the window grows or shrinks; the
    /// one picked is ringed. `pick` receives the index chosen.
    #[allow(clippy::too_many_arguments)]
    fn picture_tiles(
        &self,
        t: &Theme,
        id: &'static str,
        options: Vec<(SharedString, Div)>,
        selected: usize,
        cx: &mut Context<Self>,
        pick: impl Fn(&mut Self, usize, &mut Context<Self>) + Clone + 'static,
    ) -> AnyElement {
        const GAP: f32 = 16.;
        // As many to a row as leaves room for the longest name, the rows even; a short row
        // keeps the others' widths, with empty room at its end.
        let least = options
            .iter()
            .map(|(label, _)| label_width(cx, label, 13.).ceil() + 8.)
            .fold(56., f32::max);
        let count = options.len();
        let per_row = per_row(count, self.room, GAP, least);
        let mut tiles: Vec<AnyElement> = options
            .into_iter()
            .enumerate()
            .map(|(i, (label, picture))| {
                let on = i == selected;
                let pick = pick.clone();
                let mut preview = div();
                preview.style().aspect_ratio = Some(150. / 92.);
                div()
                    .id((id, i))
                    .stop(self.stops.get((id, i), cx), t)
                    .flex_1()
                    .min_w(dp(0.))
                    .flex()
                    .flex_col()
                    .gap(dp(8.))
                    .cursor_pointer()
                    .child(
                        preview
                            .flex()
                            .w_full()
                            .rounded(dp(10.))
                            .overflow_hidden()
                            .border_2()
                            .border_color(if on { t.violet } else { t.border })
                            .child(picture),
                    )
                    .child(
                        div()
                            .flex()
                            .justify_center()
                            .whitespace_nowrap()
                            .text_color(if on { t.text } else { t.text2 })
                            .when(on, |d| d.font_weight(FontWeight::MEDIUM))
                            .child(label),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| pick(this, i, cx)))
                    .into_any_element()
            })
            .collect();
        let mut rows = Vec::new();
        while !tiles.is_empty() {
            let rest = tiles.split_off(per_row.min(tiles.len()));
            let mut row = std::mem::replace(&mut tiles, rest);
            while row.len() < per_row {
                row.push(div().flex_1().into_any_element());
            }
            rows.push(div().flex().gap(dp(GAP)).children(row));
        }
        div()
            .flex()
            .flex_col()
            .gap(dp(GAP))
            .p(dp(16.))
            .children(rows)
            .into_any_element()
    }

    /// Settings › Appearance › App Icon: the icons to pick from, six to a row where they fit
    /// (fewer, in even rows, where they don't), the one in the Dock ringed. A pick shows in the Dock at once (`app_icon::choose`).
    fn app_icons(&mut self, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let current = crate::app_icon::current();
        // A tile's width: a card row's room (`self.room`, the grid has a row's padding),
        // shared by as many as leaves each its ringed icon and, where it can, its longest
        // name. The name gets it as a definite width, which GPUI's truncating needs (it
        // keeps the size a line first measured at).
        const GAP: f32 = 12.;
        let ring = crate::app_icon::THUMB + 2. * 2. + 2. * 2.;
        let longest = crate::app_icon::CHOICES
            .iter()
            .map(|c| {
                let name = crate::i18n::lookup(&format!("settings-app-icon-{}", c.key), None);
                label_width(cx, &name, 12.).ceil() + 4.
            })
            .fold(0., f32::max);
        let count = crate::app_icon::CHOICES.len();
        let mut per = per_row(count, self.room, GAP, ring.max(longest));
        // No room for the names at any count: the most that keep the icons whole.
        if (self.room - GAP * (per - 1) as f32) / (per as f32) < longest {
            per = per_row(count, self.room, GAP, ring);
        }
        let name_width = ((self.room - GAP * (per - 1) as f32) / per as f32).max(24.);
        // The thumbnails are made at the pixels they take, so none is drawn scaled.
        let pixels = (crate::app_icon::THUMB * crate::ui::zoom() * self.scale).round() as u32;
        let dark = t.dark;
        let missing = crate::app_icon::CHOICES
            .iter()
            .any(|c| c.thumbnail(dark, pixels).is_none());
        if missing && self.thumbs_making != Some((dark, pixels)) {
            self.thumbs_making = Some((dark, pixels));
            cx.spawn(async move |this, cx| {
                cx.background_spawn(async move { crate::app_icon::make_thumbnails(dark, pixels) })
                    .await;
                this.update(cx, |_, cx| cx.notify()).ok();
            })
            .detach();
        }
        let mut tile = |at: usize, choice: &'static crate::app_icon::Choice| {
            let on = choice.key == current;
            // Its room stays empty for the moment its thumbnail is being made.
            let picture = match choice.thumbnail(dark, pixels) {
                Some(thumb) => gpui::img(thumb)
                    .size(dp(crate::app_icon::THUMB))
                    .into_any_element(),
                None => div().size(dp(crate::app_icon::THUMB)).into_any_element(),
            };
            let hover = t.hover;
            div()
                .id(("app-icon", at))
                .stop(self.stops.get(("app-icon", at), cx), t)
                .flex_1()
                .min_w(dp(0.))
                .flex()
                .flex_col()
                .items_center()
                .gap(dp(6.))
                .cursor_pointer()
                .child(
                    div()
                        .flex_none()
                        .p(dp(2.))
                        .rounded(dp(16.))
                        .border_2()
                        .border_color(if on {
                            t.violet
                        } else {
                            gpui::transparent_black()
                        })
                        .when(!on, |d| d.hover(move |s| s.bg(hover)))
                        .child(picture),
                )
                // One line, whatever the width: a name that does not fit ends in "…".
                .child(
                    div()
                        .w(dp(name_width))
                        .truncate()
                        .text_center()
                        .text_size(dp(12.))
                        .text_color(if on { t.text } else { t.text2 })
                        .when(on, |d| d.font_weight(FontWeight::MEDIUM))
                        .child(crate::i18n::lookup(
                            &format!("settings-app-icon-{}", choice.key),
                            None,
                        )),
                )
                .on_click(cx.listener(move |_, _, _, cx| {
                    crate::app_icon::choose(choice.key);
                    cx.notify();
                }))
        };
        let choices = &crate::app_icon::CHOICES;
        div()
            .flex()
            .flex_col()
            .gap(dp(14.))
            .p(dp(16.))
            .children(choices.chunks(per).enumerate().map(|(r, chunk)| {
                div().flex().gap(dp(GAP)).children(
                    chunk
                        .iter()
                        .enumerate()
                        .map(|(i, choice)| tile(r * per + i, choice)),
                )
            }))
            .child(meta(t!("settings-app-icon-detail").to_string(), t.text3))
            .into_any_element()
    }

    /// Settings › Privacy & Security › Contacts: Apple Contacts, off until turned on (turning
    /// it on asks macOS for access the first time). The row says what it does or how many
    /// contacts are kept; what went wrong shows in full sentences in a callout under the card,
    /// with the way to put it right. Restricted (or not available, as in a build without
    /// the entitlement), the switch can do nothing, so the row is greyed out and takes no
    /// clicks. Refused, the row stays as it is: the switch can still go off, but not on
    /// (the callout's Open System Settings is the way to allow it).
    fn apple_contacts(&self, t: &Theme, cx: &mut Context<Self>) -> Vec<AnyElement> {
        use super::apple_contacts::Fix;
        let about = super::apple_contacts::about();
        let state = self.owner.read(cx).apple.row();
        let disabled = !state.available;
        // Refused and off, a click could only ask again for what macOS was told no.
        let inert = disabled || (state.refused && !state.on);
        let problem = state.problem || !state.available;
        let detail = if problem {
            about.as_ref()
        } else {
            state.detail.as_str()
        };
        let control = switch(t, state.on)
            .id("apple-contacts-switch")
            .stop(self.stops.get("apple-contacts-switch", cx).round(10.5), t)
            .when(inert, |d| d.cursor_default())
            .when(!inert, |d| {
                let on = !state.on;
                d.on_click(cx.listener(move |this, _, _, cx| {
                    this.owner
                        .update(cx, |n, cx| n.set_apple_contacts_on(on, cx));
                }))
            });
        let label = div()
            .font_weight(FontWeight::MEDIUM)
            .child(t!("settings-apple-contacts"))
            .into_any_element();
        let card = div()
            .when(disabled, |d| {
                d.opacity(crate::theme::DISABLED).cursor_default()
            })
            .child(row_with(t, label, detail, control))
            .into_any_element();
        let mut out = vec![group(t, Some(&t!("settings-contacts")), vec![card])];
        if problem {
            let fix = match state.fix {
                Fix::None => None,
                Fix::Retry => Some((t!("settings-contacts-try-again"), "apple-contacts-retry")),
                Fix::Ask => Some((t!("settings-contacts-allow"), "apple-contacts-ask")),
                Fix::OpenSettings => Some((
                    t!("settings-contacts-open-settings"),
                    "apple-contacts-settings",
                )),
            };
            let message = SharedString::from(state.detail.clone());
            out.push(
                div()
                    .flex()
                    .flex_col()
                    .gap(dp(8.))
                    .child(crate::ui::error_callout(t, &message, None))
                    // Its action under it, at the end, as in the Add account sheet.
                    .children(fix.map(|(label, id)| {
                        let open_settings = state.fix == Fix::OpenSettings;
                        div().flex().justify_end().child(
                            button(t, ButtonKind::Secondary, &label, None)
                                .id(id)
                                .stop(self.stops.get(id, cx), t)
                                .press_soft()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.owner.update(cx, |n, cx| {
                                        if open_settings {
                                            n.open_contacts_privacy();
                                        } else {
                                            n.retry_apple_contacts(cx);
                                        }
                                    });
                                })),
                        )
                    }))
                    .into_any_element(),
            );
        }
        out
    }

    /// Settings › Privacy & Security › Profile Pictures: how picture requests leave this Mac
    /// (`private_net`).
    fn picture_privacy(&self, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let secure_dns = self.owner.read(cx).settings.secure_dns;
        let rows = vec![self.toggle(
            t,
            "secure-dns",
            &t!("settings-encrypted-dns"),
            &t!("settings-encrypted-dns-detail"),
            secure_dns,
            cx,
            |n| n.settings.secure_dns = !n.settings.secure_dns,
        )];
        group(t, Some(&t!("settings-pictures")), rows)
    }

    /// Where sender pictures come from: one row per source, each with its switch, in the
    /// order they are asked (dragged to change it). Apple Contacts shows only while it can
    /// give photos (on in Privacy & Security, and allowed); hidden, it keeps its place.
    fn profile_pictures(&mut self, t: &Theme, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let sources = self.owner.read(cx).settings.avatar_sources.clone();
        let apple = super::apple_contacts::ON_THIS_SYSTEM && self.owner.read(cx).apple.wanted();
        // Indexes stay those of the whole list, which a drop moves within.
        let shown: Vec<(
            usize,
            &nimbra_core::settings::AvatarSourceSetting,
            nimbra_core::avatars::Source,
        )> = sources
            .iter()
            .enumerate()
            .filter_map(|(i, setting)| {
                let source = nimbra_core::avatars::Source::from_id(&setting.id)?;
                (apple || source != nimbra_core::avatars::Source::Apple)
                    .then_some((i, setting, source))
            })
            .collect();
        let order: Vec<usize> = shown.iter().map(|(i, ..)| *i).collect();
        shown
            .into_iter()
            .enumerate()
            .map(|(at, (i, setting, source))| {
                // The places of the sources shown above and below, for ↑ and ↓ on the grip.
                let above = at.checked_sub(1).map(|a| order[a]);
                let below = order.get(at + 1).copied();
                let (label, detail) = source_words(source);
                let id = setting.id.clone();
                let flip = id.clone();
                // The row as it shows, for its card while it is dragged (`glide::lifted`).
                let look: crate::glide::Look = {
                    let (dark, on) = (t.dark, setting.enabled);
                    let (label, detail) = (label.clone(), detail.clone());
                    std::rc::Rc::new(move || {
                        let t = Theme::of(dark);
                        let control = div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .gap(dp(10.))
                            .child(switch(&t, on))
                            .child(div().p(dp(6.)).child(icon("grip", 16., t.text3)));
                        row(&t, &label, &detail, control)
                    })
                };
                let dragged = DraggedSource {
                    id: id.clone(),
                    look,
                    dark: t.dark,
                };
                let control = div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(dp(10.))
                    .child(
                        switch(t, setting.enabled)
                            .id(("picture-source", i))
                            .stop(self.stops.get(("picture-source", i), cx).round(10.5), t)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let flip = flip.clone();
                                this.owner.update(cx, |n, cx| {
                                    let sources =
                                        super::pictures::flipped(&n.settings.avatar_sources, &flip);
                                    n.set_avatar_sources(sources, cx);
                                });
                            })),
                    )
                    .child(
                        div()
                            .id(("picture-source-grip", i))
                            .stop(self.stops.get(("picture-source-grip", i), cx).round(6.), t)
                            // ↑ and ↓ move the source past the one shown above or below.
                            .key_context("SettingsGrip")
                            .on_action(cx.listener({
                                let id = id.clone();
                                move |this, _: &MoveUp, window, cx| {
                                    this.move_source_to(&id, above, window, cx)
                                }
                            }))
                            .on_action(cx.listener({
                                let id = id.clone();
                                move |this, _: &MoveDown, window, cx| {
                                    this.move_source_to(&id, below, window, cx)
                                }
                            }))
                            .flex_none()
                            .p(dp(6.))
                            .rounded(dp(6.))
                            .cursor(gpui::CursorStyle::OpenHand)
                            .tooltip(tip(t.dark, t!("settings-drag-to-reorder"), ""))
                            .child(icon("grip", 16., t.text3)),
                    );
                // Dragged onto another row, it takes that row's place; the rows it passes make
                // room for it (`glide::slot`), each with its line.
                let key = crate::glide::key_of(&id);
                crate::glide::slot::<DraggedSource>(
                    "picture-sources",
                    key,
                    divided(
                        t,
                        crate::glide::lined("picture-sources", key, at),
                        row(t, &label, &detail, control),
                    ),
                )
                .w_full()
                .on_drag(dragged, move |dragged, grab, window, cx| {
                    crate::glide::start_in("picture-sources", key, true, dragged, grab, window, cx)
                })
                .on_drop(cx.listener(move |this, dragged: &DraggedSource, _, cx| {
                    crate::glide::landed();
                    let id = dragged.id.clone();
                    this.owner.update(cx, |n, cx| {
                        let sources = super::pictures::moved(&n.settings.avatar_sources, &id, i);
                        if sources != n.settings.avatar_sources {
                            n.set_avatar_sources(sources, cx);
                        }
                    });
                }))
                .into_any_element()
            })
            .collect()
    }

    fn reading(&mut self, t: &Theme, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let n = self.owner.read(cx);
        let (mark, original, images, dark_emails, reader_images) = (
            n.settings.mark_read,
            n.settings.original_view,
            n.settings.load_images,
            n.settings.dark_emails,
            n.settings.reader_images,
        );
        let mark_label = t!("settings-mark-read");
        let mark_options = [
            t!("settings-mark-read-opened"),
            t!("settings-mark-read-after", n = 2),
            t!("settings-mark-read-manually"),
        ];
        let mark_options: Vec<&str> = mark_options.iter().map(|o| o.as_ref()).collect();
        let mark_row = row(
            t,
            &mark_label,
            "",
            self.choice(
                t,
                "mark",
                &mark_label,
                &mark_options,
                match mark {
                    MarkRead::Open => 0,
                    MarkRead::Delay => 1,
                    MarkRead::Never => 2,
                },
                cx,
                |n, i| n.settings.mark_read = [MarkRead::Open, MarkRead::Delay, MarkRead::Never][i],
            ),
        );
        let mut rows = vec![
            mark_row,
            self.toggle(
                t,
                "original",
                &t!("settings-original"),
                &t!("settings-original-detail"),
                original,
                cx,
                |n| {
                    n.settings.original_view = !n.settings.original_view;
                    n.original = n.settings.original_view;
                },
            ),
            self.toggle(
                t,
                "images",
                &t!("settings-images"),
                &t!("settings-images-detail"),
                images,
                cx,
                |n| {
                    n.settings.load_images = !n.settings.load_images;
                    n.original_images = n.settings.load_images;
                },
            ),
            self.toggle(
                t,
                "reader-images",
                &t!("settings-reader-images"),
                &t!("settings-reader-images-detail"),
                reader_images,
                cx,
                |n| {
                    n.settings.reader_images = !n.settings.reader_images;
                    n.reader_images_in = None;
                },
            ),
        ];
        // Darkening needs WebKit (see webview.rs), so the switch is only where it works.
        if cfg!(target_os = "macos") {
            rows.insert(
                2,
                self.toggle(
                    t,
                    "dark-emails",
                    &t!("settings-dark-emails"),
                    &t!("settings-dark-emails-detail"),
                    dark_emails,
                    cx,
                    |n| n.settings.dark_emails = !n.settings.dark_emails,
                ),
            );
        }
        let mut out = vec![group(t, None, rows)];
        out.extend(self.images_from(t, cx));
        out
    }

    /// Reading › Always load images from: the senders and domains whose remote images load
    /// although Load remote images is off, each with Remove; a line saying so when there are
    /// none. Shown with the switch on too, so the list is never lost from sight, and its
    /// explanation says it only matters while the switch is off.
    fn images_from(&mut self, t: &Theme, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let entries = self.owner.read(cx).settings.images_from.clone();
        let title = t!("settings-images-from");
        let what = t!("settings-images-from-what");
        let how = t!("settings-images-from-how");
        let note = |says: String| {
            div()
                .px(dp(4.))
                .mt(dp(-4.))
                .child(meta(says, t.text3))
                .into_any_element()
        };
        if entries.is_empty() {
            return vec![
                group(
                    t,
                    Some(&title),
                    vec![row(t, &t!("settings-images-from-none"), &how, div())],
                ),
                note(what.to_string()),
            ];
        }
        let rows = entries
            .into_iter()
            .enumerate()
            .map(|(i, entry)| {
                let forgetting = entry.clone();
                row(
                    t,
                    &entry,
                    "",
                    button(
                        t,
                        ButtonKind::Secondary,
                        &t!("settings-images-from-remove"),
                        None,
                    )
                    .id(("forget-images-from", i))
                    .stop(self.stops.get(("forget-images-from", i), cx), t)
                    .press_soft()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let entry = forgetting.clone();
                        this.set(cx, move |n| n.settings.forget_images_from(&entry));
                    })),
                )
            })
            .collect();
        vec![group(t, Some(&title), rows), note(format!("{what} {how}"))]
    }

    fn composing(&mut self, t: &Theme, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let n = self.owner.read(cx);
        let (undo, quote, done) = (
            n.settings.undo_send,
            n.settings.quote_replies,
            n.settings.done_after_answer,
        );
        let undo_label = t!("settings-undo-send");
        let undo_options = [
            t!("settings-undo-send-off"),
            t!("settings-seconds", n = 5),
            t!("settings-seconds", n = 10),
            t!("settings-seconds", n = 20),
            t!("settings-seconds", n = 30),
        ];
        let undo_options: Vec<&str> = undo_options.iter().map(|o| o.as_ref()).collect();
        let undo_row = row(
            t,
            &undo_label,
            "",
            self.choice(
                t,
                "undo",
                &undo_label,
                &undo_options,
                match undo {
                    0 => 0,
                    1..=7 => 1,
                    8..=14 => 2,
                    15..=24 => 3,
                    _ => 4,
                },
                cx,
                |n, i| n.settings.undo_send = [0, 6, 10, 20, 30][i],
            ),
        );
        let quote_row = self.toggle(t, "quote", &t!("settings-quote"), "", quote, cx, |n| {
            n.settings.quote_replies = !n.settings.quote_replies
        });
        let done_row = self.toggle(
            t,
            "done-after-answer",
            &t!("settings-done-after-answer"),
            &t!("settings-done-after-answer-detail"),
            done,
            cx,
            |n| n.settings.done_after_answer = !n.settings.done_after_answer,
        );
        let mut rows = vec![undo_row, quote_row, done_row];
        // With several accounts: the one All inboxes and links from other apps write from.
        let n = self.owner.read(cx);
        if n.settings.accounts.len() >= 2
            && let Some(id) = n.settings.default_account().map(str::to_string)
        {
            let email = n.settings.default_email().unwrap_or_default().to_string();
            let photo = n.photos.get(&id).cloned();
            let field =
                self.account_field(t, AccountPick::SendFrom, &email, photo.as_ref(), true, cx);
            rows.insert(
                0,
                row(
                    t,
                    &t!("settings-send-from"),
                    &t!("settings-send-from-detail"),
                    field,
                ),
            );
        }
        let (addresses, caption) = self.addresses(t, cx);
        let signatures = self.signatures(t, cx);
        let by_address = self.alias_signatures(t, cx);
        let mut groups = vec![
            group(t, None, rows),
            group(t, Some(&t!("settings-addresses")), addresses),
            div()
                .px(dp(4.))
                .mt(dp(-4.))
                .child(meta(caption, t.text3))
                .into_any_element(),
            group(t, Some(&t!("settings-signatures")), signatures),
        ];
        if !by_address.is_empty() {
            groups.push(group(
                t,
                Some(&t!("settings-signatures-by-address")),
                by_address,
            ));
        }
        groups
    }

    /// Adds the signature Gmail keeps for `address` to `account` (`import_gmail_signature`)
    /// and shows it in the editor above, to look over.
    fn import_gmail_signature(
        &mut self,
        account: &str,
        address: &str,
        html: &str,
        cx: &mut Context<Self>,
    ) {
        let mut made = None;
        self.set(cx, |n| {
            made = n.settings.import_gmail_signature(account, address, html);
        });
        if let Some(id) = made {
            self.sig_pick = Some(SigPick::Signature(id));
            self.sig_source = None;
        }
        cx.notify();
    }

    /// Settings › Composing › Signatures by address: for each alias of the account whose
    /// signatures are shown, the one its mail starts with (its account's default, none or
    /// one of them), and its Gmail signature to use when Gmail has one not imported yet.
    fn alias_signatures(&mut self, t: &Theme, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let Some((account_id, _)) = self.sig_account(cx) else {
            return Vec::new();
        };
        let n = self.owner.read(cx);
        let Some(account) = n
            .settings
            .accounts
            .iter()
            .find(|a| a.id == account_id)
            .cloned()
        else {
            return Vec::new();
        };
        let signatures: Vec<(String, String)> = n
            .settings
            .signatures_of(&account_id)
            .map(|s| (s.id.clone(), s.name.clone()))
            .collect();
        let mut rows = Vec::new();
        // The account's own address: its signature is the account's default (the chips
        // above), so only Gmail's is offered here, while there is one to add.
        if !account.own.gmail_signature.is_empty()
            && !n
                .settings
                .has_signature_html(&account_id, &account.own.gmail_signature)
        {
            let (id, address) = (account_id.clone(), account.email.clone());
            let html = account.own.gmail_signature.clone();
            rows.push(row(
                t,
                &account.email,
                &t!("settings-signature-gmail-own"),
                button(
                    t,
                    ButtonKind::Secondary,
                    &t!("settings-signature-use-gmail"),
                    None,
                )
                .id("own-sig-gmail")
                .stop(self.stops.get("own-sig-gmail", cx), t)
                .press_soft()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.import_gmail_signature(&id, &address, &html, cx)
                })),
            ));
        }
        for (i, alias) in account.aliases.iter().enumerate() {
            let n = self.owner.read(cx);
            let selected = match n
                .settings
                .alias_signature_choice(&account_id, &alias.address)
            {
                None => 0,
                Some(crate::settings::AliasSignature::None) => 1,
                Some(crate::settings::AliasSignature::Own(id)) => signatures
                    .iter()
                    .position(|(s, _)| s == id)
                    .map_or(0, |k| k + 2),
            };
            let importable = !alias.gmail_signature.is_empty()
                && !n
                    .settings
                    .has_signature_html(&account_id, &alias.gmail_signature);
            let (account_default, no_signature) = (
                t!("settings-signature-account-default"),
                t!("settings-signature-none"),
            );
            let mut options = vec![account_default.as_ref(), no_signature.as_ref()];
            options.extend(signatures.iter().map(|(_, name)| name.as_str()));
            let ids: Vec<String> = signatures.iter().map(|(id, _)| id.clone()).collect();
            let (account, address) = (account_id.clone(), alias.address.clone());
            let picker = self.choice_list(
                t,
                alias_signature_id(i),
                &options,
                selected,
                cx,
                move |this, k, cx| {
                    let choice = match k {
                        0 => None,
                        1 => Some(None),
                        k => Some(ids.get(k - 2).map(String::as_str)),
                    };
                    let (account, address) = (account.clone(), address.clone());
                    this.set(cx, move |n| {
                        n.settings.set_alias_signature(&account, &address, choice)
                    });
                },
            );
            let import = importable.then(|| {
                let (account, address) = (account_id.clone(), alias.address.clone());
                let html = alias.gmail_signature.clone();
                button(
                    t,
                    ButtonKind::Secondary,
                    &t!("settings-signature-use-gmail"),
                    None,
                )
                .id(("alias-sig-gmail", i))
                .stop(self.stops.get(("alias-sig-gmail", i), cx), t)
                .press_soft()
                .tooltip(tip(t.dark, t!("settings-signature-use-gmail-tip"), ""))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.import_gmail_signature(&account, &address, &html, cx)
                }))
            });
            rows.push(row(
                t,
                &alias.address,
                "",
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(dp(8.))
                    .children(import)
                    .child(picker),
            ));
        }
        rows
    }

    // ------------------------------------------------------------ addresses

    /// The account whose addresses are shown: the one picked, or the default account (or
    /// the first).
    fn alias_account(&self, cx: &App) -> Option<crate::settings::AccountRef> {
        let settings = &self.owner.read(cx).settings;
        let wanted = self
            .alias_account
            .clone()
            .or_else(|| settings.default_account().map(str::to_string));
        settings
            .accounts
            .iter()
            .find(|a| Some(&a.id) == wanted.as_ref())
            .or(settings.accounts.first())
            .cloned()
    }

    fn pick_alias_account(&mut self, id: String, cx: &mut Context<Self>) {
        if self.alias_account.as_ref() != Some(&id) {
            self.alias_error = None;
        }
        self.alias_account = Some(id);
        cx.notify();
    }

    /// Adds the address typed (with its name) to the account shown, and saves it; or says
    /// why it was refused, under the fields.
    fn add_alias(&mut self, cx: &mut Context<Self>) {
        let Some(account) = self.alias_account(cx) else {
            return;
        };
        let address = self.alias_address.read(cx).text();
        let name = self.alias_name.read(cx).text();
        let added = self.owner.update(cx, |n, cx| {
            let Some(entry) = n.settings.accounts.iter_mut().find(|a| a.id == account.id) else {
                return Ok(());
            };
            entry.add_alias(&address, &name)?;
            n.save_settings(cx);
            cx.notify();
            Ok(())
        });
        match added {
            Ok(()) => {
                self.alias_error = None;
                for field in [&self.alias_address, &self.alias_name] {
                    field.update(cx, |input, cx| input.set(String::new(), 0, cx));
                }
                // Ready for another.
                self.pending_focus = Some(self.alias_address.read(cx).focus_handle(cx));
            }
            Err(refused) => self.alias_error = Some(refused),
        }
        cx.notify();
    }

    /// Takes `address` off the account shown's aliases, and saves it.
    fn remove_alias(&mut self, account: String, address: String, cx: &mut Context<Self>) {
        self.set(cx, move |n| {
            if let Some(entry) = n.settings.accounts.iter_mut().find(|a| a.id == account) {
                entry.remove_alias(&address);
            }
        });
    }

    /// Keeps what is typed as the shown account's name (`AccountRef::set_name`).
    fn own_name_changed(&mut self, cx: &mut Context<Self>) {
        let Some(account) = self.own_name_for.clone() else {
            return;
        };
        let name = self.own_name.read(cx).text();
        // Filled in for another account: the same name, nothing to save.
        let unchanged = self.owner.read(cx).settings.accounts.iter().any(|a| {
            let mut kept = a.clone();
            kept.set_name(&name);
            a.id == account && kept.name == a.name
        });
        if unchanged {
            return;
        }
        self.set(cx, move |n| {
            if let Some(entry) = n.settings.accounts.iter_mut().find(|a| a.id == account) {
                entry.set_name(&name);
            }
        });
    }

    /// Keeps what is typed as the account's nickname (`AccountRef::set_nickname`).
    fn nickname_changed(&mut self, cx: &mut Context<Self>) {
        let Some(account) = self.nickname_for.clone() else {
            return;
        };
        let nickname = self.nickname.read(cx).text();
        let unchanged = self.owner.read(cx).settings.accounts.iter().any(|a| {
            let mut kept = a.clone();
            kept.set_nickname(&nickname);
            a.id == account && kept.nickname == a.nickname
        });
        if unchanged {
            return;
        }
        self.set(cx, move |n| {
            if let Some(entry) = n.settings.accounts.iter_mut().find(|a| a.id == account) {
                entry.set_nickname(&nickname);
            }
        });
    }

    /// The Name field holds the account's nickname, its address as the placeholder.
    fn sync_nickname(&mut self, account: &crate::settings::AccountRef, cx: &mut Context<Self>) {
        if self.nickname_for.as_deref() == Some(account.id.as_str()) {
            return;
        }
        // Set before the text, so the change it makes is kept for this account.
        self.nickname_for = Some(account.id.clone());
        let (nickname, email) = (account.nickname.clone(), account.email.clone());
        self.nickname.update(cx, |input, cx| {
            input.set_placeholder(&email, cx);
            input.set(nickname, usize::MAX, cx);
        });
    }

    /// Accounts › an account (its pencil): what it is called in the sidebar, its colour,
    /// and signing in again (or, for its own servers, changing them).
    fn account_page(
        &mut self,
        t: &Theme,
        account: crate::settings::AccountRef,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        self.sync_nickname(&account, cx);
        let focus = self.nickname.read(cx).focus_handle(cx);
        let name_row = row(
            t,
            &t!("settings-account-nickname"),
            &t!("settings-account-nickname-detail"),
            div()
                .relative()
                .flex()
                .items_center()
                .w(dp(220.))
                .min_w(dp(0.))
                .flex_shrink(1.)
                .h(dp(34.))
                .px(dp(12.))
                .rounded(dp(9.))
                .bg(t.hover)
                .border_1()
                .border_color(t.border)
                .child(div().w_full().child(self.nickname.clone()))
                .child(self.stops.reveal_for(&focus)),
        );
        let swatches = {
            let id = account.id.clone();
            crate::ui::color_swatches(t, "account-color", account.color.as_deref(), |color| {
                let id = id.clone();
                Box::new(cx.listener(move |this, _, _, cx| {
                    let id = id.clone();
                    this.set(cx, move |n| {
                        if let Some(entry) = n.settings.accounts.iter_mut().find(|a| a.id == id) {
                            entry.set_color(color);
                        }
                    });
                    cx.notify();
                }))
            })
        };
        let color_row = stacked_row(
            t,
            &t!("settings-account-color"),
            &t!("settings-account-color-detail"),
            swatches,
        );
        // Signing in again: the provider's sign-in, its servers and password, or a token.
        let (provider, provider_name) = provider_of(&account);
        let microsoft = provider == Provider::Microsoft && account.oauth.is_some();
        let (label, detail) = match (&account.jmap, &account.servers) {
            (Some(server), _) if server.is_fastmail() => (
                t!("settings-account-new-token"),
                t!("settings-account-token-detail"),
            ),
            (Some(_), _) => (
                t!("settings-account-sign-in-again"),
                t!("settings-account-password-detail"),
            ),
            (None, Some(servers)) if !microsoft => (
                t!("settings-account-change-servers"),
                t!(
                    "settings-account-servers-detail",
                    incoming = servers.imap.host.as_str(),
                    outgoing = servers.smtp.host.as_str()
                ),
            ),
            (None, Some(_)) => (
                t!("settings-account-sign-in-again"),
                t!("settings-account-sign-in-microsoft"),
            ),
            (None, None) => (
                t!("settings-account-sign-in-again"),
                t!("settings-account-sign-in-google"),
            ),
        };
        // "Continues in your browser", once it does.
        let hint = self
            .owner
            .read(cx)
            .account_hint
            .as_ref()
            .filter(|(id, _)| *id == account.id)
            .map(|(_, hint)| hint.clone());
        let detail = match hint {
            Some(hint) => format!("{detail} {hint}"),
            None => detail.to_string(),
        };
        let id = account.id.clone();
        let sign_in_row = row(
            t,
            &format!("{} · {}", account.email, provider_name),
            &detail,
            button(t, ButtonKind::Secondary, &label, None)
                .id("account-sign-in-again")
                .stop(self.stops.get("account-sign-in-again", cx), t)
                .on_click(cx.listener(move |this, _, _, cx| {
                    let id = id.clone();
                    this.owner.update(cx, |n, cx| n.sign_in_again(id, cx));
                    cx.notify();
                })),
        );
        // A password IMAP account: Check for JMAP, and Switch to JMAP once found.
        let mut sign_in = vec![sign_in_row];
        sign_in.extend(self.jmap_row(t, &account, cx));
        let mut out = vec![
            group(t, None, vec![name_row, color_row]),
            group(t, Some(&t!("settings-account-sign-in")), sign_in),
        ];
        out.extend(self.account_storage(t, &account.id, cx));
        out
    }

    /// Keep mail on this Mac for: the choices right under its name (and `detail`), how far
    /// the mail is (`hint`, and `bar` while messages download) under them. For every
    /// account (`account` `None`, Privacy) or one (its page).
    #[allow(clippy::too_many_arguments)]
    fn keep_mail_row(
        &mut self,
        t: &Theme,
        id: &'static str,
        account: Option<String>,
        keep: nimbra_core::mailstore::Window,
        detail: &str,
        hint: &str,
        bar: Option<(f32, f32)>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        use nimbra_core::mailstore::Window;
        const WINDOWS: [Window; 6] = Window::ALL;
        let keep_options = [
            t!("settings-keep-months", n = 3),
            t!("settings-keep-months", n = 6),
            t!("settings-keep-years", n = 1),
            t!("settings-keep-years", n = 2),
            t!("settings-keep-years", n = 5),
            t!("settings-keep-everything"),
        ];
        let choice = self.choice_with(
            t,
            id,
            "",
            &keep_options.iter().map(|o| o.as_ref()).collect::<Vec<_>>(),
            WINDOWS.iter().position(|w| *w == keep).unwrap_or(2),
            cx,
            move |this, i, cx| {
                let account = account.clone();
                this.owner.update(cx, |n, cx| {
                    n.set_keep_mail(account.as_deref(), WINDOWS[i], cx)
                });
            },
        );
        div()
            .flex()
            .flex_col()
            .items_start()
            .gap(dp(10.))
            .px(dp(16.))
            .py(dp(12.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(dp(2.))
                    .child(
                        div()
                            .font_weight(FontWeight::MEDIUM)
                            .child(t!("settings-keep-mail").to_string()),
                    )
                    .when(!detail.is_empty(), |d| {
                        d.child(meta(detail.to_string(), t.text3))
                    }),
            )
            .child(choice)
            .when(!hint.is_empty() || bar.is_some(), |d| {
                d.child(kept_status(t, hint, bar))
            })
            .into_any_element()
    }

    /// An account's page › Storage: how long its mail is kept here and how far, its mail
    /// on this device against the drive (once measured), and Clear for it alone.
    fn account_storage(
        &mut self,
        t: &Theme,
        account: &str,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let usage = self.usage(cx)?;
        let keep_row = {
            let owner = self.owner.read(cx);
            let keep = owner.settings.keep_mail_of(account);
            let (hint, bar) = owner.kept_hint(account);
            let id = Some(account.to_string());
            self.keep_mail_row(t, "keep-mail-account", id, keep, "", &hint, bar, cx)
        };
        let mine = usage.of(account).copied().unwrap_or_default();
        let size = crate::storage::size(mine.bytes);
        let detail = match mine.kept {
            Some(kept) if kept.threads > 0 => {
                let date = kept
                    .oldest_ms
                    .map(|ms| crate::when::millis(ms, crate::when::MONTH_YEAR))
                    .unwrap_or_default();
                if date.is_empty() {
                    messages(kept.messages)
                } else {
                    t!(
                        "settings-account-storage-detail",
                        messages = messages(kept.messages),
                        date = date
                    )
                    .to_string()
                }
            }
            Some(_) => t!("settings-account-storage-nothing").to_string(),
            None => String::new(),
        };
        let here = t!("settings-account-storage-here");
        let used_row = match usage.drive {
            Some(drive) => {
                let others = usage.bytes().saturating_sub(mine.bytes);
                storage_row(
                    t,
                    &here,
                    &detail,
                    &size,
                    storage_parts(
                        t,
                        (
                            mine.bytes,
                            t!("settings-storage-this-account", size = size.as_str()).to_string(),
                        ),
                        (usage.accounts.len() > 1).then(|| {
                            (
                                others,
                                t!(
                                    "settings-storage-other-accounts",
                                    size = crate::storage::size(others)
                                )
                                .to_string(),
                            )
                        }),
                        drive,
                    ),
                )
            }
            None => row(
                t,
                &here,
                &detail,
                div().font_weight(FontWeight::MEDIUM).child(size.clone()),
            ),
        };
        let armed = self.is_armed("clear-account");
        let id = account.to_string();
        let clear_row = row(
            t,
            &t!("settings-account-clear"),
            &t!("settings-account-clear-detail", size = size.as_str()),
            button(
                t,
                ButtonKind::Secondary,
                &if armed {
                    t!("settings-clear-armed")
                } else {
                    t!("settings-clear-button")
                },
                None,
            )
            .id("clear-account")
            .stop(self.stops.get("clear-account", cx), t)
            .press_soft()
            .when(armed, |d| d.text_color(t.rose))
            .on_click(cx.listener(move |this, _, _, cx| {
                if this.arm("clear-account", cx) {
                    let id = id.clone();
                    this.owner.update(cx, |n, cx| n.clear_account_mail(id, cx));
                    this.forget_usage();
                }
            })),
        );
        Some(group(
            t,
            Some(&t!("settings-account-storage")),
            vec![keep_row, used_row, clear_row],
        ))
    }

    /// The name field holds the shown account's name.
    fn sync_own_name(&mut self, account: &crate::settings::AccountRef, cx: &mut Context<Self>) {
        if self.own_name_for.as_deref() == Some(account.id.as_str()) {
            return;
        }
        // Set before the text, so the change it makes is kept for this account.
        self.own_name_for = Some(account.id.clone());
        let name = account.name.clone();
        self.own_name
            .update(cx, |input, cx| input.set(name, usize::MAX, cx));
    }

    /// Composing › Addresses: the account, its aliases (Remove for those typed, "From
    /// Gmail" for Gmail's), and a row to add one; with the caption under the card. A Gmail
    /// account lists what Gmail has and points to Gmail's settings to add one instead.
    fn addresses(&mut self, t: &Theme, cx: &mut Context<Self>) -> (Vec<AnyElement>, SharedString) {
        let Some(account) = self.alias_account(cx) else {
            return (
                vec![row(
                    t,
                    &t!("settings-no-account"),
                    &t!("settings-addresses-no-account"),
                    div(),
                )],
                SharedString::default(),
            );
        };
        // Gmail's own API lists the addresses; IMAP and Microsoft have them typed in, and a
        // JMAP server lists its identities, with others typed in too.
        let kind = account.kind();
        let gmail = kind == AccountKind::Gmail;
        let jmap = kind == AccountKind::Jmap;
        let server_name = provider_of(&account).1;
        let placeholder = alias_placeholder(&account.email);
        if self.alias_placeholder_for.as_deref() != Some(placeholder.as_str()) {
            self.alias_address
                .update(cx, |input, cx| input.set_placeholder(&placeholder, cx));
            self.alias_placeholder_for = Some(placeholder);
        }
        let n = self.owner.read(cx);
        let several = n.settings.accounts.len() >= 2;
        let photo = n.photos.get(&account.id).cloned();
        let field = self.account_field(
            t,
            AccountPick::Addresses,
            &account.email,
            photo.as_ref(),
            several,
            cx,
        );
        let mut rows = vec![row(
            t,
            &t!("settings-addresses-account"),
            &if gmail {
                t!("settings-addresses-account-gmail")
            } else if jmap {
                t!("settings-addresses-account-jmap")
            } else {
                t!("settings-addresses-account-other")
            },
            field,
        )];
        // The name on mail from the account's own address. Gmail sets its own (Send mail
        // as), so it has none here.
        if !gmail {
            self.sync_own_name(&account, cx);
            let focus = self.own_name.read(cx).focus_handle(cx);
            rows.push(row(
                t,
                &t!("settings-addresses-name"),
                &t!("settings-addresses-name-detail"),
                div()
                    .relative()
                    .flex()
                    .items_center()
                    .w(dp(220.))
                    .min_w(dp(0.))
                    .flex_shrink(1.)
                    .h(dp(34.))
                    .px(dp(12.))
                    .rounded(dp(9.))
                    .bg(t.hover)
                    .border_1()
                    .border_color(t.border)
                    .child(div().w_full().child(self.own_name.clone()))
                    .child(self.stops.reveal_for(&focus)),
            ));
        }
        // Gmail's reply-to address for the account's own address.
        if !account.own.reply_to.is_empty() {
            rows.push(row(
                t,
                &account.email,
                &t!(
                    "settings-addresses-reply-to",
                    address = &account.own.reply_to
                ),
                pill(t, &t!("settings-addresses-from-gmail"), t.violet),
            ));
        }
        for (i, alias) in account.aliases.iter().enumerate() {
            // What Gmail says of it: where replies go, whether new mail starts from it, and
            // when its mail may fail DMARC (`AccountRef::sent_unaligned`).
            let unaligned = account.sent_unaligned(alias);
            let label = div()
                .flex()
                .flex_col()
                .gap(dp(2.))
                .child(
                    div()
                        .font_weight(FontWeight::MEDIUM)
                        .truncate()
                        .child(alias.address.clone()),
                )
                .when(!alias.name.is_empty(), |d| {
                    d.child(meta(alias.name.clone(), t.text3))
                })
                .when(!alias.reply_to.is_empty(), |d| {
                    d.child(meta(
                        t!("settings-addresses-reply-to", address = &alias.reply_to),
                        t.text3,
                    ))
                })
                .when(alias.gmail_default, |d| {
                    d.child(meta(t!("settings-addresses-gmail-default"), t.text3))
                })
                .into_any_element();
            let control = match alias.source {
                // Listed by Gmail. Its pill says how its mail goes when Gmail hands it to
                // another SMTP server; sent by Gmail itself, it is just "From Gmail".
                crate::settings::AliasSource::Gmail => {
                    if alias.relay.is_empty() {
                        pill(
                            t,
                            &t!("settings-addresses-from-gmail"),
                            if unaligned { t.amber } else { t.violet },
                        )
                        .into_any_element()
                    } else {
                        pill(
                            t,
                            &t!("settings-addresses-via", server = &alias.relay),
                            t.violet,
                        )
                        .max_w(dp(220.))
                        .overflow_hidden()
                        .into_any_element()
                    }
                }
                crate::settings::AliasSource::Jmap => pill(
                    t,
                    &t!("settings-addresses-from-server", server = &server_name),
                    t.violet,
                )
                .into_any_element(),
                crate::settings::AliasSource::Typed => {
                    let (id, address) = (account.id.clone(), alias.address.clone());
                    icon_button(t, "trash")
                        .id(("alias-remove", i))
                        .stop(self.stops.get(("alias-remove", i), cx), t)
                        .press(t)
                        .tooltip(tip(t.dark, t!("settings-addresses-remove"), ""))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.remove_alias(id.clone(), address.clone(), cx)
                        }))
                        .into_any_element()
                }
            };
            let line = row_with(t, label, "", control);
            // Its mail may be treated as spam: a callout across the row, under it.
            rows.push(if unaligned {
                div()
                    .flex()
                    .flex_col()
                    .child(line)
                    .child(div().px(dp(16.)).pb(dp(12.)).child(crate::ui::callout(
                        t,
                        t.amber,
                        t!("settings-addresses-unaligned"),
                        None,
                    )))
                    .into_any_element()
            } else {
                line
            });
        }
        if gmail {
            rows.push(row(
                t,
                &t!("settings-addresses-add-gmail"),
                &t!("settings-addresses-add-gmail-detail"),
                button(
                    t,
                    ButtonKind::Secondary,
                    &t!("settings-addresses-open-gmail"),
                    None,
                )
                .id("alias-gmail")
                .stop(self.stops.get("alias-gmail", cx), t)
                .press_soft()
                .on_click(|_, _, cx| cx.open_url(GMAIL_SEND_AS)),
            ));
            return (rows, t!("settings-addresses-caption-gmail"));
        }
        let error = self.alias_error;
        let input = |input: &Entity<TextInput>, invalid: bool| {
            div()
                .flex()
                .items_center()
                .h(dp(34.))
                .px(dp(12.))
                .rounded(dp(9.))
                .bg(t.hover)
                .border_1()
                .border_color(if invalid {
                    t.rose.opacity(0.4)
                } else {
                    t.border
                })
                .child(div().w_full().child(input.clone()))
        };
        let address_focus = self.alias_address.read(cx).focus_handle(cx);
        let name_focus = self.alias_name.read(cx).focus_handle(cx);
        rows.push(
            div()
                .flex()
                .flex_col()
                .gap(dp(8.))
                .px(dp(16.))
                .py(dp(14.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(dp(8.))
                        .child(
                            input(&self.alias_address, error.is_some())
                                .flex_1()
                                .min_w(dp(0.))
                                .relative()
                                .child(self.stops.reveal_for(&address_focus)),
                        )
                        .child(
                            input(&self.alias_name, false)
                                .flex_none()
                                .w(dp(150.))
                                .relative()
                                .child(self.stops.reveal_for(&name_focus)),
                        )
                        .child(
                            button(
                                t,
                                ButtonKind::Secondary,
                                &t!("settings-addresses-add"),
                                None,
                            )
                            .id("alias-add")
                            .stop(self.stops.get("alias-add", cx), t)
                            .h(dp(34.))
                            .press_soft()
                            .on_click(cx.listener(|this, _, _, cx| this.add_alias(cx))),
                        ),
                )
                .children(error.map(|refused| meta(alias_refused(refused), t.rose)))
                .into_any_element(),
        );
        (
            rows,
            if jmap {
                t!("settings-addresses-caption-jmap")
            } else {
                t!("settings-addresses-caption-other")
            },
        )
    }

    // ------------------------------------------------------------ signatures

    /// The account whose signatures are shown: the one picked, or the default account.
    fn sig_account(&self, cx: &App) -> Option<(String, String)> {
        let n = self.owner.read(cx);
        let accounts = n.signature_accounts();
        let wanted = self
            .sig_account
            .clone()
            .or_else(|| n.settings.default_account().map(str::to_string));
        accounts
            .iter()
            .find(|(id, _)| Some(id) == wanted.as_ref())
            .or(accounts.first())
            .cloned()
    }

    /// The chip shown as picked: the one clicked, or the account's default.
    fn sig_pick(&self, account: &str, cx: &App) -> SigPick {
        let settings = &self.owner.read(cx).settings;
        match &self.sig_pick {
            Some(SigPick::Signature(id))
                if settings
                    .signature(id)
                    .is_some_and(|s| s.shared || s.account == account) =>
            {
                SigPick::Signature(id.clone())
            }
            Some(SigPick::Nothing) => SigPick::Nothing,
            _ => match settings.default_signature(account) {
                Some(s) => SigPick::Signature(s.id.clone()),
                None => match settings.signatures_of(account).next() {
                    // "No signature" is the default, but there are signatures to edit.
                    Some(_) if settings.default_signature.contains_key(account) => SigPick::Nothing,
                    Some(s) => SigPick::Signature(s.id.clone()),
                    None => SigPick::Nothing,
                },
            },
        }
    }

    /// The signature being edited, if a signature (not "No signature") is picked.
    fn sig_editing(&self, cx: &App) -> Option<crate::settings::Signature> {
        let (account, _) = self.sig_account(cx)?;
        match self.sig_pick(&account, cx) {
            SigPick::Signature(id) => self.owner.read(cx).settings.signature(&id).cloned(),
            SigPick::Nothing => None,
        }
    }

    fn pick_signature(&mut self, pick: SigPick, cx: &mut Context<Self>) {
        self.sig_pick = Some(pick);
        self.sig_source = None;
        cx.notify();
    }

    fn pick_account(&mut self, id: String, cx: &mut Context<Self>) {
        self.sig_account = Some(id);
        self.sig_pick = None;
        self.sig_source = None;
        cx.notify();
    }

    /// Changes one signature and saves it.
    fn change_signature(
        &mut self,
        id: &str,
        cx: &mut Context<Self>,
        change: impl FnOnce(&mut crate::settings::Signature),
    ) {
        self.owner.update(cx, |n, cx| {
            if let Some(signature) = n.settings.signatures.iter_mut().find(|s| s.id == id) {
                let before = signature.clone();
                change(signature);
                if *signature != before {
                    n.save_settings(cx);
                }
            }
        });
        cx.notify();
    }

    fn new_signature(&mut self, cx: &mut Context<Self>) {
        let Some((account, _)) = self.sig_account(cx) else {
            return;
        };
        let added = self.owner.update(cx, |n, cx| {
            let id = n.settings.add_signature(&account);
            if id.is_some() {
                n.save_settings(cx);
            }
            id
        });
        match added {
            Some(id) => {
                self.sig_mode = SigMode::Text;
                self.pick_signature(SigPick::Signature(id), cx);
                // Named first: the name field takes the keyboard.
                self.pending_focus = Some(self.sig_name.read(cx).focus_handle(cx));
            }
            None => self.owner.update(cx, |n, cx| {
                n.notice = Some(t!(
                    "settings-signature-limit",
                    n = crate::settings::SIGNATURES_PER_ACCOUNT
                ));
                cx.notify();
            }),
        }
    }

    fn make_default_signature(&mut self, id: Option<String>, cx: &mut Context<Self>) {
        let Some((account, _)) = self.sig_account(cx) else {
            return;
        };
        self.set(cx, move |n| {
            n.settings.set_default_signature(&account, id.as_deref())
        });
    }

    fn confirm_delete_signature(&mut self, cx: &mut Context<Self>) {
        if let Some((id, _)) = self.confirm_delete.take() {
            self.set(cx, |n| n.settings.delete_signature(&id));
            self.sig_pick = None;
            self.sig_source = None;
        }
        self.dialog_closed();
        cx.notify();
    }

    fn cancel_delete_signature(&mut self, cx: &mut Context<Self>) {
        self.confirm_delete = None;
        self.dialog_closed();
        cx.notify();
    }

    fn name_changed(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.sig_name_for.clone() else {
            return;
        };
        let name = crate::signature::clean_name(&self.sig_name.read(cx).text());
        self.change_signature(&id, cx, |s| s.name = name);
    }

    /// The name field holds the picked signature's name.
    fn sync_name(&mut self, editing: Option<&crate::settings::Signature>, cx: &mut Context<Self>) {
        let id = editing.map(|s| s.id.clone());
        if self.sig_name_for == id {
            return;
        }
        self.sig_name_for = id;
        let name = editing.map(|s| s.name.clone()).unwrap_or_default();
        self.sig_name
            .update(cx, |input, cx| input.set(name, usize::MAX, cx));
    }

    /// An account's photo and address in a field; with several accounts, a click opens the
    /// list to pick another (for `pick`).
    fn account_field(
        &self,
        t: &Theme,
        pick: AccountPick,
        email: &str,
        photo: Option<&std::sync::Arc<gpui::Image>>,
        several: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let face = super::menus::account_face(email, photo, 24.);
        let anchor = match pick {
            AccountPick::Signatures => self.sig_anchor.clone(),
            AccountPick::SendFrom => self.send_anchor.clone(),
            AccountPick::Addresses => self.alias_anchor.clone(),
        };
        let field_id = match pick {
            AccountPick::Signatures => "signature-account",
            AccountPick::SendFrom => "send-from-account",
            AccountPick::Addresses => "addresses-account",
        };
        div()
            .id(field_id)
            .when(several, |d| d.stop(self.stops.get(field_id, cx), t))
            .relative()
            .flex()
            .items_center()
            .gap(dp(10.))
            // As wide as the address, up to a limit (a longer one ends in "…").
            .max_w(dp(320.))
            .h(dp(36.))
            .pl(dp(6.))
            .pr(dp(10.))
            .rounded(dp(9.))
            .bg(t.hover)
            .border_1()
            .border_color(t.border)
            .child(face)
            .child(
                div()
                    .flex_initial()
                    .min_w(dp(0.))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .child(email.to_string()),
            )
            .when(several, |d| {
                d.cursor_pointer()
                    .hover(|s| s.border_color(t.border_strong))
                    .press(t)
                    .child(icon("down", 14., t.text2))
                    .child(
                        gpui::canvas(
                            move |bounds, _, _| {
                                anchor.set((
                                    from_screen(bounds.origin.x),
                                    from_screen(bounds.origin.y + bounds.size.height),
                                    from_screen(bounds.size.width),
                                ));
                            },
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .inset_0(),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.toggle_account_picker(pick, window, cx)
                    }))
            })
    }

    /// Account, chips, the picked signature's name and actions, and its editor.
    fn signatures(&mut self, t: &Theme, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let Some((account, email)) = self.sig_account(cx) else {
            return vec![row(
                t,
                &t!("settings-no-account"),
                &t!("settings-signatures-no-account"),
                div(),
            )];
        };
        let pick = self.sig_pick(&account, cx);
        let editing = self.sig_editing(cx);
        self.sync_name(editing.as_ref(), cx);
        let n = self.owner.read(cx);
        let several = n.signature_accounts().len() >= 2;
        let photo = n.photos.get(&account).cloned();
        let list: Vec<(String, String, bool)> = n
            .settings
            .signatures_of(&account)
            .map(|s| (s.id.clone(), s.name.clone(), s.shared))
            .collect();
        let default_id = n.settings.default_signature(&account).map(|s| s.id.clone());
        let hover = t.hover;

        // The account: its photo and address, and with several a list to pick another.
        let field = self.account_field(
            t,
            AccountPick::Signatures,
            &email,
            photo.as_ref(),
            several,
            cx,
        );
        let account_row = row(
            t,
            &t!("settings-addresses-account"),
            &if several {
                t!("settings-signatures-account")
            } else {
                SharedString::default()
            },
            field,
        );

        // The chips: "No signature", each signature (the default marked), and New.
        let chip = |id: SharedString, label: String, on: bool, default: bool, shared: bool| {
            div()
                .id(id)
                .flex()
                .flex_none()
                .items_center()
                .gap(dp(6.))
                .h(dp(28.))
                .px(dp(11.))
                .rounded_full()
                .border_1()
                .cursor_pointer()
                .text_size(dp(12.5))
                .font_weight(FontWeight::MEDIUM)
                .when(on, |d| {
                    d.bg(t.selected)
                        .border_color(t.violet.opacity(0.55))
                        .text_color(t.text)
                })
                .when(!on, |d| {
                    d.bg(t.hover)
                        .border_color(t.border)
                        .text_color(t.text2)
                        .hover(move |s| s.bg(hover).text_color(t.text))
                })
                .press(t)
                .when(default, |d| {
                    d.child(div().size(dp(6.)).rounded_full().bg(t.violet))
                })
                // Shared with every account.
                .when(shared, |d| {
                    d.child(icon("users", 12., if on { t.text } else { t.text3 }))
                })
                .child(label)
                .when(default, |d| {
                    d.child(meta(t!("settings-signature-default"), t.text3))
                })
        };
        let none_is_default = default_id.is_none();
        // New signature first, in the accent: a frame and a soft fill of it.
        let violet = t.violet;
        let mut chips: Vec<AnyElement> = vec![
            div()
                .id("sig-new")
                .stop(self.stops.get("sig-new", cx).pill(), t)
                .flex()
                .flex_none()
                .items_center()
                .h(dp(28.))
                .px(dp(11.))
                .rounded_full()
                .border_1()
                .border_color(violet.opacity(0.55))
                .bg(violet.opacity(0.12))
                .cursor_pointer()
                .text_size(dp(12.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(violet)
                .hover(move |s| s.bg(violet.opacity(0.2)).border_color(violet.opacity(0.75)))
                .press_soft()
                .child(t!("settings-signature-new"))
                .on_click(cx.listener(|this, _, _, cx| {
                    if !this.sig_dragged {
                        this.new_signature(cx)
                    }
                }))
                .into_any_element(),
            chip(
                "sig-none".into(),
                t!("settings-signature-none").to_string(),
                pick == SigPick::Nothing,
                none_is_default,
                false,
            )
            .stop(self.stops.get("sig-none", cx).pill(), t)
            .on_click(cx.listener(|this, _, _, cx| {
                if !this.sig_dragged {
                    this.pick_signature(SigPick::Nothing, cx)
                }
            }))
            .into_any_element(),
        ];
        for (id, name, shared) in &list {
            let on = pick == SigPick::Signature(id.clone());
            let default = default_id.as_ref() == Some(id);
            let picked = id.clone();
            chips.push(
                chip(
                    format!("sig-{id}").into(),
                    signature_name(name).to_string(),
                    on,
                    default,
                    *shared,
                )
                .stop(
                    self.stops
                        .get(SharedString::from(format!("sig-{id}")), cx)
                        .pill(),
                    t,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    if !this.sig_dragged {
                        this.pick_signature(SigPick::Signature(picked.clone()), cx)
                    }
                }))
                .into_any_element(),
            );
        }
        // One line, scrolled sideways; the chips fade out under an edge that has more past
        // it (in the card's colour), as the search panel's accounts do.
        let scroll = &self.sig_chips_scroll;
        let offset = from_screen(-scroll.offset().x);
        let max = from_screen(scroll.max_offset().x);
        let edge = |left: bool| {
            let clear = Hsla { a: 0., ..t.raised };
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .w(dp(40.))
                .when(left, |d| d.left_0().bg(gradient(90., t.raised, clear)))
                .when(!left, |d| d.right_0().bg(gradient(270., t.raised, clear)))
        };
        let chips_row = div()
            .relative()
            .child(
                div()
                    .id("sig-chips")
                    .flex()
                    .items_center()
                    .gap(dp(8.))
                    .px(dp(16.))
                    .py(dp(12.))
                    .overflow_x_scroll()
                    .track_scroll(scroll)
                    // Click and drag scrolls it too (a mouse has no sideways wheel).
                    .when(self.sig_drag.as_ref().is_some_and(|d| d.moved), |d| {
                        d.cursor(gpui::CursorStyle::ClosedHand)
                    })
                    .on_mouse_down(
                        gpui::MouseButton::Left,
                        cx.listener(|this, event: &gpui::MouseDownEvent, _, _| {
                            this.sig_dragged = false;
                            this.sig_drag = Some(crate::drag_scroll::DragScroll::start(
                                event.position.x,
                                &this.sig_chips_scroll,
                            ));
                        }),
                    )
                    .on_mouse_move(cx.listener(|this, event: &gpui::MouseMoveEvent, _, cx| {
                        if event.pressed_button != Some(gpui::MouseButton::Left) {
                            this.sig_drag = None;
                            return;
                        }
                        let handle = this.sig_chips_scroll.clone();
                        if let Some(drag) = &mut this.sig_drag {
                            let moved = drag.follow(event.position.x, &handle);
                            this.sig_dragged |= drag.moved;
                            if moved || drag.moved {
                                cx.notify();
                            }
                        }
                    }))
                    .on_mouse_up(
                        gpui::MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            this.sig_drag = None;
                            cx.notify();
                        }),
                    )
                    .on_mouse_up_out(
                        gpui::MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            this.sig_drag = None;
                            cx.notify();
                        }),
                    )
                    .on_scroll(cx.listener(|_, event: &gpui::ScrollEvent, window, cx| {
                        // A sideways swipe is the row's alone: the row has scrolled by now
                        // (GPUI runs its own scrolling first), and the page under it must not
                        // take the swipe's small vertical part and bob up and down.
                        let delta = event.delta.pixel_delta(window.line_height());
                        if delta.x.abs() > delta.y.abs() {
                            cx.stop_propagation();
                        }
                        cx.notify();
                    }))
                    .children(chips),
            )
            .when(offset > 0.5, |d| d.child(edge(true)))
            .when(max - offset > 0.5, |d| d.child(edge(false)))
            .into_any_element();

        let mut rows = vec![account_row, chips_row];
        match &editing {
            None => {
                let detail = if list.is_empty() {
                    t!("settings-signature-none-detail-empty")
                } else {
                    t!("settings-signature-none-detail")
                };
                let control = if none_is_default {
                    pill(t, &t!("settings-signature-default"), t.violet).into_any_element()
                } else {
                    button(
                        t,
                        ButtonKind::Secondary,
                        &t!("settings-signature-make-default"),
                        None,
                    )
                    .id("sig-none-default")
                    .stop(self.stops.get("sig-none-default", cx), t)
                    .press_soft()
                    .on_click(cx.listener(|this, _, _, cx| this.make_default_signature(None, cx)))
                    .into_any_element()
                };
                rows.push(row(t, &t!("settings-signature-none"), &detail, control));
            }
            Some(signature) => {
                rows.push(self.signature_header(t, cx));
                // With several accounts: one signature for all of them.
                if several {
                    let (id, shared, from) =
                        (signature.id.clone(), signature.shared, account.clone());
                    rows.push(self.toggle(
                        t,
                        "sig-shared",
                        &t!("settings-signature-shared"),
                        &t!("settings-signature-shared-detail"),
                        shared,
                        cx,
                        move |n| n.settings.set_signature_shared(&id, !shared, &from),
                    ));
                }
                rows.push(self.signature_editor(t, signature, default_id.as_ref(), cx));
            }
        }
        rows
    }

    /// The picked signature's name: a small label, the field under it, full width.
    fn signature_header(&mut self, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        div()
            .flex()
            .flex_col()
            .gap(dp(8.))
            .px(dp(16.))
            .py(dp(12.))
            .child(div().pl(dp(4.)).child(overline(
                crate::i18n::upper(&t!("settings-signature-name")),
                t.text3,
            )))
            .child(
                // The size of every text field (Add account's).
                div()
                    .flex()
                    .items_center()
                    .h(dp(40.))
                    .px(dp(12.))
                    .rounded(dp(10.))
                    .bg(t.hover)
                    .border_1()
                    .border_color(t.border)
                    .text_size(dp(14.))
                    .child(div().w_full().child(self.sig_name.clone()))
                    .relative()
                    .child(
                        self.stops
                            .reveal_for(&self.sig_name.read(cx).focus_handle(cx)),
                    ),
            )
            .into_any_element()
    }

    /// Make default (or the Default badge) and Delete, for the picked signature.
    fn signature_actions(
        &self,
        t: &Theme,
        signature: &crate::settings::Signature,
        default_id: Option<&String>,
        cx: &mut Context<Self>,
    ) -> Div {
        let is_default = default_id == Some(&signature.id);
        let id = signature.id.clone();
        let delete = (signature.id.clone(), signature.name.clone());
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(dp(8.))
            .child(if is_default {
                pill(t, &t!("settings-signature-default"), t.violet).into_any_element()
            } else {
                button(
                    t,
                    ButtonKind::Secondary,
                    &t!("settings-signature-make-default"),
                    None,
                )
                .id("sig-default")
                .stop(self.stops.get("sig-default", cx), t)
                .press_soft()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.make_default_signature(Some(id.clone()), cx)
                }))
                .into_any_element()
            })
            .child(
                div()
                    .id("sig-delete")
                    .stop(self.stops.get("sig-delete", cx), t)
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .size(dp(32.))
                    .rounded(dp(8.))
                    .border_1()
                    .border_color(t.border)
                    .cursor_pointer()
                    .hover({
                        let rose = t.rose;
                        move |s| s.bg(rose.opacity(0.1)).border_color(rose.opacity(0.35))
                    })
                    .press_soft()
                    .tooltip(tip(t.dark, t!("settings-signature-delete"), ""))
                    .child(icon("trash", 15., t.rose))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.confirm_delete = Some(delete.clone());
                        this.dialog_return = Some(this.stops.handle("sig-delete", cx));
                        this.pending_focus = Some(this.dialog_focus.clone());
                        cx.notify();
                    })),
            )
    }

    /// Text · HTML · Preview, and the signature in that form.
    fn signature_editor(
        &mut self,
        t: &Theme,
        signature: &crate::settings::Signature,
        default_id: Option<&String>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let actions = self.signature_actions(t, signature, default_id, cx);
        let mode = self.sig_mode;
        let modes = [
            t!("settings-signature-text"),
            t!("settings-signature-html"),
            t!("settings-signature-preview"),
        ];
        let switch = self.choice_with(
            t,
            "sig-mode",
            "",
            &modes.iter().map(|m| m.as_ref()).collect::<Vec<_>>(),
            match mode {
                SigMode::Text => 0,
                SigMode::Html => 1,
                SigMode::Preview => 2,
            },
            cx,
            |this, i, cx| {
                this.sig_mode = [SigMode::Text, SigMode::Html, SigMode::Preview][i];
                this.sig_source = None;
                cx.notify();
            },
        );
        let hint = match mode {
            SigMode::Text => t!("settings-signature-text-hint"),
            SigMode::Html => t!("settings-signature-html-hint"),
            SigMode::Preview => t!("settings-signature-preview-hint"),
        };
        // In Preview, pictures not downloaded yet are fetched, and the Preview redrawn once
        // they arrive.
        let sources = crate::signature::image_sources(&signature.html);
        if mode == SigMode::Preview {
            let this = cx.entity().downgrade();
            crate::signature_images::ensure(sources.clone(), cx, move |cx| {
                this.update(cx, |this, cx| {
                    // Shown again, with the pictures that came.
                    this.sig_loaded = None;
                    cx.notify();
                })
                .ok();
            });
        }
        let refresh = (mode == SigMode::Preview && !sources.is_empty()).then(|| {
            button(
                t,
                ButtonKind::Ghost,
                &t!("settings-signature-refresh-images"),
                None,
            )
            .id("sig-refresh-images")
            .stop(self.stops.get("sig-refresh-images", cx), t)
            .press_soft()
            .on_click(cx.listener(move |_, _, _, cx| {
                crate::signature_images::forget(&sources);
                cx.notify();
            }))
        });
        let fits = crate::signature::fits_text_editor(&signature.html);
        let in_view = self.preview_in_view(&signature.html);
        let body = match mode {
            // The editor is a native web view: this element only reserves its space and
            // tells it where that space is each frame (see `sync_signature_editor`). The
            // Preview is drawn there too, as the message shows the signature and as it is
            // sent.
            SigMode::Text | SigMode::Html | SigMode::Preview
                if mode == SigMode::Html || (mode == SigMode::Text && fits) || in_view =>
            {
                let editor = self.sig_editor.clone();
                let field = div()
                    .id("sig-editor")
                    .key_context("Editor")
                    .track_focus(&self.sig_editor_focus)
                    .relative()
                    .child(self.stops.reveal_for(&self.sig_editor_focus))
                    .h(dp(SIG_EDITOR_HEIGHT))
                    .child(
                        gpui::canvas(
                            move |bounds, window, _| {
                                if let Some(editor) = &editor {
                                    editor.set_scale(window.scale_factor());
                                    // Inset past the frame's rounded corners (radius 10:
                                    // its arc is 3 in at the diagonal), so the square
                                    // native view never covers them; the frame's own
                                    // background, the page's colour, fills the band.
                                    let inset = SIG_EDITOR_INSET;
                                    editor.set_bounds(
                                        f32::from(bounds.origin.x) + inset,
                                        f32::from(bounds.origin.y) + inset,
                                        f32::from(bounds.size.width) - 2. * inset,
                                        f32::from(bounds.size.height) - 2. * inset,
                                    );
                                }
                            },
                            |_, _, _, _| {},
                        )
                        .size_full(),
                    );
                if mode == SigMode::Text {
                    div()
                        .flex()
                        .flex_col()
                        .child(self.signature_toolbar(t, cx))
                        .child(field)
                        .into_any_element()
                } else {
                    field.into_any_element()
                }
            }
            // Kept whole: what the text editor would drop is never loaded into it.
            SigMode::Text => div()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(dp(12.))
                .h(dp(SIG_EDITOR_HEIGHT))
                .px(dp(24.))
                .text_color(t.text2)
                .child(t!("settings-signature-html-only"))
                .child(
                    button(
                        t,
                        ButtonKind::Secondary,
                        &t!("settings-signature-edit-html"),
                        None,
                    )
                    .id("sig-to-html")
                    .stop(self.stops.get("sig-to-html", cx), t)
                    .press_soft()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.sig_mode = SigMode::Html;
                        cx.notify();
                    })),
                )
                .into_any_element(),
            SigMode::Html | SigMode::Preview => self.signature_preview(t, &signature.html),
        };
        div()
            .flex()
            .flex_col()
            .gap(dp(10.))
            .px(dp(16.))
            .pt(dp(10.))
            .pb(dp(16.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(dp(12.))
                    .child(switch)
                    .child(div().flex_1())
                    .children(refresh)
                    // Make default and Delete, on the switch's line.
                    .child(actions),
            )
            .child(
                div()
                    .rounded(dp(10.))
                    .border_1()
                    .border_color(if self.sig_focused { t.violet } else { t.border })
                    .bg(t.raised)
                    .overflow_hidden()
                    .child(body),
            )
            // As far from the box as from the bottom of the group (16).
            .child(meta(hint, t.text3).mt(dp(6.)))
            .into_any_element()
    }

    /// The formatting buttons over the signature's text editor, as the composer has them:
    /// what a signature uses (bold, italic, underline, links, clearing), not lists or quotes.
    fn signature_toolbar(&self, t: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let f = self.sig_format;
        let tool = |id: usize,
                    name: &'static str,
                    label: &'static str,
                    key: &'static str,
                    command: &'static str,
                    active: bool| {
            let hover = t.hover;
            div()
                .id(("sig-format", id))
                .press(t)
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(dp(28.))
                .rounded(dp(7.))
                .cursor_pointer()
                .hover(move |s| s.bg(hover))
                .when(active, |d| d.bg(t.hover).border_1().border_color(t.border))
                .child(icon(name, 15., if active { t.text } else { t.text2 }))
                .tooltip(tip(t.dark, crate::i18n::lookup(label, None), key))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(editor) = &this.sig_editor {
                        editor.exec(command);
                    }
                    // The keys go back into the signature, where the button acted.
                    this.sig_parked = false;
                    this.pending_focus = Some(this.sig_editor_focus.clone());
                    cx.notify();
                }))
        };
        let gap = || div().w(dp(1.)).h(dp(16.)).mx(dp(4.)).bg(t.border);
        div()
            .flex()
            .items_center()
            .gap(dp(2.))
            .px(dp(8.))
            .py(dp(5.))
            .border_b_1()
            .border_color(t.border)
            .child(tool(0, "bold", "compose-format-bold", "⌘B", "bold", f[0]))
            .child(tool(
                1,
                "italic",
                "compose-format-italic",
                "⌘I",
                "italic",
                f[1],
            ))
            .child(tool(
                2,
                "underline",
                "compose-format-underline",
                "⌘U",
                "underline",
                f[2],
            ))
            .child(gap())
            .child(tool(3, "link", "compose-format-link", "⌘K", "link", false))
            .child(gap())
            .child(tool(
                4,
                "clear-format",
                "compose-format-clear",
                "",
                "removeFormat",
                false,
            ))
    }

    /// The Preview is drawn in the editor's web view, as the message shows the signature:
    /// unless that view can't be made here, or there is nothing to show (the native one
    /// says so).
    fn preview_in_view(&self, html: &str) -> bool {
        !self.sig_editor_failed && !html.trim().is_empty()
    }

    /// The signature drawn natively, as the reader draws mail (when the web view can't
    /// show it). Nothing is fetched: images are placeholders with their description.
    fn signature_preview(&self, t: &Theme, html: &str) -> AnyElement {
        let blocks = crate::rich::from_html(html);
        div()
            .id("sig-preview")
            .h(dp(SIG_EDITOR_HEIGHT))
            .overflow_y_scroll()
            .px(dp(20.))
            .py(dp(14.))
            .text_size(dp(14.))
            .line_height(dp(22.))
            .when(blocks.is_empty(), |d| {
                d.child(
                    div()
                        .text_color(t.text3)
                        .child(t!("settings-signature-empty")),
                )
            })
            .children(blocks.iter().map(|block| preview_block(t, block)))
            .into_any_element()
    }

    /// The editor is wanted for the picked signature in Text (when it fits) or HTML, while
    /// Composing is shown and no dialog covers it: (signature id, mode).
    fn sig_editor_wanted(&self, cx: &App) -> Option<(String, SigMode)> {
        if self.tab != Tab::Composing
            || self.confirm_delete.is_some()
            || self.confirm_remove.is_some()
        {
            return None;
        }
        let signature = self.sig_editing(cx)?;
        let shown = match self.sig_mode {
            SigMode::Html => true,
            SigMode::Text => crate::signature::fits_text_editor(&signature.html),
            SigMode::Preview => self.preview_in_view(&signature.html),
        };
        shown.then_some((signature.id, self.sig_mode))
    }

    /// Creates, fills, shows or hides the signature editor to match what is picked.
    fn sync_signature_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(wanted) = self.sig_editor_wanted(cx) else {
            if std::mem::take(&mut self.sig_shown)
                && let Some(editor) = &self.sig_editor
            {
                editor.set_visible(false);
                editor.blur();
            }
            return;
        };
        if self.sig_editor.is_none() && !self.sig_editor_failed {
            let (events, mut incoming) = futures::channel::mpsc::unbounded();
            match crate::editor::EditorView::new(window, events) {
                Some(view) => {
                    self.sig_editor = Some(std::rc::Rc::new(view));
                    cx.spawn(async move |this, cx| {
                        use futures::StreamExt as _;
                        while let Some(event) = incoming.next().await {
                            if this
                                .update(cx, |this, cx| this.signature_editor_event(event, cx))
                                .is_err()
                            {
                                break;
                            }
                        }
                    })
                    .detach();
                }
                None => self.sig_editor_failed = true,
            }
        }
        let Some(editor) = self.sig_editor.clone() else {
            return;
        };
        if !self.sig_editor_ready {
            return;
        }
        // Focus moved from the editor to one of the window's own fields: the web view must
        // give up the keyboard too, or typing would still go there.
        let focused = self.sig_editor_focus.is_focused(window);
        if self.sig_keys && !focused {
            editor.blur();
        }
        if !focused {
            self.sig_parked = false;
        }
        // Tab came to the editor's stop: the keys go into the page.
        if focused && !self.sig_keys && !self.sig_parked {
            editor.focus();
        }
        self.sig_keys = focused && !self.sig_parked;
        if let Some(back) = self.sig_tab.take() {
            crate::ui::set_keyboard_focus(true);
            self.stops.reveal();
            if back {
                window.focus_prev(cx);
            } else {
                window.focus_next(cx);
            }
            // The keys come back to the window now, and its frame stops showing the focus.
            editor.blur();
            self.sig_keys = false;
            self.sig_focused = false;
            cx.notify();
        }
        let dark = self.owner.read(cx).dark;
        if self.sig_editor_dark != Some(dark) {
            let t = Theme::of(dark);
            let css = |color: Hsla| {
                let c = color.to_rgb();
                format!(
                    "rgba({},{},{},{:.3})",
                    (c.r * 255.).round(),
                    (c.g * 255.).round(),
                    (c.b * 255.).round(),
                    c.a
                )
            };
            editor.theme(serde_json::json!({
                "--bg": css(t.raised),
                "--text": css(t.text),
                "--dim": css(t.text3),
                "--accent": css(t.violet),
                "--line": css(t.border_strong),
                "--shadow": css(t.shadow),
                "--max": "none",
                // 12 from the frame's edge, less the view's inset.
                "--pad": format!("{}px", 12. - SIG_EDITOR_INSET),
            }));
            editor.placeholder(&t!("settings-signature-placeholder"));
            self.sig_editor_dark = Some(dark);
        }
        if self.sig_loaded.as_ref() != Some(&wanted) {
            let html = self
                .owner
                .read(cx)
                .settings
                .signature(&wanted.0)
                .map(|s| s.html.clone())
                .unwrap_or_default();
            self.sig_session += 1;
            match wanted.1 {
                SigMode::Html => {
                    let text = match &self.sig_source {
                        Some((id, text)) if *id == wanted.0 => text.clone(),
                        _ => crate::signature::source_lines(&html),
                    };
                    editor.source(self.sig_session, &text);
                }
                SigMode::Preview => editor.preview(&crate::signature::for_display(&html)),
                SigMode::Text => editor.load(self.sig_session, &html, "", false),
            }
            self.sig_loaded = Some(wanted);
        }
        editor.set_opaque(self.sig_painted);
        if !self.sig_shown {
            editor.set_visible(true);
            self.sig_shown = true;
        }
    }

    fn signature_editor_event(
        &mut self,
        event: crate::editor::EditorEvent,
        cx: &mut Context<Self>,
    ) {
        use crate::editor::EditorEvent;
        let loaded = self
            .sig_loaded
            .clone()
            .filter(|_| self.sig_editor_wanted(cx).as_ref() == self.sig_loaded.as_ref());
        match event {
            EditorEvent::Ready => {
                if let Some(editor) = &self.sig_editor {
                    editor.tab_leaves();
                }
                self.sig_editor_ready = true;
                self.sig_loaded = None;
                self.sig_editor_dark = None;
                self.sig_shown = false;
                self.sig_painted = false;
            }
            EditorEvent::Painted => {
                if !self.sig_painted {
                    self.sig_painted = true;
                    cx.notify();
                }
            }
            // What was typed is kept, cleaned (only what the text editor keeps, from there).
            EditorEvent::Content {
                session,
                html,
                edited: true,
                ..
            } if session == self.sig_session => {
                if let Some((id, SigMode::Text)) = loaded {
                    let html = crate::signature::clean_simple(&html);
                    self.change_signature(&id, cx, |s| s.html = html);
                }
            }
            EditorEvent::Source { session, text } if session == self.sig_session => {
                if let Some((id, SigMode::Html)) = loaded {
                    let html = crate::signature::clean(&text);
                    self.sig_source = Some((id.clone(), text));
                    self.change_signature(&id, cx, |s| s.html = html);
                }
            }
            // The page asks: it cannot read the clipboard itself.
            EditorEvent::PastePlain => {
                let text = cx.read_from_clipboard().and_then(|item| item.text());
                if let (Some(text), Some(editor)) = (text, &self.sig_editor) {
                    editor.insert_plain(&text);
                }
            }
            EditorEvent::Focused => {
                self.sig_parked = false;
                self.pending_focus = Some(self.sig_editor_focus.clone());
            }
            // Escape: the editor lets the keyboard go, its stop keeping the focus (Tab goes
            // on from there); Shift-Tab: the control before.
            EditorEvent::Escape => {
                if let Some(editor) = &self.sig_editor {
                    editor.blur();
                }
                self.sig_parked = true;
                crate::ui::set_keyboard_focus(true);
            }
            EditorEvent::Up => self.sig_tab = Some(true),
            EditorEvent::Down => self.sig_tab = Some(false),
            EditorEvent::Format { session, state } if session == self.sig_session => {
                self.sig_format = state;
            }
            // The composer's keys (send, save, Escape…) mean nothing here.
            _ => {}
        }
        cx.notify();
    }

    /// Opens (or closes) the list of accounts under the account field.
    fn toggle_account_picker(
        &mut self,
        pick: AccountPick,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(handle) = self.sig_picker.take() {
            super::menus::remove_popup(handle, cx);
            return;
        }
        let n = self.owner.read(cx);
        let selected = match pick {
            AccountPick::Signatures => self.sig_account(cx).map(|(id, _)| id),
            AccountPick::SendFrom => n.settings.default_account().map(str::to_string),
            AccountPick::Addresses => self.alias_account(cx).map(|a| a.id),
        }
        .unwrap_or_default();
        let accounts: Vec<super::menus::AccountChoice> = n
            .signature_accounts()
            .into_iter()
            .map(|(id, email)| super::menus::AccountChoice {
                photo: n.photos.get(&id).cloned(),
                on: id == selected,
                id,
                email,
            })
            .collect();
        let anchor = match pick {
            AccountPick::Signatures => self.sig_anchor.get(),
            AccountPick::SendFrom => self.send_anchor.get(),
            AccountPick::Addresses => self.alias_anchor.get(),
        };
        self.open_list(
            ListPick::Account(pick),
            accounts,
            Vec::new(),
            anchor,
            window,
            cx,
        );
    }

    /// Opens a list under a field at `anchor` (left, bottom, width): accounts, or a
    /// choice's options (label, picked). Another list open closes instead.
    fn open_list(
        &mut self,
        pick: ListPick,
        accounts: Vec<super::menus::AccountChoice>,
        options: Vec<(String, bool)>,
        anchor: ChoiceAnchorPlace,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(handle) = self.sig_picker.take() {
            super::menus::remove_popup(handle, cx);
            return;
        }
        let dark = self.owner.read(cx).dark;
        let (left, bottom, width) = anchor;
        let (width, height) = if options.is_empty() {
            (
                width.max(280.),
                accounts.len() as f32 * super::menus::ACCOUNT_ROW
                    + super::menus::ACCOUNT_LIST_CHROME,
            )
        } else {
            // As wide as the field, or the longest option with its padding and check.
            let longest = options
                .iter()
                .map(|(label, _)| label_width(cx, label, 13.).ceil())
                .fold(0., f32::max);
            // At most MAX_OPTION_ROWS tall; the rest scrolls.
            (
                width.max(longest + OPTION_ROW_CHROME),
                (options.len() as f32).min(MAX_OPTION_ROWS) * OPTION_ROW
                    + super::menus::ACCOUNT_LIST_CHROME,
            )
        };
        let margin = super::menus::MENU_MARGIN;
        let origin = window.bounds().origin;
        let bounds = gpui::Bounds::new(
            gpui::point(
                origin.x + to_screen(left - margin),
                origin.y + to_screen(bottom + 4. - margin),
            ),
            gpui::size(
                to_screen(width + 2. * margin),
                to_screen(height + 2. * margin),
            ),
        );
        let owner = cx.weak_entity();
        let display_id = crate::popup::display_of(window, cx);
        let opened = crate::popup::open(cx, bounds, display_id, true, true, |window, cx| {
            cx.new(|cx| {
                // Closes on any click outside it (`popup::close_on_outside_click`).
                crate::popup::close_on_outside_click(window, cx, margin, AccountPicker::close);
                // The keys start on the item picked.
                let at = accounts
                    .iter()
                    .position(|a| a.on)
                    .or_else(|| options.iter().position(|(_, on)| *on))
                    .unwrap_or(0);
                // It opens with the item picked in view.
                let scroll = gpui::ScrollHandle::new();
                scroll.scroll_to_item(at);
                AccountPicker {
                    owner,
                    pick,
                    accounts,
                    options,
                    dark,
                    focus: cx.focus_handle(),
                    focused: false,
                    at,
                    scroll,
                }
            })
        });
        self.sig_picker = opened.ok();
    }

    /// The dialog over the window asking whether to delete a signature.
    fn delete_dialog(&self, t: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (id, name) = self.confirm_delete.as_ref()?;
        let shared = self
            .owner
            .read(cx)
            .settings
            .signature(id)
            .is_some_and(|s| s.shared);
        let danger = div()
            .id("confirm-delete-signature")
            .flex()
            .flex_none()
            .items_center()
            .px(dp(14.))
            .py(dp(6.))
            .rounded(dp(9.))
            .bg(t.rose)
            .text_color(gpui::white())
            .font_weight(FontWeight::SEMIBOLD)
            .cursor_pointer()
            .hover(|s| s.opacity(0.9))
            .child(t!("settings-signature-delete-confirm"))
            .on_click(cx.listener(|this, _, _, cx| this.confirm_delete_signature(cx)));
        Some(
            div()
                .id("delete-signature-scrim")
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .bg(t.scrim)
                .occlude()
                .track_focus(&self.dialog_focus)
                // Escape is the app's Dismiss (bound before the keys get here): the dialog
                // takes it first, being deeper than the window's own.
                .on_action(cx.listener(|this, _: &Dismiss, _, cx| this.cancel_delete_signature(cx)))
                .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                    match event.keystroke.key.as_str() {
                        // Return does the button with the focus: Cancel, or the other.
                        "enter" if this.dialog_buttons[0].is_focused(window) => {
                            this.cancel_delete_signature(cx)
                        }
                        "enter" => this.confirm_delete_signature(cx),
                        _ => {}
                    }
                }))
                .on_mouse_down(
                    gpui::MouseButton::Left,
                    cx.listener(|this, _, _, cx| this.cancel_delete_signature(cx)),
                )
                .child(
                    div()
                        .id("delete-signature")
                        .w(dp(400.))
                        .max_w(gpui::relative(0.9))
                        .flex()
                        .flex_col()
                        .gap(dp(10.))
                        .p(dp(24.))
                        .rounded(dp(16.))
                        .bg(t.raised)
                        .border_1()
                        .border_color(t.border_strong)
                        .shadow(vec![shadow(
                            c(0x000000, if t.dark { 0.6 } else { 0.2 }),
                            24.,
                            60.,
                            -10.,
                        )])
                        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(
                            div()
                                .text_size(dp(15.))
                                .line_height(dp(20.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(t!(
                                    "settings-signature-delete-title",
                                    name = signature_name(name)
                                )),
                        )
                        .child(div().text_color(t.text2).child(if shared {
                            t!("settings-signature-delete-shared")
                        } else {
                            t!("settings-signature-delete-detail")
                        }))
                        .child(
                            crate::ui::dialog_buttons(
                                None,
                                [
                                    (button(
                                        t,
                                        ButtonKind::Secondary,
                                        &t!("settings-cancel"),
                                        None,
                                    )
                                    .id("cancel-delete-signature")
                                    .map(|b| self.dialog_button(b, 0, t))
                                    .press_soft()
                                    .on_click(cx.listener(
                                        |this, _, _, cx| this.cancel_delete_signature(cx),
                                    )))
                                    .into_any_element(),
                                    (self.dialog_button(danger, 1, t)).into_any_element(),
                                ],
                            )
                            .pt(dp(10.)),
                        ),
                )
                .into_any_element(),
        )
    }

    /// "Reset all shortcuts?": every key back as Nimbra came, in a dialog like Delete's.
    fn reset_shortcuts_dialog(&self, t: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.confirm_reset_shortcuts {
            return None;
        }
        use crate::shortcuts::Preset;
        let to = self.reset_to;
        let (base, changed) = Preset::nearest(&crate::shortcuts::current());
        // Back to the keys started from, or over to another preset's.
        let (title, action, detail) = if to == base {
            let detail = match to {
                Preset::Nimbra => t!("settings-shortcuts-reset-own", n = changed),
                to => t!(
                    "settings-shortcuts-reset-to",
                    n = changed,
                    preset = to.name()
                ),
            };
            (
                t!("settings-shortcuts-reset-title"),
                t!("settings-shortcuts-reset-confirm"),
                detail,
            )
        } else {
            (
                t!("settings-shortcuts-preset-title", preset = to.name()),
                t!("settings-shortcuts-preset-confirm", preset = to.name()),
                t!(
                    "settings-shortcuts-preset-detail",
                    n = changed,
                    preset = to.name()
                ),
            )
        };
        let danger = div()
            .id("confirm-reset-shortcuts")
            .flex()
            .flex_none()
            .items_center()
            .px(dp(14.))
            .py(dp(6.))
            .rounded(dp(9.))
            .bg(t.rose)
            .text_color(gpui::white())
            .font_weight(FontWeight::SEMIBOLD)
            .cursor_pointer()
            .hover(|s| s.opacity(0.9))
            .child(action)
            .on_click(cx.listener(|this, _, _, cx| this.reset_all_shortcuts(cx)));
        Some(
            div()
                .id("reset-shortcuts-scrim")
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .bg(t.scrim)
                .occlude()
                .track_focus(&self.dialog_focus)
                // Escape is the app's Dismiss (bound before the keys get here): the dialog
                // takes it first, being deeper than the window's own.
                .on_action(cx.listener(|this, _: &Dismiss, _, cx| this.cancel_reset_shortcuts(cx)))
                .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                    match event.keystroke.key.as_str() {
                        // Return does the button with the focus: Cancel, or the other.
                        "enter" if this.dialog_buttons[0].is_focused(window) => {
                            this.cancel_reset_shortcuts(cx)
                        }
                        "enter" => this.reset_all_shortcuts(cx),
                        _ => {}
                    }
                }))
                .on_mouse_down(
                    gpui::MouseButton::Left,
                    cx.listener(|this, _, _, cx| this.cancel_reset_shortcuts(cx)),
                )
                .child(
                    div()
                        .id("reset-shortcuts-dialog")
                        .w(dp(400.))
                        .max_w(gpui::relative(0.9))
                        .flex()
                        .flex_col()
                        .gap(dp(10.))
                        .p(dp(24.))
                        .rounded(dp(16.))
                        .bg(t.raised)
                        .border_1()
                        .border_color(t.border_strong)
                        .shadow(vec![shadow(
                            c(0x000000, if t.dark { 0.6 } else { 0.2 }),
                            24.,
                            60.,
                            -10.,
                        )])
                        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(
                            div()
                                .text_size(dp(15.))
                                .line_height(dp(20.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(title),
                        )
                        .child(div().text_color(t.text2).child(detail))
                        .child(
                            crate::ui::dialog_buttons(
                                None,
                                [
                                    (button(
                                        t,
                                        ButtonKind::Secondary,
                                        &t!("settings-cancel"),
                                        None,
                                    )
                                    .id("cancel-reset-shortcuts")
                                    .map(|b| self.dialog_button(b, 0, t))
                                    .press_soft()
                                    .on_click(
                                        cx.listener(|this, _, _, cx| {
                                            this.cancel_reset_shortcuts(cx)
                                        }),
                                    ))
                                    .into_any_element(),
                                    (self.dialog_button(danger, 1, t)).into_any_element(),
                                ],
                            )
                            .pt(dp(10.)),
                        ),
                )
                .into_any_element(),
        )
    }

    fn cancel_reset_shortcuts(&mut self, cx: &mut Context<Self>) {
        self.confirm_reset_shortcuts = false;
        self.dialog_closed();
        cx.notify();
    }

    /// Every shortcut as the preset asked for (`reset_to`) has it.
    fn reset_all_shortcuts(&mut self, cx: &mut Context<Self>) {
        self.confirm_reset_shortcuts = false;
        self.dialog_closed();
        self.ask = None;
        self.refused = None;
        self.apply_shortcuts(self.reset_to.overrides(), cx);
    }

    /// The preset row at the top of Shortcuts: the keys to start from. Chosen over keys
    /// changed by hand, it asks first (`reset_shortcuts_dialog`).
    fn preset_row(&self, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        use crate::shortcuts::Preset;
        let (base, changed) = Preset::nearest(&crate::shortcuts::current());
        let offered = Preset::offered();
        let names: Vec<&str> = offered.iter().map(|p| p.name()).collect();
        let selected = offered.iter().position(|&p| p == base).unwrap_or(0);
        let detail = match changed {
            0 => SharedString::default(),
            n => t!(
                "settings-shortcuts-changed-from",
                n = n,
                preset = base.name()
            ),
        };
        let label = t!("settings-shortcuts-keys-like");
        row(
            t,
            &label,
            &detail,
            self.choice_with(
                t,
                "shortcut-preset",
                &label,
                &names,
                selected,
                cx,
                move |this, i, cx| {
                    let Some(&preset) = Preset::offered().get(i) else {
                        return;
                    };
                    let (base, changed) = Preset::nearest(&crate::shortcuts::current());
                    if preset == base && changed == 0 {
                        return;
                    }
                    this.reset_to = preset;
                    if changed == 0 {
                        this.reset_all_shortcuts(cx);
                    } else {
                        this.confirm_reset_shortcuts = true;
                        this.dialog_return = Some(this.stops.handle("shortcut-preset", cx));
                        this.pending_focus = Some(this.dialog_focus.clone());
                        cx.notify();
                    }
                },
            ),
        )
    }

    fn notifications(&mut self, t: &Theme, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let n = self.owner.read(cx);
        let (on, sound, badge, pictures, counts, about) = (
            n.settings.notifications,
            n.settings.notify_sound,
            n.settings.dock_badge,
            n.settings.notification_pictures,
            n.settings.badge_count,
            n.settings.notify_about,
        );
        let shown = n.settings.notification_actions.clone();
        // Said only when macOS is the reason nothing shows (read again on activation).
        let blocked = t!("settings-notifications-blocked");
        let notify_row = self.toggle(
            t,
            "notify",
            &t!("settings-notify"),
            if crate::notify::alerts_allowed() {
                ""
            } else {
                &blocked
            },
            on,
            cx,
            |n| n.settings.notifications = !n.settings.notifications,
        );
        // Which new mail notifies: mail a filter files away is in a folder, not the inbox.
        // Like the sound, inert while there are no notifications.
        let (inbox, all_folders) = (
            t!("settings-notify-inbox"),
            t!("settings-notify-all-folders"),
        );
        let folders = [inbox.as_ref(), all_folders.as_ref()];
        let all_detail = t!("settings-notify-all-folders-detail");
        let about_label = t!("settings-notify-about");
        let about_picked = usize::from(about == NotifyAbout::AllFolders);
        let about_detail = if about == NotifyAbout::AllFolders {
            all_detail.as_ref()
        } else {
            ""
        };
        let about_row = if on {
            row(
                t,
                &about_label,
                about_detail,
                self.choice(
                    t,
                    "notify-about",
                    &about_label,
                    &folders,
                    about_picked,
                    cx,
                    |n, i| {
                        n.settings.notify_about = [NotifyAbout::Inbox, NotifyAbout::AllFolders][i]
                    },
                ),
            )
        } else {
            row(
                t,
                &about_label,
                about_detail,
                div().opacity(0.45).child(self.choice_with(
                    t,
                    "notify-about",
                    &about_label,
                    &folders,
                    about_picked,
                    cx,
                    |_, _, _| {},
                )),
            )
        };
        // "Play a sound", and a button beside it that plays the sound now.
        let hover = t.hover;
        let label = div()
            .flex()
            .items_center()
            .gap(dp(6.))
            .child(
                div()
                    .font_weight(FontWeight::MEDIUM)
                    .child(t!("settings-sound")),
            )
            .child(
                div()
                    .id("preview-sound")
                    .stop(self.stops.get("preview-sound", cx), t)
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(dp(24.))
                    .rounded(dp(6.))
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover))
                    .tooltip(tip(t.dark, t!("settings-sound-hear"), ""))
                    .child(icon("play", 12., t.text2))
                    .on_click(|_, _, _| crate::notify::preview_sound()),
            );
        let sound_row = if on {
            row_with(
                t,
                label.into_any_element(),
                "",
                switch(t, sound)
                    .id("sound")
                    .stop(self.stops.get("sound", cx).round(10.5), t)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.set(cx, |n| n.settings.notify_sound = !n.settings.notify_sound)
                    })),
            )
        } else {
            // A sound belongs to a notification: with none, the switch is there but inert
            // (the preview still plays).
            row_with(
                t,
                label.into_any_element(),
                "",
                switch(t, sound).opacity(0.45).cursor_default(),
            )
        };
        // Like the sound, it belongs to a notification: inert while there are none.
        let pictures_row = if on {
            self.toggle(
                t,
                "notification-pictures",
                &t!("settings-notification-pictures"),
                "",
                pictures,
                cx,
                |n| n.settings.notification_pictures = !n.settings.notification_pictures,
            )
        } else {
            row(
                t,
                &t!("settings-notification-pictures"),
                "",
                switch(t, pictures).opacity(0.45).cursor_default(),
            )
        };
        let badge_row = row(
            t,
            &t!("settings-badge"),
            if crate::notify::badges_allowed() {
                ""
            } else {
                &blocked
            },
            switch(t, badge)
                .id("dock-badge")
                .stop(self.stops.get("dock-badge", cx).round(10.5), t)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.set_badge(cx, |n| n.settings.dock_badge = !n.settings.dock_badge)
                })),
        );
        // What the number counts: mail a filter files away is in a folder, not the inbox.
        // Like the sound, inert while there is no badge.
        let options = folders;
        let counts_label = t!("settings-badge-counts");
        let picked = usize::from(counts == BadgeCount::AllFolders);
        let counts_detail = if counts == BadgeCount::AllFolders {
            all_detail.as_ref()
        } else {
            ""
        };
        let counts_row = if badge {
            row(
                t,
                &counts_label,
                counts_detail,
                self.choice_with(
                    t,
                    "badge-count",
                    &counts_label,
                    &options,
                    picked,
                    cx,
                    |this, i, cx| {
                        this.set_badge(cx, move |n| {
                            n.settings.badge_count = [BadgeCount::Inbox, BadgeCount::AllFolders][i]
                        })
                    },
                ),
            )
        } else {
            row(
                t,
                &counts_label,
                counts_detail,
                div().opacity(0.45).child(self.choice_with(
                    t,
                    "badge-count",
                    &counts_label,
                    &options,
                    picked,
                    cx,
                    |_, _, _| {},
                )),
            )
        };
        // The buttons on a new mail's notification, each on or off. Like the sound, they
        // belong to a notification: inert while there are none.
        let buttons = NotificationAction::ALL
            .into_iter()
            .map(|action| {
                let (id, label) = match action {
                    NotificationAction::Archive => {
                        ("note-archive", t!("system-notification-archive"))
                    }
                    NotificationAction::MarkRead => {
                        ("note-mark-read", t!("system-notification-mark-read"))
                    }
                    NotificationAction::Trash => ("note-trash", t!("system-notification-trash")),
                };
                let picked = shown.contains(&action);
                if on {
                    self.toggle(t, id, &label, "", picked, cx, move |n| {
                        n.settings.set_notification_action(action, !picked);
                        crate::notify::set_actions(&n.settings.notification_actions);
                        crate::notify::set_buttons();
                    })
                } else {
                    row(
                        t,
                        &label,
                        "",
                        switch(t, picked).opacity(0.45).cursor_default(),
                    )
                }
            })
            .collect();
        let alerts_ok = crate::notify::alerts_allowed();
        let test_row = row(
            t,
            "Проверка уведомлений",
            if alerts_ok {
                "Отправить тестовое уведомление в macOS"
            } else {
                "В macOS уведомления отключены — будет показан резервный баннер"
            },
            div()
                .flex()
                .items_center()
                .gap(dp(6.))
                .when(!alerts_ok, |d| {
                    d.child(
                        button(t, ButtonKind::Secondary, "Настройки macOS", None)
                            .id("open-macos-notify-settings")
                            .press_soft()
                            .on_click(|_, _, _| crate::notify::open_system_settings()),
                    )
                })
                .child(
                    button(t, ButtonKind::Secondary, "Проверить", None)
                        .id("test-notification")
                        .press_soft()
                        .on_click(move |_, _, cx| crate::notify::send_test(sound, cx)),
                ),
        );
        vec![
            group(
                t,
                None,
                vec![
                    notify_row,
                    test_row,
                    about_row,
                    sound_row,
                    pictures_row,
                    badge_row,
                    counts_row,
                ],
            ),
            group(t, Some(&t!("settings-notification-buttons")), buttons),
        ]
    }

    pub(super) fn prefill_rule(
        &mut self,
        from: String,
        subject: String,
        account: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.tab = Tab::Rules;
        self.rule_editing = None;
        self.rule_folder_open = false;
        self.rule_account = account;
        self.rule_error = None;
        self.rule_from.update(cx, |i, cx| i.set(from, usize::MAX, cx));
        self.rule_to.update(cx, |i, cx| i.set(String::new(), 0, cx));
        self.rule_subject
            .update(cx, |i, cx| i.set(subject, usize::MAX, cx));
        self.rule_snippet
            .update(cx, |i, cx| i.set(String::new(), 0, cx));
        self.rule_exclude
            .update(cx, |i, cx| i.set(String::new(), 0, cx));
        self.rule_has_att = false;
        self.rule_stop = false;
        self.rule_preview = None;
        cx.notify();
    }

    fn start_edit_rule(&mut self, rule: nimbra_core::rules::MailRule, cx: &mut Context<Self>) {
        self.rule_editing = Some(rule.id);
        self.rule_folder_open = false;
        self.rule_account = rule.account_id;
        self.rule_has_att = rule.has_attachments == Some(true);
        self.rule_stop = rule.stop_processing;
        self.rule_archive = rule.archive;
        self.rule_move = rule
            .move_to_label
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty());
        self.rule_mark_read = rule.mark_read;
        self.rule_star = rule.star;
        self.rule_trash = rule.trash;
        self.rule_preview = None;
        self.rule_error = None;
        self.rule_from
            .update(cx, |i, cx| i.set(rule.from_contains, usize::MAX, cx));
        self.rule_to
            .update(cx, |i, cx| i.set(rule.to_contains, usize::MAX, cx));
        self.rule_subject
            .update(cx, |i, cx| i.set(rule.subject_contains, usize::MAX, cx));
        self.rule_snippet
            .update(cx, |i, cx| i.set(rule.snippet_contains, usize::MAX, cx));
        self.rule_exclude
            .update(cx, |i, cx| i.set(rule.exclude_contains, usize::MAX, cx));
        self.rule_folder.update(cx, |i, cx| {
            i.set(rule.move_to_label.unwrap_or_default(), usize::MAX, cx)
        });
        cx.notify();
    }

    fn clear_rule_form(&mut self, cx: &mut Context<Self>) {
        self.rule_editing = None;
        self.rule_folder_open = false;
        self.rule_preview = None;
        self.rule_error = None;
        self.rule_has_att = false;
        self.rule_stop = false;
        self.rule_archive = true;
        self.rule_move = false;
        self.rule_mark_read = false;
        self.rule_star = false;
        self.rule_trash = false;
        self.rule_from
            .update(cx, |i, cx| i.set(String::new(), 0, cx));
        self.rule_to
            .update(cx, |i, cx| i.set(String::new(), 0, cx));
        self.rule_subject
            .update(cx, |i, cx| i.set(String::new(), 0, cx));
        self.rule_snippet
            .update(cx, |i, cx| i.set(String::new(), 0, cx));
        self.rule_exclude
            .update(cx, |i, cx| i.set(String::new(), 0, cx));
        self.rule_folder
            .update(cx, |i, cx| i.set(String::new(), 0, cx));
        cx.notify();
    }

    fn draft_rule(&self, id: String, cx: &App) -> nimbra_core::rules::MailRule {
        let from = self.rule_from.read(cx).text().trim().to_string();
        let to = self.rule_to.read(cx).text().trim().to_string();
        let subject = self.rule_subject.read(cx).text().trim().to_string();
        let snippet = self.rule_snippet.read(cx).text().trim().to_string();
        let exclude = self.rule_exclude.read(cx).text().trim().to_string();
        let folder = self.rule_folder.read(cx).text().trim().to_string();
        let move_to_label = if self.rule_move && !folder.is_empty() {
            Some(folder)
        } else {
            None
        };
        nimbra_core::rules::MailRule {
            id,
            name: String::new(),
            enabled: true,
            account_id: self.rule_account.clone(),
            subject_contains: subject,
            from_contains: from,
            to_contains: to,
            snippet_contains: snippet,
            exclude_contains: exclude,
            has_attachments: self.rule_has_att.then_some(true),
            archive: self.rule_archive && !self.rule_move && !self.rule_trash,
            move_to_label,
            mark_read: self.rule_mark_read && !self.rule_trash,
            star: self.rule_star && !self.rule_trash,
            trash: self.rule_trash,
            stop_processing: self.rule_stop,
            hit_count: 0,
        }
    }

    fn test_rule(&mut self, cx: &mut Context<Self>) {
        let rule = self.draft_rule("preview".to_string(), cx);
        if !rule.has_condition() {
            self.rule_error = Some("Сначала укажите условие для проверки".into());
            cx.notify();
            return;
        }
        let n = self.owner.read(cx);
        let mut clients: Vec<(String, std::sync::Arc<mail::Client>)> = Vec::new();
        if let Some(c) = &n.connection {
            clients.push((n.account_id.clone(), c.clone()));
        }
        for (id, c) in &n.others {
            if !clients.iter().any(|(seen, _)| seen == id) {
                clients.push((id.clone(), c.clone()));
            }
        }
        self.rule_error = None;
        self.rule_preview = Some("Проверяю подходящие письма…".into());
        cx.notify();
        cx.spawn(async move |this, cx| {
            let (total, samples) = cx
                .background_executor()
                .spawn(async move {
                    let mut total = 0usize;
                    let mut samples = Vec::new();
                    for (acc, client) in clients {
                        if let Ok((n, s)) = nimbra_core::rules::preview_rule(&*client, &acc, &rule, 2) {
                            total += n;
                            for subj in s {
                                if samples.len() < 4 {
                                    samples.push(subj);
                                }
                            }
                        }
                    }
                    (total, samples)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.rule_preview = Some(
                    if total == 0 {
                        "Совпадений не найдено (проверены последние 200 писем во Входящих и Архиве)".to_string()
                    } else {
                        format!(
                            "Найдено совпадений: {total} ({})",
                            samples.join(" · ")
                        )
                    }
                    .into(),
                );
                cx.notify();
            });
        })
        .detach();
    }

    fn save_rule(&mut self, cx: &mut Context<Self>) {
        let editing_id = self.rule_editing.clone();
        let id = editing_id.clone().unwrap_or_else(|| {
            format!(
                "rule-{}",
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_millis())
                    .unwrap_or(0)
            )
        });
        let rule = self.draft_rule(id, cx);
        let move_to_label = rule.move_to_label.clone();
        if !rule.has_condition() {
            self.rule_error =
                Some("Укажите хотя бы одно условие (отправитель, кому, тема, текст или вложения)".into());
            cx.notify();
            return;
        }
        if !rule.has_action() {
            self.rule_error = Some(
                if self.rule_move {
                    "Выберите или введите название папки для перемещения"
                } else {
                    "Выберите хотя бы одно действие"
                }
                .into(),
            );
            cx.notify();
            return;
        }
        let target_account = rule.account_id.clone();
        self.set(cx, move |n| {
            if let Some(edit_id) = editing_id
                && let Some(slot) = n.settings.rules.iter_mut().find(|r| r.id == edit_id)
            {
                let was_enabled = slot.enabled;
                let prev_hits = slot.hit_count;
                *slot = rule;
                slot.enabled = was_enabled;
                slot.hit_count = prev_hits;
            } else {
                n.settings.rules.push(rule);
            }
        });
        // If the user typed a brand-new folder name, create it on the server right away so
        // it appears in the sidebar immediately.
        if let Some(folder_name) = move_to_label {
            let owner = self.owner.clone();
            owner.update(cx, |n, cx| {
                n.ensure_rule_folder(target_account, folder_name, cx);
            });
        }
        self.clear_rule_form(cx);
    }

    fn rules_tab(&mut self, t: &Theme, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let n = self.owner.read(cx);
        let accounts: Vec<(String, String)> = n
            .settings
            .accounts
            .iter()
            .map(|a| (a.id.clone(), a.email.clone()))
            .collect();
        let rules = n.settings.rules.clone();
        let mut available_folders: Vec<String> = match self.rule_account.as_deref() {
            Some(acc_id) if !acc_id.is_empty() => n
                .labels_of(acc_id)
                .iter()
                .map(|l| l.name.clone())
                .collect(),
            _ => {
                let mut all: Vec<String> =
                    n.every_labels.iter().map(|l| l.name.clone()).collect();
                if all.is_empty() {
                    all = n.labels.iter().map(|l| l.name.clone()).collect();
                }
                all
            }
        };
        available_folders.sort_by_key(|s| s.to_lowercase());
        available_folders.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
        let hover = t.hover;
        let is_editing = self.rule_editing.is_some();

        let input_box = |input: Entity<TextInput>, t: &Theme| {
            div()
                .w_full()
                .h(dp(32.))
                .px(dp(10.))
                .rounded(dp(8.))
                .bg(t.surface)
                .border_1()
                .border_color(t.border)
                .flex()
                .items_center()
                .text_size(dp(13.))
                .child(input)
        };

        let chip = |id: &'static str, label: &'static str, active: bool, t: &Theme| {
            div()
                .id(id)
                .px(dp(10.))
                .h(dp(28.))
                .rounded(dp(7.))
                .border_1()
                .border_color(if active { t.violet } else { t.border })
                .bg(if active {
                    t.violet.opacity(0.14)
                } else {
                    t.surface
                })
                .hover(move |s| if active { s } else { s.bg(hover) })
                .cursor_pointer()
                .flex()
                .items_center()
                .text_size(dp(12.))
                .font_weight(if active {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::MEDIUM
                })
                .text_color(if active { t.violet } else { t.text2 })
                .child(label)
        };

        // Account selector row.
        let mut acc_pills = vec![
            div()
                .id("rule-acc-all")
                .px(dp(9.))
                .h(dp(26.))
                .rounded(dp(7.))
                .border_1()
                .border_color(if self.rule_account.is_none() {
                    t.violet
                } else {
                    t.border
                })
                .bg(if self.rule_account.is_none() {
                    t.violet.opacity(0.14)
                } else {
                    t.surface
                })
                .hover(move |s| s.bg(hover))
                .cursor_pointer()
                .flex()
                .items_center()
                .text_size(dp(11.5))
                .text_color(if self.rule_account.is_none() {
                    t.violet
                } else {
                    t.text2
                })
                .child("Все аккаунты")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.rule_account = None;
                    cx.notify();
                }))
                .into_any_element(),
        ];
        for (idx, (acc_id, email)) in accounts.iter().enumerate() {
            let selected = self.rule_account.as_deref() == Some(acc_id.as_str());
            let id_clone = acc_id.clone();
            let email_label: SharedString = email.clone().into();
            acc_pills.push(
                div()
                    .id(("rule-acc", idx))
                    .px(dp(9.))
                    .h(dp(26.))
                    .rounded(dp(7.))
                    .border_1()
                    .border_color(if selected { t.violet } else { t.border })
                    .bg(if selected {
                        t.violet.opacity(0.14)
                    } else {
                        t.surface
                    })
                    .hover(move |s| s.bg(hover))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .text_size(dp(11.5))
                    .text_color(if selected { t.violet } else { t.text2 })
                    .child(email_label)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.rule_account = Some(id_clone.clone());
                        cx.notify();
                    }))
                    .into_any_element(),
            );
        }

        let create_card = div()
            .p(dp(14.))
            .flex()
            .flex_col()
            .gap(dp(10.))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(dp(6.))
                    .children(acc_pills),
            )
            .child(input_box(self.rule_from.clone(), t))
            .child(input_box(self.rule_to.clone(), t))
            .child(input_box(self.rule_subject.clone(), t))
            .child(input_box(self.rule_snippet.clone(), t))
            .child(input_box(self.rule_exclude.clone(), t))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(dp(6.))
                    .child(
                        chip("rule-cond-att", "С вложениями", self.rule_has_att, t).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.rule_has_att = !this.rule_has_att;
                                cx.notify();
                            }),
                        ),
                    )
                    .child(
                        chip("rule-act-stop", "Остановить остальные", self.rule_stop, t).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.rule_stop = !this.rule_stop;
                                cx.notify();
                            }),
                        ),
                    ),
            )
            .child(
                div()
                    .pt(dp(2.))
                    .flex()
                    .flex_wrap()
                    .gap(dp(6.))
                    .child(
                        chip("rule-act-archive", "В архив", self.rule_archive && !self.rule_move && !self.rule_trash, t)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.rule_archive = !this.rule_archive;
                                if this.rule_archive {
                                    this.rule_move = false;
                                    this.rule_trash = false;
                                }
                                cx.notify();
                            })),
                    )
                    .child(
                        chip("rule-act-move", "В папку", self.rule_move && !self.rule_trash, t)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.rule_move = !this.rule_move;
                                if this.rule_move {
                                    this.rule_archive = false;
                                    this.rule_trash = false;
                                }
                                cx.notify();
                            })),
                    )
                    .child(
                        chip(
                            "rule-act-read",
                            "Пометить прочитанным",
                            self.rule_mark_read && !self.rule_trash,
                            t,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.rule_mark_read = !this.rule_mark_read;
                            if this.rule_mark_read {
                                this.rule_trash = false;
                            }
                            cx.notify();
                        })),
                    )
                    .child(
                        chip("rule-act-star", "Звезда", self.rule_star && !self.rule_trash, t)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.rule_star = !this.rule_star;
                                if this.rule_star {
                                    this.rule_trash = false;
                                }
                                cx.notify();
                            })),
                    )
                    .child(
                        chip("rule-act-trash", "В корзину", self.rule_trash, t)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.rule_trash = !this.rule_trash;
                                if this.rule_trash {
                                    this.rule_archive = false;
                                    this.rule_move = false;
                                    this.rule_mark_read = false;
                                    this.rule_star = false;
                                }
                                cx.notify();
                            })),
                    ),
            )
            .when(self.rule_move && !self.rule_trash, |d| {
                let open = self.rule_folder_open;
                let count = available_folders.len();
                let btn_label: SharedString = if open {
                    "Скрыть папки ▴".into()
                } else {
                    format!("Выбрать папку ({count}) ▾").into()
                };
                d.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(dp(6.))
                        .child(div().flex_1().child(input_box(self.rule_folder.clone(), t)))
                        .child(
                            div()
                                .id("rule-folder-dropdown-btn")
                                .h(dp(32.))
                                .px(dp(10.))
                                .rounded(dp(8.))
                                .bg(t.surface)
                                .border_1()
                                .border_color(if open { t.violet } else { t.border })
                                .hover(move |s| s.bg(hover))
                                .cursor_pointer()
                                .flex()
                                .items_center()
                                .text_size(dp(12.))
                                .text_color(if open { t.violet } else { t.text2 })
                                .child(btn_label)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.rule_folder_open = !this.rule_folder_open;
                                    cx.notify();
                                })),
                        ),
                )
                .when(open, |d| {
                    d.child(
                        div()
                            .id("rule-folder-dropdown-list")
                            .w_full()
                            .max_h(dp(180.))
                            .overflow_y_scroll()
                            .rounded(dp(8.))
                            .bg(t.surface)
                            .border_1()
                            .border_color(t.border_strong)
                            .py(dp(4.))
                            .flex()
                            .flex_col()
                            .when(available_folders.is_empty(), |d| {
                                d.child(
                                    div()
                                        .px(dp(10.))
                                        .py(dp(6.))
                                        .text_size(dp(12.))
                                        .text_color(t.text3)
                                        .child("Папок пока нет — введите новое название выше, папка создастся автоматически"),
                                )
                            })
                            .children(available_folders.into_iter().enumerate().map(|(i, name)| {
                                let pick = name.clone();
                                let label: SharedString = name.into();
                                div()
                                    .id(("rule-folder-pick", i))
                                    .px(dp(10.))
                                    .py(dp(6.))
                                    .hover(move |s| s.bg(hover))
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .gap(dp(8.))
                                    .text_size(dp(12.5))
                                    .text_color(t.text)
                                    .child(icon("folder", 13., t.text3))
                                    .child(label)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.rule_folder.update(cx, |inp, cx| {
                                            inp.set(pick.clone(), usize::MAX, cx)
                                        });
                                        this.rule_folder_open = false;
                                        cx.notify();
                                    }))
                            })),
                    )
                })
            })
            .children(self.rule_preview.clone().map(|msg| {
                div()
                    .text_size(dp(12.))
                    .text_color(t.mint)
                    .child(msg)
            }))
            .children(self.rule_error.clone().map(|err| {
                div()
                    .text_size(dp(12.))
                    .text_color(t.rose)
                    .child(err)
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .pt(dp(2.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(dp(6.))
                            .child(
                                button(
                                    t,
                                    ButtonKind::Primary,
                                    if is_editing {
                                        "Сохранить"
                                    } else {
                                        "Добавить правило"
                                    },
                                    None,
                                )
                                .id("rule-add-btn")
                                .press_soft()
                                .on_click(cx.listener(|this, _, _, cx| this.save_rule(cx))),
                            )
                            .child(
                                button(t, ButtonKind::Secondary, &t!("extras-rules-preview"), None)
                                    .id("rule-preview-btn")
                                    .press_soft()
                                    .on_click(cx.listener(|this, _, _, cx| this.test_rule(cx))),
                            )
                            .when(is_editing, |d| {
                                d.child(
                                    button(t, ButtonKind::Secondary, "Отмена", None)
                                        .id("rule-cancel-edit-btn")
                                        .press_soft()
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.clear_rule_form(cx)
                                        })),
                                )
                            }),
                    )
                    .when(!rules.is_empty(), |d| {
                        let owner = self.owner.clone();
                        d.child(
                            button(t, ButtonKind::Secondary, "Применить ко всем письмам", None)
                                .id("rule-apply-now-btn")
                                .press_soft()
                                .on_click(move |_, _, cx| {
                                    owner.update(cx, |n, cx| n.apply_rules_now(cx));
                                }),
                        )
                    }),
            )
            .into_any_element();

        let mut list_rows: Vec<AnyElement> = Vec::new();
        if rules.is_empty() {
            list_rows.push(
                div()
                    .p(dp(16.))
                    .text_size(dp(12.5))
                    .text_color(t.text3)
                    .child("Правил пока нет. Добавьте правило выше — оно будет автоматически срабатывать на новые входящие письма.")
                    .into_any_element(),
            );
        } else {
            for (i, rule) in rules.into_iter().enumerate() {
                let rule_id = rule.id.clone();
                let del_id = rule.id.clone();
                let edit_rule = rule.clone();
                let enabled = rule.enabled;
                let editing_this = self.rule_editing.as_deref() == Some(rule.id.as_str());
                let acc_label = rule
                    .account_id
                    .as_deref()
                    .and_then(|aid| accounts.iter().find(|(id, _)| id == aid))
                    .map(|(_, email)| format!(" ({email})"))
                    .unwrap_or_default();
                let cond: SharedString = format!("{}{}", rule.describe_condition(), acc_label).into();
                let hits_suffix = if rule.hit_count > 0 {
                    format!(" · сработало {}", rule.hit_count)
                } else {
                    String::new()
                };
                let act: SharedString = format!("→ {}{hits_suffix}", rule.describe_action()).into();
                list_rows.push(
                    row(
                        t,
                        &cond,
                        &act,
                        div()
                            .flex()
                            .items_center()
                            .gap(dp(6.))
                            .child(
                                switch(t, enabled)
                                    .id(("rule-toggle", i))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        let id = rule_id.clone();
                                        this.set(cx, move |n| {
                                            if let Some(r) =
                                                n.settings.rules.iter_mut().find(|r| r.id == id)
                                            {
                                                r.enabled = !r.enabled;
                                            }
                                        });
                                        cx.notify();
                                    })),
                            )
                            .child(
                                div()
                                    .id(("rule-edit", i))
                                    .size(dp(26.))
                                    .rounded(dp(6.))
                                    .when(editing_this, |d| d.bg(t.violet.opacity(0.14)))
                                    .hover(move |s| s.bg(hover))
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(dp(13.))
                                    .text_color(if editing_this { t.violet } else { t.text2 })
                                    .tooltip(tip(t.dark, "Редактировать правило", ""))
                                    .child("✎")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.start_edit_rule(edit_rule.clone(), cx);
                                    })),
                            )
                            .child(
                                div()
                                    .id(("rule-del", i))
                                    .size(dp(26.))
                                    .rounded(dp(6.))
                                    .hover(move |s| s.bg(hover))
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(dp(14.))
                                    .text_color(t.text3)
                                    .tooltip(tip(t.dark, "Удалить правило", ""))
                                    .child("×")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        let id = del_id.clone();
                                        if this.rule_editing.as_deref() == Some(id.as_str()) {
                                            this.clear_rule_form(cx);
                                        }
                                        this.set(cx, move |n| {
                                            n.settings.rules.retain(|r| r.id != id);
                                        });
                                        cx.notify();
                                    })),
                            ),
                    ),
                );
            }
        }

        vec![
            group(
                t,
                Some(if is_editing {
                    "Редактирование правила"
                } else {
                    "Новое правило"
                }),
                vec![create_card],
            ),
            group(t, Some("Активные правила"), list_rows),
        ]
    }

    fn calendar_tab(&mut self, t: &Theme, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let hover = t.hover;
        let lead_mins = self.cal_prefs.lead_mins;
        let lead_row = row(
            t,
            &t!("extras-calendar-lead"),
            "Для всплывающего окна с кнопкой «Подключиться»",
            div()
                .flex()
                .items_center()
                .gap(dp(4.))
                .children([1u32, 2, 5, 10].into_iter().map(|m| {
                    let active = lead_mins == m;
                    div()
                        .id(("cal-lead", m as usize))
                        .px(dp(9.))
                        .h(dp(26.))
                        .rounded(dp(7.))
                        .border_1()
                        .border_color(if active { t.violet } else { t.border })
                        .bg(if active {
                            t.violet.opacity(0.14)
                        } else {
                            t.surface
                        })
                        .hover(move |s| if active { s } else { s.bg(hover) })
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .text_size(dp(12.))
                        .text_color(if active { t.violet } else { t.text2 })
                        .child(format!("{m} мин"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.cal_prefs.lead_mins = m;
                            crate::calendar_prefs::save(&this.cal_prefs);
                            cx.notify();
                        }))
                })),
        );

        let cur_sound = self.cal_prefs.meeting_sound.clone();
        let sounds = [
            ("Glass", "Glass"),
            ("Ping", "Ping"),
            ("Pop", "Pop"),
            ("Submarine", "Submarine"),
            ("", "Без звука"),
        ];
        let sound_row = row(
            t,
            &t!("extras-calendar-sound"),
            "",
            div()
                .flex()
                .items_center()
                .gap(dp(4.))
                .children(sounds.into_iter().enumerate().map(|(i, (val, label))| {
                    let active = cur_sound == val;
                    let val_s = val.to_string();
                    div()
                        .id(("cal-sound", i))
                        .px(dp(8.))
                        .h(dp(26.))
                        .rounded(dp(7.))
                        .border_1()
                        .border_color(if active { t.violet } else { t.border })
                        .bg(if active {
                            t.violet.opacity(0.14)
                        } else {
                            t.surface
                        })
                        .hover(move |s| if active { s } else { s.bg(hover) })
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .text_size(dp(11.5))
                        .text_color(if active { t.violet } else { t.text2 })
                        .child(label)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.cal_prefs.meeting_sound = val_s.clone();
                            crate::calendar_prefs::save(&this.cal_prefs);
                            crate::meeting_alert::play_sound_named(&val_s);
                            cx.notify();
                        }))
                })),
        );

        let mut cal_rows: Vec<AnyElement> = Vec::new();
        if self.cal_sources.is_empty() {
            cal_rows.push(
                div()
                    .p(dp(14.))
                    .text_size(dp(12.5))
                    .text_color(t.text3)
                    .child("Нет доступных календарей (проверьте разрешение macOS для Nimbra)")
                    .into_any_element(),
            );
        } else {
            for (i, src) in self.cal_sources.clone().into_iter().enumerate() {
                let visible = !self.cal_prefs.hidden_calendars.contains(&src.id);
                let dot = src
                    .color
                    .as_deref()
                    .and_then(crate::theme::hex_color)
                    .unwrap_or(t.violet);
                let cal_id = src.id.clone();
                cal_rows.push(row_with(
                    t,
                    div()
                        .flex()
                        .items_center()
                        .gap(dp(8.))
                        .child(div().size(dp(8.)).rounded_full().bg(dot))
                        .child(
                            div()
                                .text_size(dp(13.))
                                .font_weight(FontWeight::MEDIUM)
                                .child(src.title),
                        )
                        .into_any_element(),
                    "",
                    switch(t, visible)
                        .id(("cal-vis", i))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(pos) = this
                                .cal_prefs
                                .hidden_calendars
                                .iter()
                                .position(|x| x == &cal_id)
                            {
                                this.cal_prefs.hidden_calendars.remove(pos);
                            } else {
                                this.cal_prefs.hidden_calendars.push(cal_id.clone());
                            }
                            crate::calendar_prefs::save(&this.cal_prefs);
                            cx.notify();
                        })),
                ));
            }
        }

        let mut groups = vec![
            group(t, Some("Оповещения о созвонах"), vec![lead_row, sound_row]),
            group(t, Some(&t!("extras-calendar-visible")), cal_rows),
        ];

        // Exchange Out-of-Office (Auto-reply) section when an EWS account is configured.
        let ews_acc = {
            let n = self.owner.read(cx);
            n.settings
                .accounts
                .iter()
                .find(|a| a.kind() == nimbra_core::accounts::Kind::Ews)
                .map(|a| (a.id.clone(), a.email.clone(), n.client_for(Some(&a.id))))
        };
        if let Some((ews_id, ews_email, Some(client))) = ews_acc {
            if self.oof_loaded_for.as_deref() != Some(ews_id.as_str()) {
                self.oof_loaded_for = Some(ews_id.clone());
                let c = client.clone();
                cx.spawn(async move |this, cx| {
                    let loaded = cx
                        .background_executor()
                        .spawn(async move { c.out_of_office() })
                        .await;
                    let _ = this.update(cx, |this, cx| {
                        if let Ok(Some(oof)) = loaded {
                            this.oof_enabled = oof.enabled;
                            this.oof_text.update(cx, |inp, cx| {
                                inp.set(oof.internal_reply, usize::MAX, cx)
                            });
                            cx.notify();
                        }
                    });
                })
                .detach();
            }
            let c_save = client.clone();
            let oof_card = div()
                .p(dp(14.))
                .flex()
                .flex_col()
                .gap(dp(10.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .text_size(dp(13.))
                                .font_weight(FontWeight::MEDIUM)
                                .child(format!("{} ({ews_email})", t!("extras-oof-enabled"))),
                        )
                        .child(
                            switch(t, self.oof_enabled)
                                .id("oof-toggle")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.oof_enabled = !this.oof_enabled;
                                    cx.notify();
                                })),
                        ),
                )
                .child(
                    div()
                        .w_full()
                        .h(dp(34.))
                        .px(dp(10.))
                        .rounded(dp(8.))
                        .bg(t.surface)
                        .border_1()
                        .border_color(t.border)
                        .flex()
                        .items_center()
                        .text_size(dp(13.))
                        .child(self.oof_text.clone()),
                )
                .children(self.oof_status.clone().map(|s| {
                    div().text_size(dp(12.)).text_color(t.text2).child(s)
                }))
                .child(
                    button(t, ButtonKind::Primary, &t!("extras-oof-save"), None)
                        .id("oof-save-btn")
                        .press_soft()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let text = this.oof_text.read(cx).text().trim().to_string();
                            let oof = nimbra_core::mail::OutOfOffice {
                                enabled: this.oof_enabled,
                                internal_reply: text.clone(),
                                external_reply: text,
                            };
                            let client = c_save.clone();
                            this.oof_status = Some("Сохраняю на Exchange…".into());
                            cx.notify();
                            cx.spawn(async move |this, cx| {
                                let res = cx
                                    .background_executor()
                                    .spawn(async move { client.set_out_of_office(&oof) })
                                    .await;
                                let _ = this.update(cx, |this, cx| {
                                    this.oof_status = Some(match res {
                                        Ok(true) => "Автоответ сохранён на Exchange".into(),
                                        Ok(false) => "Сервер не поддерживает автоответ".into(),
                                        Err(e) => format!("Ошибка сохранения: {e}").into(),
                                    });
                                    cx.notify();
                                });
                            })
                            .detach();
                        })),
                )
                .into_any_element();
            groups.push(group(t, Some(&t!("extras-oof-title")), vec![oof_card]));
        }

        groups
    }

    fn privacy(&mut self, t: &Theme, cx: &mut Context<Self>) -> Vec<AnyElement> {
        if self.blocked_page {
            return self.blocked_senders(t, cx);
        }
        let armed = self.is_armed("clear");
        let clear_detail = if super::apple_contacts::ON_THIS_SYSTEM && self.owner.read(cx).apple.on
        {
            t!("settings-clear-detail-contacts")
        } else {
            t!("settings-clear-detail")
        };
        let counting = self.owner.read(cx).settings.usage_counts;
        let usage_row = self.toggle(
            t,
            "usage-counts",
            &t!("settings-usage-counts"),
            &t!("settings-usage-counts-detail"),
            counting,
            cx,
            |n| n.settings.usage_counts = !n.settings.usage_counts,
        );
        // How far back every account's mail is kept here (and downloaded, in the
        // background); an account's page can keep its own.
        let keep_row = {
            let owner = self.owner.read(cx);
            let (keep, several) = (owner.settings.keep_mail, owner.settings.accounts.len() > 1);
            let (hint, bar) = owner.kept_hint_all();
            let detail = if several {
                t!("settings-keep-mail-every").to_string()
            } else {
                String::new()
            };
            self.keep_mail_row(t, "keep-mail", None, keep, &detail, &hint, bar, cx)
        };
        let fact = |name: &'static str, title: &str, text: &str| {
            div()
                .flex()
                .gap(dp(12.))
                .px(dp(16.))
                .py(dp(12.))
                // Level with the title's 18pt line.
                .child(div().pt(dp(1.)).child(icon(name, 16., t.violet)))
                .child(
                    div()
                        .flex_1()
                        .min_w(dp(0.))
                        .flex()
                        .flex_col()
                        .gap(dp(2.))
                        .child(
                            div()
                                .font_weight(FontWeight::MEDIUM)
                                .child(title.to_string()),
                        )
                        .child(meta(text.to_string(), t.text3)),
                )
                .into_any_element()
        };
        let contacts = if super::apple_contacts::ON_THIS_SYSTEM {
            self.apple_contacts(t, cx)
        } else {
            Vec::new()
        };
        // Every account's mail on this device, on the drive it is on (once measured).
        let accounts = self.owner.read(cx).settings.accounts.len() as u64;
        let used_row = (accounts > 0)
            .then(|| self.usage(cx))
            .flatten()
            .and_then(|usage| {
                let drive = usage.drive?;
                let bytes = usage.bytes();
                let size = crate::storage::size(bytes);
                Some(storage_row(
                    t,
                    &t!("settings-used"),
                    &t!(
                        "settings-used-detail",
                        accounts = accounts,
                        messages = messages(usage.messages())
                    ),
                    &size,
                    storage_parts(
                        t,
                        (
                            bytes,
                            t!("settings-storage-nimbra", size = size.as_str()).to_string(),
                        ),
                        None,
                        drive,
                    ),
                ))
            });
        let mail_here = t!("settings-mail-here");
        let mut out = vec![group(
            t,
            Some(&mail_here),
            [keep_row]
                .into_iter()
                .chain(used_row)
                .chain([row(
                    t,
                    &t!("settings-clear"),
                    &clear_detail,
                    button(
                        t,
                        ButtonKind::Secondary,
                        &if armed {
                            t!("settings-clear-armed")
                        } else {
                            t!("settings-clear-all-button")
                        },
                        None,
                    )
                    .id("clear-store")
                    .stop(self.stops.get("clear-store", cx), t)
                    .press_soft()
                    .when(armed, |d| d.text_color(t.rose))
                    .on_click(cx.listener(|this, _, _, cx| {
                        if this.arm("clear", cx) {
                            this.owner.update(cx, |n, cx| n.clear_local_mail(cx));
                            this.forget_usage();
                        }
                    })),
                )])
                .collect(),
        )];
        out.extend(contacts);
        out.push(self.blocked_row(t, cx));
        out.push(self.picture_privacy(t, cx));
        out.extend([
            group(
                t,
                None,
                vec![
                    fact(
                        "lock",
                        &t!("settings-fact-encrypted"),
                        &t!("settings-fact-encrypted-detail"),
                    ),
                    fact(
                        "key",
                        &t!("settings-fact-sign-ins"),
                        &t!("settings-fact-sign-ins-detail"),
                    ),
                    fact(
                        "mail",
                        &t!("settings-fact-scopes"),
                        &t!("settings-fact-scopes-detail"),
                    ),
                    fact(
                        "eye",
                        &t!("settings-fact-safe"),
                        &t!("settings-fact-safe-detail"),
                    ),
                ],
            ),
            group(t, None, vec![usage_row]),
        ]);
        out
    }

    fn shortcuts(
        &mut self,
        t: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        use crate::shortcuts::{self, Section, TABLE};
        // The keyboard went elsewhere (a click outside the row): typing a key is over. Only
        // once it had arrived: a focus asked for while drawing comes a frame later.
        let focused = self.record_focus.is_focused(window);
        if self.record.is_some() && self.record_held && !focused {
            self.end_record(cx);
        }
        self.record_held = self.record.is_some() && focused;
        let now = shortcuts::current();
        // Typed in the search field: actions whose name has every word, in any order.
        let query = self.sc_search.read(cx).text().trim().to_lowercase();
        let words: Vec<&str> = query.split_whitespace().collect();
        let found = |s: &crate::shortcuts::Shortcut| {
            let name = s.name().to_lowercase();
            words.iter().all(|w| name.contains(w))
        };
        let mut out: Vec<AnyElement> = Section::ALL
            .iter()
            .filter_map(|section| {
                let rows: Vec<_> = TABLE
                    .iter()
                    .enumerate()
                    .filter(|(_, s)| s.section == *section && found(s))
                    .collect();
                if rows.is_empty() {
                    return None;
                }
                let count = rows.len();
                let rows = rows
                    .into_iter()
                    .enumerate()
                    .map(|(n, (i, s))| self.shortcut_row(t, i, s, &now, n + 1 == count, cx))
                    .collect();
                Some(group(t, Some(&section.title()), rows))
            })
            .collect();
        // Nothing by that name: said in a card like the lists, so the page keeps its shape.
        if out.is_empty() {
            out.push(group(
                t,
                None,
                vec![
                    div()
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap(dp(6.))
                        .px(dp(16.))
                        .py(dp(28.))
                        .child(icon("search", 20., t.text3))
                        .child(
                            div()
                                .mt(dp(4.))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(t.text)
                                .child(t!("settings-shortcuts-no-match")),
                        )
                        .child(meta(
                            t!("settings-shortcuts-no-match-detail", query = &query),
                            t.text3,
                        ))
                        .into_any_element(),
                ],
            ));
        }
        let (base, changed_count) = shortcuts::Preset::nearest(&shortcuts::current());
        let searching = !words.is_empty();
        out.insert(
            0,
            div()
                .flex()
                .items_center()
                .gap(dp(12.))
                // Finds actions by name, framed as Settings' other fields are.
                .child(
                    div()
                        .flex_1()
                        .min_w(dp(0.))
                        .flex()
                        .items_center()
                        .gap(dp(8.))
                        // The size of every text field (Add account's).
                        .h(dp(40.))
                        .px(dp(12.))
                        .rounded(dp(10.))
                        .bg(t.hover)
                        .border_1()
                        .border_color(t.border)
                        .text_size(dp(14.))
                        .child(icon("search", 15., t.text3))
                        .child(div().flex_1().min_w(dp(0.)).child(self.sc_search.clone()))
                        .relative()
                        .child(
                            self.stops
                                .reveal_for(&self.sc_search.read(cx).focus_handle(cx)),
                        )
                        .when(searching, |d| {
                            d.child(
                                div()
                                    .id("sc-search-clear")
                                    .stop(self.stops.get("sc-search-clear", cx), t)
                                    .flex()
                                    .flex_none()
                                    .items_center()
                                    .justify_center()
                                    .size(dp(20.))
                                    .rounded(dp(5.))
                                    .cursor_pointer()
                                    .hover({
                                        let hover = t.selected;
                                        move |d| d.bg(hover)
                                    })
                                    .tooltip(tip(t.dark, t!("settings-shortcuts-search-clear"), ""))
                                    .child(icon("x", 12., t.text3))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.sc_search.update(cx, |input, cx| {
                                            input.set(String::new(), 0, cx)
                                        });
                                        cx.notify();
                                    })),
                            )
                        }),
                )
                .into_any_element(),
        );
        out.insert(
            1,
            div()
                .px(dp(4.))
                .mt(dp(-8.))
                .child(meta(t!("settings-shortcuts-how"), t.text3))
                .into_any_element(),
        );
        // Above the search: the keys to start from, Nimbra's or another mail app's.
        if !searching {
            out.insert(0, group(t, None, vec![self.preset_row(t, cx)]));
        }
        // At the end of the page: every shortcut back as it came.
        out.push(
            div()
                .flex()
                .child(
                    // Asks first; with nothing changed there is nothing to reset.
                    button(
                        t,
                        ButtonKind::Secondary,
                        &t!("settings-shortcuts-reset-all"),
                        None,
                    )
                    .id("reset-shortcuts")
                    .stop(self.stops.get("reset-shortcuts", cx), t)
                    .press(t)
                    .when(changed_count == 0, |d| d.opacity(0.5).cursor_default())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if changed_count > 0 {
                            this.reset_to = base;
                            this.confirm_reset_shortcuts = true;
                            this.dialog_return = Some(this.stops.handle("reset-shortcuts", cx));
                            this.pending_focus = Some(this.dialog_focus.clone());
                            cx.notify();
                        }
                    })),
                )
                .into_any_element(),
        );
        out
    }

    /// One action's row: its name, its keys (click to type new ones), a reset when they
    /// are not its own, and under it the question or refusal about a key typed for it.
    fn shortcut_row(
        &self,
        t: &Theme,
        i: usize,
        s: &'static crate::shortcuts::Shortcut,
        now: &crate::shortcuts::Overrides,
        last: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        use crate::shortcuts;
        let id = s.id;
        let recording = self.record.as_ref().filter(|r| r.id == id);
        let keys = shortcuts::keys_in(now, s);
        let caps = shortcuts::compact(&keys);
        // The keys sit in a field of their own, one shape whatever it holds: the keys, "No
        // key", or the key being typed (violet). Same border in every state, so nothing jumps.
        let field = |border: Hsla| {
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(dp(6.))
                .min_h(dp(28.))
                .px(dp(6.))
                .rounded(dp(8.))
                .border_1()
                .border_color(border)
                .bg(t.hover)
        };
        let keys_area: AnyElement = match recording {
            // The key typed so far shows as it will be kept (a second letter in a moment
            // makes it two steps, G then I).
            Some(record) => match &record.first {
                Some(first) => field(t.violet)
                    .bg(t.selected)
                    .child(kbd(t, &shortcuts::glyph(first)))
                    .into_any_element(),
                None => field(t.violet)
                    .bg(t.selected)
                    .px(dp(10.))
                    .child(meta(t!("settings-shortcuts-type"), t.text))
                    .into_any_element(),
            },
            None => {
                let strong = t.border_strong;
                field(t.border)
                    .id(("sc-keys", i))
                    .stop(self.stops.get(keys_stop(id), cx), t)
                    .cursor_pointer()
                    .hover(move |d| d.border_color(strong))
                    .press(t)
                    .when(caps.is_empty(), |d| {
                        d.px(dp(10.))
                            .child(meta(t!("settings-shortcuts-no-key"), t.faint))
                    })
                    .children(caps.iter().enumerate().flat_map(|(n, cap)| {
                        let slash =
                            (n > 0).then(|| meta("/".to_string(), t.text3).into_any_element());
                        slash
                            .into_iter()
                            .chain(std::iter::once(kbd(t, cap).into_any_element()))
                    }))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.start_record(id, window, cx);
                    }))
                    .into_any_element()
            }
        };
        let changed = shortcuts::changed(now, id) && recording.is_none();
        let line = div()
            .flex()
            .items_center()
            .gap(dp(8.))
            .min_h(dp(48.))
            .px(dp(16.))
            .py(dp(8.))
            .child(div().flex_1().text_color(t.text2).child(s.name()))
            .when(changed, |d| {
                let back = shortcuts::compact(&shortcuts::defaults(id)).join(" / ");
                d.child(
                    icon_button(t, "reload")
                        .size(dp(28.))
                        .id(("sc-reset", i))
                        .stop(self.stops.get(("sc-reset", i), cx), t)
                        .press(t)
                        .tooltip(tip(t.dark, t!("settings-shortcuts-reset-one"), back))
                        .on_click(cx.listener(move |this, _, _, cx| this.reset_one(id, cx))),
                )
            })
            .child(keys_area);
        let ask = self.ask.as_ref().filter(|a| a.id == id).map(|ask| {
            let key = ask
                .keys
                .iter()
                .map(|k| shortcuts::glyph(k))
                .collect::<Vec<_>>()
                .join(" / ");
            let all: Vec<SharedString> = ask
                .losers
                .iter()
                .filter_map(|l| shortcuts::find(l))
                .map(|l| l.name())
                .collect();
            // Two names at most, then how many more: G alone is the start of every Go to.
            let names = match all.as_slice() {
                [one] => one.to_string(),
                [one, two] => t!("settings-shortcuts-two", one = one, two = two).to_string(),
                [one, two, rest @ ..] => t!(
                    "settings-shortcuts-more",
                    one = one,
                    two = two,
                    n = rest.len()
                )
                .to_string(),
                [] => String::new(),
            };
            let question = if ask.reset {
                t!("settings-shortcuts-take-back", key = &key, names = &names)
            } else {
                t!(
                    "settings-shortcuts-replace-question",
                    key = &key,
                    names = &names
                )
            };
            // A band across the card, its words in line with the row's name; under the
            // card's last row it follows the card's rounded corners.
            div()
                .flex()
                .items_center()
                .gap(dp(10.))
                .px(dp(16.))
                .py(dp(10.))
                .when(last, |d| d.rounded_b(dp(13.)))
                .bg(t.selected)
                // The words wrap within the row; the buttons keep their size.
                .child(
                    div()
                        .flex_1()
                        .min_w(dp(0.))
                        .text_color(t.text)
                        .child(question),
                )
                // Cancel (✕) and Replace (✓), as icons, each named by its tooltip.
                .child(
                    // Framed as the secondary buttons are.
                    div()
                        .id(("sc-cancel", i))
                        .stop(self.stops.get(("sc-cancel", i), cx), t)
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_center()
                        .size(dp(30.))
                        .rounded(dp(8.))
                        .cursor_pointer()
                        .bg(t.hover)
                        .border_1()
                        .border_color(t.border_strong)
                        .hover({
                            let (selected, strong) = (t.selected, t.border_strong);
                            move |d| d.bg(selected).border_color(strong)
                        })
                        .press(t)
                        .child(icon("x", 15., t.text))
                        .tooltip(tip(t.dark, t!("settings-cancel"), ""))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.ask = None;
                            cx.notify();
                        })),
                )
                .child(
                    div()
                        .id(("sc-replace", i))
                        .stop(self.stops.get(("sc-replace", i), cx), t)
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_center()
                        .size(dp(30.))
                        .rounded(dp(8.))
                        .cursor_pointer()
                        .bg(crate::ui::primary_fill(0.))
                        .hover(|d| d.bg(crate::ui::primary_fill(1.)))
                        .press_soft()
                        .child(icon("done", 16., gpui::white()))
                        .tooltip(tip(t.dark, t!("settings-shortcuts-replace"), ""))
                        .on_click(cx.listener(|this, _, _, cx| this.confirm_ask(cx))),
                )
        });
        let refused = self
            .refused
            .as_ref()
            .filter(|(r, _)| *r == id)
            .map(|(_, why)| {
                div()
                    .mx(dp(16.))
                    .mb(dp(10.))
                    .child(meta(why.to_string(), t.rose))
            });
        div()
            .flex()
            .flex_col()
            .child(line)
            .children(ask)
            .children(refused)
            .into_any_element()
    }

    /// Starts typing a key for `id`: the app's keys are let go meanwhile, so ⌘R or E is
    /// taken as the new key rather than done.
    fn start_record(&mut self, id: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        self.ask = None;
        self.refused = None;
        self.record = Some(Record { id, first: None });
        self.last_record = Some(id);
        self.record_epoch += 1;
        cx.clear_key_bindings();
        window.focus(&self.record_focus, cx);
        cx.notify();
    }

    /// After a key was typed for a shortcut (or Escape): its keys field has the keyboard again.
    fn keys_back(&mut self, cx: &mut Context<Self>) {
        if let Some(id) = self.last_record {
            self.pending_focus = Some(self.stops.handle(keys_stop(id), cx));
        }
    }

    /// Stops typing a key, if one is being typed, and binds the app's keys again.
    fn end_record(&mut self, cx: &mut Context<Self>) {
        if self.record.take().is_some() {
            self.record_epoch += 1;
            crate::apply_shortcuts(cx);
            cx.notify();
        }
    }

    /// A key pressed while one is being typed.
    fn record_key(&mut self, keystroke: &gpui::Keystroke, cx: &mut Context<Self>) {
        use crate::shortcuts;
        let Some(record) = self.record.clone() else {
            return;
        };
        let m = keystroke.modifiers;
        let plain = !m.platform && !m.control && !m.alt && !m.function;
        if plain && !m.shift && keystroke.key == "escape" {
            self.end_record(cx);
            self.keys_back(cx);
            return;
        }
        let Some(step) = shortcuts::normalize(&keystroke.unparse(crate::shortcuts::OS)) else {
            return;
        };
        let needs_chord = shortcuts::find(record.id).is_some_and(shortcuts::needs_chord);
        match record.first {
            // G, then I: the second step of a two-step key.
            Some(first) if plain => self.commit_key(record.id, format!("{first} {step}"), cx),
            // A plain letter may start a two-step key: it waits a moment for a second.
            None if plain && !needs_chord => {
                self.record = Some(Record {
                    id: record.id,
                    first: Some(step),
                });
                self.record_epoch += 1;
                let epoch = self.record_epoch;
                cx.spawn(async move |this, cx| {
                    cx.background_executor()
                        .timer(std::time::Duration::from_millis(800))
                        .await;
                    this.update(cx, |this, cx| {
                        if this.record_epoch == epoch
                            && let Some(Record {
                                id,
                                first: Some(first),
                            }) = this.record.clone()
                        {
                            this.commit_key(id, first, cx);
                        }
                    })
                    .ok();
                })
                .detach();
                cx.notify();
            }
            _ => self.commit_key(record.id, step, cx),
        }
    }

    /// The key typed for `id`: given at once, asked about when another action has it, or
    /// refused when it cannot be one.
    fn commit_key(&mut self, id: &'static str, key: String, cx: &mut Context<Self>) {
        use crate::shortcuts::{self, Taken};
        self.end_record(cx);
        self.keys_back(cx);
        let Some(shortcut) = shortcuts::find(id) else {
            return;
        };
        if !shortcuts::fits(shortcut, &key) {
            self.refused = Some((id, t!("settings-shortcuts-needs-chord")));
            cx.notify();
            return;
        }
        let now = shortcuts::current();
        match shortcuts::taken(&now, id, &key, &crate::fixed_keys()) {
            Taken::Fixed(name) => {
                self.refused = Some((
                    id,
                    t!(
                        "settings-shortcuts-fixed",
                        key = shortcuts::glyph(&key),
                        name = name
                    ),
                ));
                cx.notify();
            }
            Taken::Used(losers) => {
                self.ask = Some(Ask {
                    id,
                    keys: vec![key],
                    losers,
                    reset: false,
                });
                cx.notify();
            }
            Taken::Free | Taken::Own => {
                let next = shortcuts::replace(&now, id, &key);
                self.apply_shortcuts(next, cx);
            }
        }
    }

    /// Reset on a row: its own keys again, asking first when another action has one now.
    fn reset_one(&mut self, id: &'static str, cx: &mut Context<Self>) {
        use crate::shortcuts;
        self.refused = None;
        let now = shortcuts::current();
        let keys = shortcuts::defaults(id);
        let losers = shortcuts::losers(&now, id, &keys);
        if losers.is_empty() {
            self.ask = None;
            self.apply_shortcuts(shortcuts::reset_taking(&now, id), cx);
        } else {
            self.ask = Some(Ask {
                id,
                keys,
                losers,
                reset: true,
            });
            cx.notify();
        }
    }

    /// Replace (or take back) in the question: the key moves, and the other actions lose it.
    fn confirm_ask(&mut self, cx: &mut Context<Self>) {
        use crate::shortcuts;
        let Some(ask) = self.ask.take() else {
            return;
        };
        let now = shortcuts::current();
        let next = if ask.reset {
            shortcuts::reset_taking(&now, ask.id)
        } else {
            shortcuts::replace(&now, ask.id, &ask.keys[0])
        };
        self.apply_shortcuts(next, cx);
    }

    /// Puts `next` in effect: kept on this Mac, bound, in the menu bar, and shown in the
    /// main window (the ? sheet, tooltips).
    fn apply_shortcuts(&mut self, next: crate::shortcuts::Overrides, cx: &mut Context<Self>) {
        crate::shortcuts::set_current(next);
        cx.background_spawn(async { crate::shortcuts::save() })
            .detach();
        crate::apply_shortcuts(cx);
        self.owner.update(cx, |_, cx| cx.notify());
        cx.notify();
    }

    fn about(&mut self, t: &Theme, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let n = self.owner.read(cx);
        let (update_ready, update_available, update_checking, update_status) = (
            n.update_ready.clone(),
            n.update_available.clone(),
            n.update_checking,
            n.update_status.clone(),
        );
        vec![
            div()
                .flex()
                .flex_col()
                .items_center()
                .gap(dp(14.))
                .child(
                    div()
                        .size(dp(ABOUT_ICON))
                        // The glow follows the icon's own shape, which the image brings.
                        .rounded(dp(ABOUT_ICON / 4.))
                        .shadow(vec![shadow(
                            c(crate::theme::primary().0, 0.45),
                            14.,
                            40.,
                            -6.,
                        )])
                        // The icon as macOS shows it in the same appearance.
                        .child(
                            gpui::img(if t.dark {
                                APP_ICON_DARK.clone()
                            } else {
                                APP_ICON.clone()
                            })
                            .size_full(),
                        ),
                )
                .child(serif("Nimbra", 44., t.text))
                .child(meta(
                    // The version, and what the last check for a new one found.
                    match &update_status {
                        Some(status) => t!(
                            "settings-about-version-status",
                            version = env!("CARGO_PKG_VERSION"),
                            status = status.to_string()
                        ),
                        None => t!(
                            "settings-about-version",
                            version = env!("CARGO_PKG_VERSION")
                        ),
                    },
                    t.text3,
                ))
                .child(
                    div()
                        .flex()
                        .gap(dp(8.))
                        .pt(dp(4.))
                        // Check for a new version now, or restart into the one that is ready.
                        .child(match &update_ready {
                            Some(_) => crate::ui::glow(
                                button(t, ButtonKind::Primary, &t!("settings-about-restart"), None)
                                    .id("about-update")
                                    .stop(self.stops.get("about-update", cx), t)
                                    .press_soft()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.owner.update(cx, |n, cx| n.restart_to_update(cx));
                                    })),
                                "about-update",
                                true,
                            )
                            .into_any_element(),
                            // Linux: the system installs the newer version, once asked to.
                            None if update_available.is_some() => crate::ui::glow(
                                button(
                                    t,
                                    ButtonKind::Primary,
                                    &if update_checking {
                                        t!("settings-about-updating")
                                    } else {
                                        t!("settings-about-update-now")
                                    },
                                    None,
                                )
                                .id("about-update")
                                .stop(self.stops.get("about-update", cx), t)
                                .press_soft()
                                .when(update_checking, |b| b.opacity(0.6))
                                .on_click(cx.listener(
                                    |this, _, _, cx| {
                                        this.owner.update(cx, |n, cx| n.install_update(cx));
                                    },
                                )),
                                "about-update",
                                !update_checking,
                            )
                            .into_any_element(),
                            None => button(
                                t,
                                ButtonKind::Secondary,
                                &if update_checking {
                                    t!("settings-about-checking")
                                } else {
                                    t!("settings-about-check")
                                },
                                None,
                            )
                            .id("about-update")
                            .stop(self.stops.get("about-update", cx), t)
                            .press_soft()
                            .when(update_checking, |b| b.opacity(0.6))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.owner.update(cx, |n, cx| n.check_for_updates(cx));
                            }))
                            .into_any_element(),
                        })
                        .child(
                            button(
                                t,
                                ButtonKind::Secondary,
                                &t!("settings-about-website"),
                                None,
                            )
                            .id("about-homepage")
                            .stop(self.stops.get("about-homepage", cx), t)
                            .press_soft()
                            .on_click(|_, _, cx| cx.open_url(HOMEPAGE)),
                        ),
                )
                // The site's policies, as small links.
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(dp(8.))
                        .text_size(dp(12.))
                        .text_color(t.text3)
                        .child(about_link(
                            t,
                            "about-privacy",
                            t!("settings-about-privacy"),
                            PRIVACY,
                            self.stops.get("about-privacy", cx),
                        ))
                        .child("·")
                        .child(about_link(
                            t,
                            "about-terms",
                            t!("settings-about-terms"),
                            TERMS,
                            self.stops.get("about-terms", cx),
                        ))
                        .child("·")
                        // A report to send when something is wrong.
                        .child({
                            let bright = t.text;
                            div()
                                .id("about-diagnostics")
                                .stop_text(self.stops.get("about-diagnostics", cx), t)
                                .cursor_pointer()
                                .hover(move |s| s.text_color(bright).underline())
                                .child(t!("settings-tab-diagnostics"))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.show(Tab::Diagnostics, None, cx)
                                }))
                        }),
                )
                .into_any_element(),
        ]
    }
}

/// A set of colours' name in Settings (`ThemeColors::name` is English).
fn colors_name(colors: Colors) -> SharedString {
    match colors {
        Colors::Nimbra => t!("settings-colors-nimbra"),
        Colors::Mono => t!("settings-colors-mono"),
        Colors::One => t!("settings-colors-one"),
        Colors::Nord => t!("settings-colors-nord"),
        Colors::JetBrains => t!("settings-colors-jetbrains"),
        Colors::Meridian => t!("settings-colors-meridian"),
        Colors::Custom => t!("settings-colors-custom"),
    }
}

/// The custom colours' names, in `theme::CUSTOM_ROLES` order.
fn custom_role_names() -> [SharedString; crate::theme::CUSTOM_ROLES] {
    [
        t!("settings-custom-background"),
        t!("settings-custom-text"),
        t!("settings-custom-sidebar"),
        t!("settings-custom-sidebar-text"),
        t!("settings-custom-accent"),
        t!("settings-custom-gradient-end"),
        t!("settings-custom-alert"),
        t!("settings-custom-star"),
        t!("settings-custom-done"),
    ]
}

/// WCAG's contrast ratio of two `0xRRGGBB` colours, from 1 to 21.
fn contrast(a: u32, b: u32) -> f32 {
    let luminance = |hex: u32| {
        let channel = |shift: u32| {
            let v = (hex >> shift & 0xff) as f32 / 255.;
            if v <= 0.03928 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * channel(16) + 0.7152 * channel(8) + 0.0722 * channel(0)
    };
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// A picture of the custom colours being edited, with what shows only now and then: the
/// loading bar moving, a selected row, a star, a done check, a reminder and Send.
fn custom_preview(th: &Theme, (from, to): (u32, u32)) -> Div {
    use crate::theme::{c, gradient};
    let line = |w: f32, color| bar(color).w(gpui::relative(w));
    let list_row = |selected: bool, w: f32, mark: AnyElement| {
        div()
            .flex()
            .items_center()
            .gap(dp(6.))
            .px(dp(8.))
            .py(dp(6.))
            .rounded(dp(6.))
            .when(selected, |d| d.bg(th.selected))
            .child(
                div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .gap(dp(4.))
                    .child(line(w, th.text))
                    .child(line(w * 0.8, th.text3)),
            )
            .child(mark)
    };
    let loading = div().relative().h(dp(2.)).overflow_hidden().child(
        div()
            .absolute()
            .top_0()
            .h_full()
            .w(gpui::relative(0.4))
            .bg(gradient(90., c(from, 0.), c(to, 1.)))
            .with_animation(
                "custom-loading",
                gpui::Animation::new(std::time::Duration::from_millis(1600)).repeat(),
                |bar, delta| bar.left(gpui::relative(delta * 1.4 - 0.4)),
            ),
    );
    div()
        .flex()
        .flex_1()
        .size_full()
        .rounded(dp(INNER))
        .overflow_hidden()
        .bg(th.surface)
        .text_size(dp(10.))
        .child({
            let side = th.in_sidebar();
            // A folder's icon and name, the icon in its tint or the plain colour.
            let item = |i: usize, w: f32| {
                div()
                    .flex()
                    .items_center()
                    .gap(dp(4.))
                    .px(dp(4.))
                    .child(
                        div()
                            .flex_none()
                            .size(dp(5.))
                            .rounded(dp(1.5))
                            .bg(side.label_tint(None, i)),
                    )
                    .child(line(w, side.text2))
            };
            div()
                .flex_none()
                .w(gpui::relative(0.28))
                // GPUI clips to a rectangle: its own outer corners are rounded to fit.
                .rounded_l(dp(INNER))
                .bg(side.sidebar)
                .border_r_1()
                .border_color(side.border)
                .flex()
                .flex_col()
                .gap(dp(7.))
                .px(dp(7.))
                .py(dp(10.))
                .child(
                    div()
                        .px(dp(4.))
                        .py(dp(4.))
                        .rounded(dp(5.))
                        .bg(side.selected)
                        .child(line(0.7, side.violet)),
                )
                .child(div().px(dp(4.)).child(line(0.6, side.text)))
                .child(item(0, 0.55))
                .child(item(1, 0.45))
                .child(item(2, 0.6))
        })
        .child(
            div()
                .flex_1()
                .min_w(dp(0.))
                .flex()
                .flex_col()
                .child(loading)
                .child(
                    div()
                        .flex_1()
                        .flex()
                        .flex_col()
                        .gap(dp(2.))
                        .p(dp(6.))
                        .child(list_row(
                            true,
                            0.7,
                            icon("star", 11., th.amber).into_any_element(),
                        ))
                        .child(list_row(
                            false,
                            0.6,
                            icon("done", 11., th.mint).into_any_element(),
                        ))
                        .child(list_row(
                            false,
                            0.65,
                            div()
                                .flex()
                                .items_center()
                                .gap(dp(3.))
                                .px(dp(5.))
                                .py(dp(2.))
                                .rounded_full()
                                .bg(th.rose.opacity(0.12))
                                .child(icon("bell", 10., th.rose))
                                .into_any_element(),
                        ))
                        .child(div().flex_1())
                        .child(
                            div().flex().justify_end().child(
                                div()
                                    .px(dp(12.))
                                    .py(dp(4.))
                                    .rounded(dp(6.))
                                    .bg(gradient(90., c(from, 1.), c(to, 1.)))
                                    .text_color(th.on_accent())
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(t!("settings-custom-send")),
                            ),
                        ),
                ),
        )
}

/// Why an address could not be added (`AliasRefused`'s own words are English).
fn alias_refused(refused: crate::settings::AliasRefused) -> SharedString {
    use crate::settings::AliasRefused;
    match refused {
        AliasRefused::NotAnAddress => t!("settings-addresses-not-an-address"),
        AliasRefused::OwnAddress => t!("settings-addresses-own-address"),
        AliasRefused::AlreadyThere => t!("settings-addresses-already-there"),
    }
}

/// Nimbra's site and its policies, linked from About.
const HOMEPAGE: &str = "https://nimbra.me";
const PRIVACY: &str = "https://nimbra.me/privacy";
const TERMS: &str = "https://nimbra.me/terms";

/// A small text link that opens `url` in the browser.
fn about_link(
    t: &Theme,
    id: &'static str,
    label: SharedString,
    url: &'static str,
    stop: super::settings_keys::Stop,
) -> impl IntoElement {
    let bright = t.text;
    div()
        .id(id)
        .stop_text(stop, t)
        .cursor_pointer()
        .hover(move |s| s.text_color(bright).underline())
        .child(label)
        .on_click(move |_, _, cx| cx.open_url(url))
}

/// How wide `text` is in the app's medium-weight sans at `size` points.
/// The radius of a picture inside its tile: the tile's 10 less its 2pt border.
const INNER: f32 = 8.;

/// A line of text, drawn as a rounded bar 4pt tall, in a picture of a setting.
fn bar(color: gpui::Hsla) -> Div {
    div().flex_none().h(dp(4.)).rounded_full().bg(color)
}

/// A picture of the window in the current theme: the sidebar, and the list's rows as
/// `look` lays them out, across the window with no split, else beside a conversation.
fn window_picture(t: &Theme, look: ListLook) -> Div {
    let ListLook {
        no_split,
        density,
        starred_first,
    } = look;
    // Beside the reading pane rows stay stacked, only closer together (`RowText`).
    let (lines, pad) = match density {
        Density::Default => (2, 6.),
        Density::Comfortable if no_split => (1, 6.),
        Density::Compact if no_split => (1, 3.),
        Density::Comfortable => (2, 4.),
        Density::Compact => (2, 2.),
    };
    let list = list_picture(t, lines, pad, starred_first);
    let content = if no_split {
        list
    } else {
        let reader = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w(dp(0.))
            .gap(dp(5.))
            .p(dp(8.))
            .child(bar(t.text2).w(dp(30.)).h(dp(5.)))
            .child(bar(t.border_strong).w_full())
            .child(bar(t.border_strong).w(gpui::relative(0.8)))
            .child(bar(t.border_strong).w(gpui::relative(0.9)));
        div()
            .flex()
            .child(
                list.flex_none()
                    .w(gpui::relative(0.45))
                    .border_r_1()
                    .border_color(t.border),
            )
            .child(reader)
    };
    div()
        .flex()
        .size_full()
        .rounded(dp(INNER))
        .overflow_hidden()
        .bg(t.surface)
        .child(
            div()
                .flex_none()
                .w(dp(22.))
                .h_full()
                .bg(t.sidebar)
                .border_r_1()
                .border_color(t.border),
        )
        .child(content.flex_1().min_w(dp(0.)))
}

/// Rows of the message list in a picture: `lines` of text each (one: the subject beside
/// the sender), `pad` above and below. Starred first, two starred rows go above the rest,
/// each part under its section's title.
fn list_picture(t: &Theme, lines: usize, pad: f32, starred_first: bool) -> Div {
    let row = |starred: bool| {
        let text = if lines == 1 {
            div()
                .flex()
                .flex_1()
                .items_center()
                .gap(dp(5.))
                .child(bar(t.text2).w(dp(16.)))
                .child(bar(t.border_strong).flex_1())
        } else {
            div()
                .flex()
                .flex_col()
                .flex_1()
                .gap(dp(3.))
                .child(bar(t.text2).w(dp(22.)))
                .child(bar(t.border_strong).w_full())
        };
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(dp(5.))
            .px(dp(7.))
            .py(dp(pad))
            .border_b_1()
            .border_color(t.border)
            .child(
                div()
                    .flex_none()
                    .size(dp(6.))
                    .rounded_full()
                    .bg(t.border_strong),
            )
            .child(text)
            .when(starred, |d| d.child(icon("star", 7., t.amber)))
    };
    let title = || {
        div()
            .flex_none()
            .px(dp(7.))
            .py(dp(4.))
            .child(bar(t.text2).w(dp(18.)))
    };
    let list = div().flex().flex_col().overflow_hidden();
    if starred_first {
        list.child(title())
            .children((0..2).map(|_| row(true)))
            .child(title())
            .children((0..8).map(|_| row(false)))
    } else {
        list.children((0..10).map(|_| row(false)))
    }
}

/// How wide `text` is drawn in the controls' medium sans at `size` (`app::text_width_in`).
/// How many of `count` tiles go in a row of `room` (design points) with `gap` between
/// them: the most that leaves each at least `least` wide, from the counts that split them
/// into rows of the same length (6 into 6, 3 or 2), or with the last one short by one (7
/// into 4 and 3), so the rows stay even; the fewest of those where none leaves enough.
fn per_row(count: usize, room: f32, gap: f32, least: f32) -> usize {
    let counts: Vec<usize> = (1..=count.max(1))
        .rev()
        .filter(|k| count.is_multiple_of(*k) || (count + 1).is_multiple_of(*k))
        .collect();
    counts
        .iter()
        .copied()
        .find(|&k| (room - gap * (k - 1) as f32) / k as f32 >= least)
        .unwrap_or(counts.last().copied().unwrap_or(1))
}

fn label_width(cx: &App, text: &str, size: f32) -> f32 {
    crate::app::text_width_in(text, size, crate::theme::SANS, FontWeight::MEDIUM, cx)
}

/// Running as Nimbra.app, which is what macOS registers handlers and defaults for; on
/// Linux, installed with its desktop file, which is what the desktop registers.
fn bundled() -> bool {
    #[cfg(target_os = "macos")]
    {
        crate::notify::available()
    }
    #[cfg(target_os = "linux")]
    {
        crate::freedesktop::installed()
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        false
    }
}

/// A source's name, and what it sends where.
fn source_words(source: nimbra_core::avatars::Source) -> (SharedString, SharedString) {
    use nimbra_core::avatars::Source;
    match source {
        Source::Apple => (
            t!("settings-apple-contacts"),
            t!("settings-source-apple-detail"),
        ),
        Source::Business => (
            t!("settings-source-business"),
            t!("settings-source-business-detail"),
        ),
        Source::Gravatar => (
            t!("settings-source-gravatar"),
            t!("settings-source-gravatar-detail"),
        ),
        Source::Website => (
            t!("settings-source-website"),
            t!("settings-source-website-detail"),
        ),
        Source::Google => (
            t!("settings-source-google"),
            t!("settings-source-google-detail"),
        ),
    }
}

/// A source of profile pictures being dragged to another place in Settings › Appearance,
/// and what follows the pointer meanwhile: its row.
#[derive(Clone)]
struct DraggedSource {
    id: String,
    /// Its row, which its card is (`glide::lifted`).
    look: crate::glide::Look,
    dark: bool,
}

impl crate::glide::Card for DraggedSource {
    fn card(
        &self,
        pose: crate::glide::Pose,
        _: gpui::Point<gpui::Pixels>,
        size: Option<gpui::Size<gpui::Pixels>>,
    ) -> AnyElement {
        lifted_row(&self.look, size, pose.lift, self.dark)
    }

    fn scales(&self) -> bool {
        false
    }
}

/// An account being dragged to another place in Settings › Accounts, and what follows the
/// pointer meanwhile: its row.
#[derive(Clone)]
struct DraggedAccount {
    id: String,
    /// Its row, which its card is (`glide::lifted`).
    look: crate::glide::Look,
    dark: bool,
}

impl crate::glide::Card for DraggedAccount {
    fn card(
        &self,
        pose: crate::glide::Pose,
        _: gpui::Point<gpui::Pixels>,
        size: Option<gpui::Size<gpui::Pixels>>,
    ) -> AnyElement {
        lifted_row(&self.look, size, pose.lift, self.dark)
    }

    fn scales(&self) -> bool {
        false
    }
}

/// A Settings row lifted off its card, in the window's type, rounded as the cards are.
fn lifted_row(
    look: &crate::glide::Look,
    size: Option<gpui::Size<gpui::Pixels>>,
    lift: f32,
    dark: bool,
) -> AnyElement {
    let t = Theme::of(dark);
    let row = div()
        .font_family(crate::theme::SANS)
        .text_size(dp(13.))
        .line_height(dp(18.))
        .text_color(t.text)
        .child(look());
    crate::glide::lifted(row.into_any_element(), size, 14., lift, &t)
}

/// Where an account's mail comes from, for the logo at the end of its row.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Provider {
    Gmail,
    Microsoft,
    Other,
}

/// The account's provider, and the words for its tooltip.
fn provider_of(account: &crate::settings::AccountRef) -> (Provider, String) {
    if let Some(server) = &account.jmap {
        return (Provider::Other, jmap_provider(server).into());
    }
    let Some(servers) = &account.servers else {
        return (Provider::Gmail, "Gmail".into());
    };
    let host = servers.imap.host.to_lowercase();
    if account.oauth.as_deref() == Some("microsoft")
        || host.ends_with("outlook.com")
        || host.ends_with("office365.com")
    {
        (Provider::Microsoft, "Microsoft · Outlook".into())
    } else if host == "imap.gmail.com" || host == "imap.googlemail.com" {
        (Provider::Gmail, "Gmail · IMAP".into())
    } else {
        (Provider::Other, format!("IMAP · {}", servers.imap.host))
    }
}

/// A JMAP account's provider, in words: Fastmail for Fastmail's session, else JMAP.
fn jmap_provider(server: &crate::jmap::Server) -> &'static str {
    if server.is_fastmail() {
        "Fastmail"
    } else {
        "JMAP"
    }
}

/// Gmail's "M" in its colours: a PNG made from `assets/gmail.svg`
/// (`rsvg-convert -w 64 assets/gmail.svg -o assets/gmail.png`), as GPUI draws an SVG
/// image with its red and blue swapped.
static GMAIL_LOGO: std::sync::LazyLock<std::sync::Arc<gpui::Image>> =
    std::sync::LazyLock::new(|| crate::ui::png(include_bytes!("../assets/gmail.png")));

/// The provider's logo, about `size` wide.
fn provider_logo(t: &Theme, kind: Provider, size: f32) -> AnyElement {
    match kind {
        Provider::Gmail => gpui::img(GMAIL_LOGO.clone())
            .w(dp(size))
            .h(dp(size * 0.75))
            .into_any_element(),
        // Microsoft's four squares.
        Provider::Microsoft => {
            let side = (size - 1.) / 2.;
            let square = |hex: u32| div().size(dp(side)).bg(c(hex, 1.));
            div()
                .flex()
                .flex_col()
                .gap(dp(1.))
                .child(
                    div()
                        .flex()
                        .gap(dp(1.))
                        .child(square(0xf25022))
                        .child(square(0x7fba00)),
                )
                .child(
                    div()
                        .flex()
                        .gap(dp(1.))
                        .child(square(0x00a4ef))
                        .child(square(0xffb900)),
                )
                .into_any_element()
        }
        Provider::Other => icon("mail", size, t.text2).into_any_element(),
    }
}

/// What the list of accounts under an account field picks.
#[derive(Clone, Copy, PartialEq)]
enum AccountPick {
    /// The account whose signatures Settings › Composing shows.
    Signatures,
    /// The account new messages are sent from (`Settings::default_account`).
    SendFrom,
    /// The account whose other addresses Settings › Composing shows.
    Addresses,
}

/// Gmail's settings, on the accounts tab, where "Send mail as" addresses are added.
/// The id of the signature picker of an account's `i`th alias (`alias_signatures`): made
/// once for each place, as the pickers keep their state by a `&'static str`.
fn alias_signature_id(i: usize) -> &'static str {
    static IDS: std::sync::Mutex<Vec<&'static str>> = std::sync::Mutex::new(Vec::new());
    let mut ids = IDS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    while ids.len() <= i {
        let id = format!("alias-sig-{}", ids.len());
        ids.push(Box::leak(id.into_boxed_str()));
    }
    ids[i]
}

const GMAIL_SEND_AS: &str = "https://mail.google.com/mail/u/0/#settings/accounts";

/// The add row's address placeholder for an account: a name at its domain.
fn alias_placeholder(email: &str) -> String {
    match email.rsplit_once('@') {
        Some((_, domain)) if !domain.trim().is_empty() => format!("name@{}", domain.trim()),
        _ => "name@example.com".to_string(),
    }
}

/// A choice's own `pick`, run with the option's index.
type OptionPick = std::rc::Rc<dyn Fn(&mut SettingsWindow, usize, &mut Context<SettingsWindow>)>;

/// Where a list field is in the window (left, bottom, width), set as it draws.
type ChoiceAnchorPlace = (f32, f32, f32);
type ChoiceAnchor = std::rc::Rc<std::cell::Cell<ChoiceAnchorPlace>>;

/// A row of a choice's list: its height, and what it has besides the label (its padding,
/// 8 a side, the check, 14, and the gap before it, 10, inside the list's own 4 and 1).
const OPTION_ROW: f32 = 32.;
const OPTION_ROW_CHROME: f32 = 2. * 8. + 10. + 14. + 2. * (4. + 1.);
/// The most rows a choice's list shows at once (the languages are more): the half row
/// shows it scrolls.
const MAX_OPTION_ROWS: f32 = 11.5;

/// What a list under a Settings field picks.
#[derive(Clone)]
enum ListPick {
    Account(AccountPick),
    Option(OptionPick),
}

/// The list under a field in Settings (an account field, or a choice too wide for its row):
/// a window of its own, like the menus, so it can hang over the signature editor (a native
/// view).
pub(super) struct AccountPicker {
    owner: gpui::WeakEntity<SettingsWindow>,
    pick: ListPick,
    accounts: Vec<super::menus::AccountChoice>,
    /// A choice's options (label, picked), when it lists those.
    options: Vec<(String, bool)>,
    dark: bool,
    /// The list's keyboard focus (taken as it opens), and the item ↑ and ↓ moved to.
    focus: FocusHandle,
    focused: bool,
    at: usize,
    /// The list's scroll, when it is taller than its window.
    scroll: gpui::ScrollHandle,
}

impl AccountPicker {
    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.owner
            .update(cx, |settings, _| settings.sig_picker = None)
            .ok();
        window.remove_window();
    }

    fn len(&self) -> usize {
        if matches!(self.pick, ListPick::Option(_)) {
            self.options.len()
        } else {
            self.accounts.len()
        }
    }

    /// ↑ or ↓: the item before or after the one marked.
    fn step(&mut self, by: isize, cx: &mut Context<Self>) {
        crate::ui::set_keyboard_focus(true);
        let last = self.len().saturating_sub(1) as isize;
        self.at = (self.at as isize + by).clamp(0, last) as usize;
        self.scroll.scroll_to_item(self.at);
        cx.notify();
    }

    /// The item at `i` picked (a click, or Return on the one marked), and the list closed.
    fn choose(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        match self.pick.clone() {
            ListPick::Option(pick) => {
                self.owner
                    .update(cx, |settings, cx| pick(settings, i, cx))
                    .ok();
            }
            ListPick::Account(pick) => {
                let Some(picked) = self.accounts.get(i).map(|a| a.id.clone()) else {
                    return;
                };
                self.owner
                    .update(cx, |settings, cx| match pick {
                        AccountPick::Signatures => settings.pick_account(picked, cx),
                        AccountPick::Addresses => settings.pick_alias_account(picked, cx),
                        AccountPick::SendFrom => settings
                            .owner
                            .update(cx, |n, cx| n.set_default_account(picked, cx)),
                    })
                    .ok();
            }
        }
        self.close(window, cx);
    }
}

impl Render for AccountPicker {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Every window draws at the interface zoom.
        crate::ui::apply_zoom(window);
        // The keys go to the list as it opens: ↑ ↓, Return, Escape.
        if !self.focused {
            self.focused = true;
            window.focus(&self.focus, cx);
        }
        let t = Theme::of(self.dark);
        let hover = t.hover;
        // The item ↑ and ↓ moved to, once the keyboard is in use.
        let marked = crate::ui::keyboard_focus().then_some(self.at);
        let rows: Vec<Stateful<Div>> = if matches!(self.pick, ListPick::Option(_)) {
            self.options
                .iter()
                .enumerate()
                .map(|(i, (label, on))| {
                    div()
                        .id(("picker-option", i))
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(dp(10.))
                        .h(dp(OPTION_ROW))
                        .px(dp(8.))
                        .rounded(dp(7.))
                        .cursor_pointer()
                        .hover(move |s| s.bg(hover))
                        .when(marked == Some(i), |d| d.bg(hover))
                        .press(&t)
                        .child(
                            div()
                                .flex_1()
                                .min_w(dp(0.))
                                .whitespace_nowrap()
                                .child(label.clone()),
                        )
                        .when(*on, |d| d.child(icon("done", 14., t.violet)))
                        .on_click(
                            cx.listener(move |this, _, window, cx| this.choose(i, window, cx)),
                        )
                })
                .collect()
        } else {
            self.accounts
                .iter()
                .enumerate()
                .map(|(i, account)| {
                    super::menus::account_row(&t, ("picker-account", i), account)
                        .when(marked == Some(i), |d| d.bg(hover))
                        .on_click(
                            cx.listener(move |this, _, window, cx| this.choose(i, window, cx)),
                        )
                })
                .collect()
        };
        super::menus::account_list(&t, &self.scroll, rows)
            .key_context("SettingsList")
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &ListUp, _, cx| this.step(-1, cx)))
            .on_action(cx.listener(|this, _: &ListDown, _, cx| this.step(1, cx)))
            .on_action(cx.listener(|this, _: &ListChoose, window, cx| {
                let at = this.at;
                this.choose(at, window, cx)
            }))
            .on_action(cx.listener(|this, _: &Dismiss, window, cx| this.close(window, cx)))
    }
}

/// One block of a signature's Preview: the reader's look, without its selection and links
/// (nothing in Settings opens a link), and images as placeholders.
fn preview_block(t: &Theme, block: &Block) -> AnyElement {
    let highlights: Vec<_> = block
        .spans
        .iter()
        .map(|span| {
            let style = gpui::HighlightStyle {
                font_weight: span.bold.then_some(FontWeight::SEMIBOLD),
                font_style: span.italic.then_some(gpui::FontStyle::Italic),
                color: span.link.is_some().then_some(t.violet),
                background_color: span.code.then_some(t.hover),
                underline: span.link.is_some().then(|| gpui::UnderlineStyle {
                    thickness: px(1.),
                    color: Some(t.violet.opacity(0.5)),
                    wavy: false,
                }),
                ..Default::default()
            };
            (span.range.clone(), style)
        })
        .collect();
    let text = || StyledText::new(block.text.clone()).with_highlights(highlights.clone());
    let element = match &block.kind {
        Kind::Paragraph => div().child(text()),
        Kind::Heading(level) => {
            let size = match level {
                1 => 20.,
                2 => 17.,
                _ => 15.,
            };
            div()
                .text_size(dp(size))
                .line_height(dp(size * 1.35))
                .font_weight(FontWeight::SEMIBOLD)
                .child(text())
        }
        Kind::Item { marker, depth } => div()
            .flex()
            .gap(dp(10.))
            .pl(dp(4. + 20. * *depth as f32))
            .child(
                div()
                    .flex_none()
                    .min_w(dp(14.))
                    .text_color(t.text3)
                    .child(marker.clone()),
            )
            .child(div().flex_1().min_w(dp(0.)).child(text())),
        Kind::Code => div()
            .font_family(crate::theme::MONO)
            .text_size(dp(12.5))
            .child(text()),
        Kind::Rule => div().h(dp(1.)).my(dp(6.)).bg(t.border),
        Kind::Image { src, .. } if let Some(image) = crate::signature_images::image(src) => {
            div().py(dp(2.)).child(
                gpui::img(image)
                    .max_w_full()
                    .max_h(dp(160.))
                    .object_fit(gpui::ObjectFit::ScaleDown),
            )
        }
        Kind::Image { alt, .. } => div()
            .flex()
            .items_center()
            .gap(dp(8.))
            .py(dp(2.))
            .text_size(dp(12.))
            .text_color(t.text3)
            .child(icon("image", 14., t.text3))
            .child(if alt.is_empty() {
                t!("settings-signature-image")
            } else {
                t!("settings-signature-image-alt", alt = alt)
            }),
    };
    if block.quote > 0 {
        div()
            .pl(dp(12.))
            .border_l_2()
            .border_color(t.border_strong)
            .text_color(t.text3)
            .child(element)
            .into_any_element()
    } else {
        element.into_any_element()
    }
}

#[cfg(test)]
mod provider_tests {
    use super::*;
    use crate::servers::{Security, Server, Servers};

    fn account(host: Option<&str>, oauth: Option<&str>) -> crate::settings::AccountRef {
        let server = |host: &str| Server::new(host, 993, Security::Tls);
        crate::settings::AccountRef {
            nickname: String::new(),
            color: None,
            id: "a".into(),
            email: "a@example.com".into(),
            name: String::new(),
            servers: host.map(|host| Servers {
                username: "a@example.com".into(),
                imap: server(host),
                smtp: server(host),
            }),
            oauth: oauth.map(str::to_string),
            aliases: Vec::new(),
            jmap: None,
            own: Default::default(),
        }
    }

    fn jmap(session_url: &str) -> crate::settings::AccountRef {
        crate::settings::AccountRef {
            jmap: Some(crate::jmap::Server {
                session_url: session_url.into(),
                username: "a@example.com".into(),
                login: None,
            }),
            ..account(None, None)
        }
    }

    #[test]
    fn the_address_placeholder_is_at_the_accounts_domain() {
        assert_eq!(
            alias_placeholder("mira@northwind.studio"),
            "name@northwind.studio"
        );
        assert_eq!(alias_placeholder("odd"), "name@example.com");
        assert_eq!(alias_placeholder("odd@"), "name@example.com");
    }

    #[test]
    fn each_account_shows_where_its_mail_comes_from() {
        assert_eq!(provider_of(&account(None, None)).0, Provider::Gmail);
        assert_eq!(
            provider_of(&account(Some("imap.gmail.com"), None)).0,
            Provider::Gmail
        );
        assert_eq!(
            provider_of(&account(Some("outlook.office365.com"), Some("microsoft"))).0,
            Provider::Microsoft
        );
        let zoho = provider_of(&account(Some("imap.zoho.com"), None));
        assert_eq!(zoho, (Provider::Other, "IMAP · imap.zoho.com".to_string()));
        // A JMAP account has no servers, and is not Gmail for it.
        assert_eq!(
            provider_of(&jmap("https://api.fastmail.com/jmap/session")),
            (Provider::Other, "Fastmail".to_string())
        );
        assert_eq!(
            provider_of(&jmap("https://example.com/.well-known/jmap")),
            (Provider::Other, "JMAP".to_string())
        );
    }

    #[test]
    fn kinds_are_read_as_before_for_gmail_imap_and_microsoft() {
        use nimbra_core::accounts::Kind;
        assert_eq!(account(None, None).kind(), Kind::Gmail);
        assert_eq!(account(Some("imap.gmail.com"), None).kind(), Kind::Imap);
        assert_eq!(account(Some("imap.zoho.com"), None).kind(), Kind::Imap);
        assert_eq!(
            account(Some("outlook.office365.com"), Some("microsoft")).kind(),
            Kind::Microsoft
        );
        assert_eq!(
            jmap("https://api.fastmail.com/jmap/session").kind(),
            Kind::Jmap
        );
    }
}

/// A key being typed in Settings › Shortcuts, for `id`: `first` is the step typed so far
/// of a two-step key (G, then I).
/// A shortcut's keys field's stop id.
fn keys_stop(id: &'static str) -> SharedString {
    SharedString::from(format!("sc-keys-{id}"))
}

#[derive(Clone)]
struct Record {
    id: &'static str,
    first: Option<String>,
}

/// A question before keys move to `id` from `losers`: a new key, or its own keys back
/// (`reset`).
struct Ask {
    id: &'static str,
    keys: Vec<String>,
    losers: Vec<&'static str>,
    reset: bool,
}
