//! Nimbra — a mail client concept, mocked in GPUI with static data.
// A release build on Windows is a window app: no console opens with it.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

// First: `t!` is declared there, for every module after it.
#[macro_use]
mod i18n;
mod about;
mod app;
mod app_icon;
#[cfg(target_os = "macos")]
mod appkit;
mod arrival;
mod autohide;
mod blur;
mod checking;
mod codes;
mod composer_place;
mod data;
mod drag_scroll;
mod editor;
mod erase;
mod folders;
#[cfg(target_os = "linux")]
mod freedesktop;
mod glide;
#[cfg(target_os = "linux")]
mod gtk_loop;
mod help;
mod input;
mod inspiration;
mod integration;
mod invite;
mod keyboard;
mod list_look;
mod listing;
mod logging;
mod mail_views;
mod mcp;
mod memory;
mod notify;
mod one_instance;
mod pending;
mod place;
mod popup;
mod print;
mod quitting;
mod quoted;
mod saving;
mod calendar_macos;
mod calendar_prefs;
mod calendar_window;
mod meeting_alert;
mod meeting_links;
mod popup_stack;
mod scheduled_box;
mod shortcuts;
mod sidebar_prefs;
mod signature_images;
mod sky;
mod storage;
mod swipe;
mod system;
#[cfg_attr(
    not(target_os = "macos"),
    expect(
        dead_code,
        reason = "only the macOS Contacts reader uses its card helpers"
    )
)]
mod system_contacts;
mod tally;
#[cfg(target_os = "windows")]
mod taskbar;
mod theme;
mod toast;
mod tooltip;
mod tray;
mod turns;
mod ui;
mod update;
mod usage;
mod wallpaper;
mod webkeys;
// Tests have the stand-in web view on the Mac (`webview`), and leave the real one's helpers unused.
#[cfg_attr(all(target_os = "macos", test), allow(dead_code))]
mod webview;
mod when;
mod window_frame;

// The engine, as it was before it moved to its own crate: `crate::mail` and the like.
use nimbra_core::{
    blocking, contacts, discover, gmail, imap_mail, jmap, leaving, mail, mailto, microsoft, outbox,
    rich, scheduled, sending, servers, settings, signature, smtp, store, tls,
};

use std::borrow::Cow;

use crate::ui::to_screen;

use gpui::{
    App, AssetSource, Bounds, KeyBinding, SharedString, WindowBackgroundAppearance, WindowBounds,
    WindowOptions, point, prelude::*, px, size,
};

use app::{
    AboutNimbra, ActualSize, CheckForUpdates, Compose, Diagnostics, Dismiss, DockDrafts, DockInbox,
    DockSent, DockSnoozed, DockStarred, GoNumber, HideApp, HideOthers, HideWindow,
    MenuCommandPalette, MenuCompose, MenuForwardAsAttachment, MenuForwardMessage, MenuMarkDone,
    MenuMarkUnread, MenuMoveTo, MenuReload, MenuReply, MenuReplyAll, MenuReportSpam, MenuSearch,
    MenuShortcuts, MenuSnooze, MenuStar, MenuToggleList, MenuToggleOriginal, MenuToggleSidebar,
    MenuToggleTheme, MenuTrash, MenuUndo, Minimize, Nimbra, OpenSettings, OpenSidebarRow, Print,
    PrintMessage, Quit, ReleaseNotes, Reload, ReportProblem, ShowAll, TextBigger, TextDefault,
    TextSmaller, ToggleCalendar, ToggleList, ToggleTheme, UseDarkAppearance, UseLightAppearance,
    UseSystemAppearance, ZoomIn, ZoomOut,
};

/// Icons are compiled into the binary so the app has no runtime file dependencies.
macro_rules! icons {
    ($($name:literal),* $(,)?) => {
        &[$((
            concat!("icons/", $name, ".svg"),
            include_bytes!(concat!("../assets/icons/", $name, ".svg")) as &[u8],
        )),*]
    };
}

static ICONS: &[(&str, &[u8])] = icons![
    "inbox",
    "text-size",
    "star",
    "star-fill",
    "star-minus",
    "clock",
    "clock-arrow-up",
    "send",
    "draft",
    "done",
    "circle-check",
    "copy",
    "x",
    "detach",
    "attach",
    "pop-out",
    "dock",
    "trash",
    "sign-out",
    "settings",
    "search",
    "reply",
    "reply-all",
    "forward",
    "up",
    "down",
    "sparkles",
    "clip",
    "grip",
    "play",
    "more",
    "tag",
    "bell",
    "users",
    "calendar",
    "map-pin",
    "phone",
    "news",
    "zap",
    "file",
    "image",
    "link",
    "sun",
    "moon",
    "sidebar",
    "back",
    "next",
    "reload",
    "list",
    "mail",
    "mail-dot",
    "mail-open",
    "user-round-x",
    "fold",
    "unfold",
    "bold",
    "italic",
    "underline",
    "bullets",
    "numbers",
    "quote",
    "clear-format",
    "folder",
    "folder-input",
    "ban",
    "alert",
    "archive",
    "pulse",
    "eye",
    "lock",
    "key",
    "external",
    "printer",
    "download",
    "file-text",
    "sheet",
    "presentation",
    "music",
    "file-code",
    "film",
    "key-command",
    "key-shift",
    "key-option",
    "key-enter",
    "key-backspace",
    "key-delete",
    "key-tab",
    "key-up",
    "key-down",
    "key-left",
    "key-right",
];

struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> gpui::Result<Option<Cow<'static, [u8]>>> {
        Ok(ICONS
            .iter()
            .find(|(name, _)| *name == path)
            .map(|(_, bytes)| Cow::Borrowed(*bytes)))
    }

    fn list(&self, _path: &str) -> gpui::Result<Vec<SharedString>> {
        Ok(ICONS.iter().map(|(name, _)| (*name).into()).collect())
    }
}

thread_local! {
    /// The main window, to bring back when the Dock icon is clicked.
    pub(crate) static MAIN_WINDOW: std::cell::Cell<Option<gpui::AnyWindowHandle>> =
        const { std::cell::Cell::new(None) };
}

/// The main window, with its app.
pub(crate) fn main_window(_cx: &App) -> Option<gpui::WindowHandle<Nimbra>> {
    MAIN_WINDOW.with(|main| main.get())?.downcast::<Nimbra>()
}

/// Shows the main window again (Dock icon click while it is hidden).
pub(crate) fn show_main_window(cx: &mut App) {
    if tray::bring_back(cx) {
        return;
    }
    if let Some(handle) = MAIN_WINDOW.with(|main| main.get()) {
        handle
            .update(cx, |_, window, _| blur::set_visible(window, true))
            .ok();
    }
}

/// Saves where the main window is, a moment after it stops moving or resizing.
fn keep_frame(window: &mut gpui::Window, cx: &mut gpui::Context<Nimbra>) {
    let moves = std::rc::Rc::new(std::cell::Cell::new(0u64));
    cx.observe_window_bounds(window, move |_, window, cx| {
        if window.is_fullscreen() {
            return;
        }
        let (bounds, maximized) = match window.window_bounds() {
            WindowBounds::Maximized(bounds) => (bounds, true),
            WindowBounds::Windowed(bounds) => (bounds, false),
            WindowBounds::Fullscreen(_) => return,
        };
        let Some(display) = window
            .display(cx)
            .and_then(|display| display.uuid().ok())
            .map(|id| id.to_string())
        else {
            return;
        };
        let saved = window_frame::Saved {
            frame: window_frame::Frame {
                x: bounds.origin.x.into(),
                y: bounds.origin.y.into(),
                width: bounds.size.width.into(),
                height: bounds.size.height.into(),
                maximized,
            },
            display,
        };
        moves.set(moves.get() + 1);
        let (moves, this_move) = (moves.clone(), moves.get());
        cx.spawn(async move |_, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(500))
                .await;
            if moves.get() == this_move {
                cx.background_spawn(async move { window_frame::save(saved) })
                    .await;
            }
        })
        .detach();
    })
    .detach();
}

/// The keys that stay as they are, whatever is changed in Settings › Shortcuts: Quit, copy,
/// zoom, Escape, switching account. Every other key is in `shortcuts::TABLE`.
pub fn fixed_bindings() -> Vec<KeyBinding> {
    crate::shortcuts::unique(vec![
        // Copies text selected in the reader.
        KeyBinding::new("cmd-c", input::Copy, Some("Mail")),
        KeyBinding::new("ctrl-c", input::Copy, Some("Mail")),
        KeyBinding::new("escape", Dismiss, None),
        // ⌘+ makes emails' text bigger, as in Mail and Safari; ⌘= too: ⌘+ is ⌘⇧= on most
        // keyboards.
        KeyBinding::new("cmd-=", TextBigger, None),
        KeyBinding::new("cmd-+", TextBigger, None),
        KeyBinding::new("cmd--", TextSmaller, None),
        KeyBinding::new("cmd-0", TextDefault, None),
        // With ⌥, the whole interface.
        KeyBinding::new("alt-cmd-=", ZoomIn, None),
        KeyBinding::new("alt-cmd-+", ZoomIn, None),
        KeyBinding::new("alt-cmd--", ZoomOut, None),
        KeyBinding::new("alt-cmd-0", ActualSize, None),
        KeyBinding::new("cmd-q", Quit, None),
        KeyBinding::new("alt-cmd-h", HideOthers, None),
        KeyBinding::new("alt-shift-cmd-i", ReportProblem, None),
        KeyBinding::new("shift-cmd-c", ToggleCalendar, None),
        // Walking the window: ← to the sidebar (a shortcut of the table), → back with what
        // is under the cursor.
        KeyBinding::new(
            "right",
            OpenSidebarRow,
            Some("Mail && Sidebar && !TextInput"),
        ),
        KeyBinding::new("cmd-1", GoNumber(1), Some("Mail")),
        KeyBinding::new("cmd-2", GoNumber(2), Some("Mail")),
        KeyBinding::new("cmd-3", GoNumber(3), Some("Mail")),
        KeyBinding::new("cmd-4", GoNumber(4), Some("Mail")),
        KeyBinding::new("cmd-5", GoNumber(5), Some("Mail")),
        KeyBinding::new("cmd-6", GoNumber(6), Some("Mail")),
        KeyBinding::new("cmd-7", GoNumber(7), Some("Mail")),
        KeyBinding::new("cmd-8", GoNumber(8), Some("Mail")),
        KeyBinding::new("cmd-9", GoNumber(9), Some("Mail")),
        // Escape belongs to the message editor while it has the keyboard (it closes its
        // link box). Its formatting and the composer's keys come from the table.
        KeyBinding::new("escape", gpui::NoAction, Some("Editor")),
    ])
}

/// The fixed keys a shortcut cannot take, each with what it does (the editor's own keys
/// are not the app's, and are left out).
pub fn fixed_keys() -> Vec<(String, SharedString)> {
    fixed_bindings()
        .iter()
        .filter(|binding| !binding.action().as_any().is::<gpui::NoAction>())
        .map(|binding| {
            let key = binding
                .keystrokes()
                .iter()
                .map(|k| k.unparse(crate::shortcuts::OS))
                .collect::<Vec<_>>()
                .join(" ");
            (key, fixed_name(binding.action().name()))
        })
        .collect()
}

/// What a fixed key does, as the conflict prompt says it.
fn fixed_name(action: &str) -> SharedString {
    match action.rsplit("::").next().unwrap_or(action) {
        "SendMail" => t!("shortcuts-fixed-send-mail"),
        "SaveDraft" => t!("shortcuts-fixed-save-draft"),
        "ToggleFullCompose" => t!("shortcuts-fixed-toggle-full-compose"),
        "Undo" => t!("shortcuts-fixed-undo"),
        "Copy" => t!("shortcuts-fixed-copy"),
        "Dismiss" => t!("shortcuts-fixed-dismiss"),
        "Confirm" => t!("shortcuts-fixed-confirm"),
        "ZoomIn" => t!("shortcuts-fixed-zoom-in"),
        "ZoomOut" => t!("shortcuts-fixed-zoom-out"),
        "ActualSize" => t!("shortcuts-fixed-actual-size"),
        "TextBigger" => t!("shortcuts-fixed-text-bigger"),
        "TextSmaller" => t!("shortcuts-fixed-text-smaller"),
        "TextDefault" => t!("shortcuts-fixed-text-default"),
        "Quit" => t!("shortcuts-fixed-quit"),
        "HideApp" => t!("shortcuts-fixed-hide-app"),
        "HideOthers" => t!("shortcuts-fixed-hide-others"),
        "Minimize" => t!("shortcuts-fixed-minimize"),
        "OpenSettings" => t!("shortcuts-fixed-open-settings"),
        "ReportProblem" => t!("shortcuts-fixed-report-problem"),
        "Diagnostics" => t!("shortcuts-fixed-diagnostics"),
        "Print" => t!("shortcuts-fixed-print"),
        "PrintMessage" => t!("shortcuts-fixed-print-message"),
        "OpenSidebarRow" => t!("shortcuts-fixed-open-sidebar-row"),
        "GoNumber" => t!("shortcuts-fixed-go-number"),
        "HideWindow" => t!("shortcuts-fixed-hide-window"),
        "ToggleCalendar" => "Календарь".into(),
        _ => t!("shortcuts-fixed-other"),
    }
}

/// A menu item for an action whose keys can be changed. macOS gives the item the action's
/// first key that works anywhere in the app as its key equivalent. An action with no such
/// key (only letters, say, which would fire while typing) goes through its `twin`, which
/// has no key, and the title names the key instead.
fn shortcut_item(
    title: SharedString,
    id: &str,
    action: impl gpui::Action,
    twin: impl gpui::Action,
) -> gpui::MenuItem {
    let anywhere = shortcuts::find(id).is_some_and(|shortcut| {
        shortcuts::keys(id)
            .iter()
            .any(|key| shortcuts::context_for(shortcut, key).is_none())
    });
    if anywhere {
        gpui::MenuItem::action(title, action)
    } else {
        gpui::MenuItem::action(with_key(title, id), twin)
    }
}

/// "Reply  (R)": a title with the action's key, for an item without a key equivalent.
fn with_key(title: SharedString, id: &str) -> SharedString {
    let key = shortcuts::label(id);
    if key.is_empty() {
        title
    } else {
        format!("{title}  ({key})").into()
    }
}

/// The menu bar. Items only carry shortcuts that use ⌘ and never clash with the message
/// editor; the rest (E, R, S…) are menu-only twins without a shortcut, so a letter typed in
/// the editor never triggers them. See `MenuReply` and friends.
fn app_menus() -> Vec<gpui::Menu> {
    use gpui::{Menu, MenuItem, OsAction};
    vec![
        Menu {
            disabled: false,
            name: "Nimbra".into(),
            windows_menu: false,
            items: vec![
                MenuItem::action(t!("menu-app-about-nimbra"), AboutNimbra),
                MenuItem::action(t!("menu-app-check-for-updates"), CheckForUpdates),
                MenuItem::separator(),
                MenuItem::action(t!("menu-app-settings"), OpenSettings),
                MenuItem::separator(),
                MenuItem::action(t!("menu-app-hide-nimbra"), HideApp),
                MenuItem::action(t!("menu-app-hide-others"), HideOthers),
                MenuItem::action(t!("menu-app-show-all"), ShowAll),
                MenuItem::separator(),
                MenuItem::action(t!("menu-app-quit-nimbra"), Quit),
            ],
        },
        Menu {
            disabled: false,
            name: t!("menu-file"),
            windows_menu: false,
            items: vec![
                shortcut_item(t!("menu-file-new-message"), "compose", Compose, MenuCompose),
                shortcut_item(t!("menu-file-check-for-mail"), "reload", Reload, MenuReload),
                MenuItem::separator(),
                MenuItem::action(t!("menu-file-print-conversation"), Print),
                MenuItem::action(t!("menu-file-print-this-message"), PrintMessage),
                MenuItem::separator(),
                MenuItem::action(t!("menu-file-close-window"), HideWindow),
            ],
        },
        // The Edit menu gives ⌘X, ⌘C, ⌘V and ⌘A to whichever view has the keyboard,
        // including the message editor (a web view only gets them through the menu).
        Menu {
            disabled: false,
            name: t!("menu-edit"),
            windows_menu: false,
            items: vec![
                MenuItem::os_action(t!("menu-edit-cut"), input::Cut, OsAction::Cut),
                MenuItem::os_action(t!("menu-edit-copy"), input::Copy, OsAction::Copy),
                MenuItem::os_action(t!("menu-edit-paste"), input::Paste, OsAction::Paste),
                MenuItem::os_action(
                    t!("menu-edit-select-all"),
                    input::SelectAll,
                    OsAction::SelectAll,
                ),
                MenuItem::separator(),
                MenuItem::action(t!("menu-edit-find-mail"), MenuSearch),
                MenuItem::action(
                    with_key(t!("menu-edit-command-palette"), "command-palette"),
                    MenuCommandPalette,
                ),
            ],
        },
        Menu {
            disabled: false,
            name: t!("menu-view"),
            windows_menu: false,
            items: vec![
                MenuItem::action(t!("menu-view-show-or-hide-sidebar"), MenuToggleSidebar),
                shortcut_item(
                    t!("menu-view-show-or-hide-list"),
                    "toggle-list",
                    ToggleList,
                    MenuToggleList,
                ),
                MenuItem::action(
                    t!("menu-view-original-formatting-or-reader"),
                    MenuToggleOriginal,
                ),
                MenuItem::separator(),
                MenuItem::action(t!("menu-view-default-text-size"), TextDefault),
                MenuItem::action(t!("menu-view-bigger-text"), TextBigger),
                MenuItem::action(t!("menu-view-smaller-text"), TextSmaller),
                MenuItem::separator(),
                MenuItem::action(t!("menu-view-actual-size"), ActualSize),
                MenuItem::action(t!("menu-view-zoom-in"), ZoomIn),
                MenuItem::action(t!("menu-view-zoom-out"), ZoomOut),
                MenuItem::separator(),
                // Checked by `set_menu_check`, which finds it by these titles.
                MenuItem::submenu(Menu {
                    disabled: false,
                    name: t!("menu-appearance"),
                    windows_menu: false,
                    items: vec![
                        MenuItem::action(t!("menu-appearance-system"), UseSystemAppearance),
                        MenuItem::action(t!("menu-appearance-light"), UseLightAppearance),
                        MenuItem::action(t!("menu-appearance-dark"), UseDarkAppearance),
                        MenuItem::separator(),
                        shortcut_item(
                            t!("menu-appearance-switch-light-and-dark"),
                            "toggle-theme",
                            ToggleTheme,
                            MenuToggleTheme,
                        ),
                    ],
                }),
            ],
        },
        Menu {
            disabled: false,
            name: t!("menu-message"),
            windows_menu: false,
            items: vec![
                MenuItem::action(with_key(t!("menu-message-reply"), "reply"), MenuReply),
                MenuItem::action(
                    with_key(t!("menu-message-reply-all"), "reply-all"),
                    MenuReplyAll,
                ),
                MenuItem::action(
                    with_key(t!("menu-message-forward"), "forward-message"),
                    MenuForwardMessage,
                ),
                MenuItem::action(
                    t!("menu-message-forward-as-attachment"),
                    MenuForwardAsAttachment,
                ),
                MenuItem::separator(),
                MenuItem::action(
                    with_key(t!("menu-message-mark-done"), "mark-done"),
                    MenuMarkDone,
                ),
                MenuItem::action(
                    with_key(t!("menu-message-mark-read-or-unread"), "mark-unread"),
                    MenuMarkUnread,
                ),
                MenuItem::action(with_key(t!("menu-message-star"), "toggle-star"), MenuStar),
                MenuItem::action(with_key(t!("menu-message-snooze"), "snooze"), MenuSnooze),
                MenuItem::action(with_key(t!("menu-message-move-to"), "move-to"), MenuMoveTo),
                MenuItem::action(t!("menu-message-move-to-trash"), MenuTrash),
                MenuItem::action(
                    with_key(t!("menu-message-report-spam"), "report-spam"),
                    MenuReportSpam,
                ),
                MenuItem::separator(),
                MenuItem::action(with_key(t!("menu-message-undo"), "undo"), MenuUndo),
            ],
        },
        Menu {
            disabled: false,
            name: t!("menu-window"),
            windows_menu: true,
            items: vec![
                MenuItem::action(t!("menu-window-minimize"), Minimize),
                MenuItem::action(t!("menu-window-close-window"), HideWindow),
            ],
        },
        Menu {
            disabled: false,
            name: t!("menu-help"),
            windows_menu: false,
            items: vec![
                MenuItem::action(t!("menu-help-report-a-problem"), ReportProblem),
                MenuItem::action(
                    with_key(t!("menu-help-keyboard-shortcuts"), "shortcuts"),
                    MenuShortcuts,
                ),
                MenuItem::action(t!("menu-help-release-notes"), ReleaseNotes),
                MenuItem::separator(),
                MenuItem::action(t!("menu-help-diagnostics"), Diagnostics),
            ],
        },
    ]
}

/// Binds every key again, with the shortcuts in effect (`shortcuts::current`), and sets the
/// menu bar to show them, and the Dock menu, in the language shown. At launch, and whenever
/// a shortcut or the language changes.
pub fn apply_shortcuts(cx: &mut App) {
    cx.clear_key_bindings();
    input::bind_keys(cx);
    cx.bind_keys(app::compose_pill_bindings());
    cx.bind_keys(app::account_link_bindings());
    cx.bind_keys(app::settings_key_bindings());
    cx.bind_keys(shortcuts::bindings(&shortcuts::current()));
    cx.bind_keys(fixed_bindings());
    cx.set_menus(app_menus());
    cx.set_dock_menu(dock_menu());
}

/// The Dock icon's menu.
fn dock_menu() -> Vec<gpui::MenuItem> {
    use gpui::MenuItem;
    vec![
        MenuItem::action(t!("menu-dock-new-message"), Compose),
        MenuItem::separator(),
        MenuItem::action(t!("menu-dock-inbox"), DockInbox),
        MenuItem::action(t!("menu-dock-starred"), DockStarred),
        MenuItem::action(t!("menu-dock-snoozed"), DockSnoozed),
        MenuItem::action(t!("menu-dock-drafts"), DockDrafts),
        MenuItem::action(t!("menu-dock-sent"), DockSent),
    ]
}

/// Whether a render node's GPU is virtio's (vendor 0x1af4): only a virtual machine has
/// one.
#[cfg(target_os = "linux")]
fn virtio_gpu() -> bool {
    let Ok(nodes) = std::fs::read_dir("/sys/class/drm") else {
        return false;
    };
    nodes.flatten().any(|node| {
        node.file_name().to_string_lossy().starts_with("renderD")
            && std::fs::read_to_string(node.path().join("device/vendor"))
                .is_ok_and(|vendor| vendor.trim() == "0x1af4")
    })
}

fn main() {
    // Started by an assistant as its MCP helper (an AppImage's one program): relay, and
    // nothing of the app.
    if std::env::args().nth(1).as_deref() == Some("--mcp") {
        let code = mcp::relay::run();
        std::process::exit(if code == std::process::ExitCode::SUCCESS {
            0
        } else {
            1
        });
    }
    // WebKitGTK's DMABUF renderer draws the reader black on some setups (NVIDIA's driver,
    // an XWayland window). Its older renderer draws everywhere. One set by the user stays.
    #[cfg(target_os = "linux")]
    if std::env::var_os("WEBKIT_DISABLE_DMABUF_RENDERER").is_none() {
        // SAFETY: first thing in main, before any other thread exists.
        unsafe { std::env::set_var("WEBKIT_DISABLE_DMABUF_RENDERER", "1") };
    }
    // In a VM with a virtio GPU, Mesa's virgl OpenGL driver passes GPUI's surface check but
    // never presents a frame: the window stays empty. Software OpenGL (llvmpipe) draws. A
    // VM's own Vulkan driver (Venus), when there is one, is still taken before OpenGL. One
    // set by the user stays, 0 too.
    #[cfg(target_os = "linux")]
    let software_gl = std::env::var_os("LIBGL_ALWAYS_SOFTWARE").is_none() && virtio_gpu();
    #[cfg(target_os = "linux")]
    if software_gl {
        // SAFETY: first thing in main, before any other thread exists.
        unsafe { std::env::set_var("LIBGL_ALWAYS_SOFTWARE", "1") };
    }
    logging::install();
    // A second launch brings the running Nimbra forward instead (Windows; a Mac never
    // starts a second copy).
    if !one_instance::claim() {
        return;
    }
    // WebView2 draws in a child window, which a DirectComposition window covers: the reader
    // and the editor would be blank. GPUI draws without it when this is set.
    // WebView2 keeps its files in the app's cache folder, not next to the app.
    #[cfg(target_os = "windows")]
    // SAFETY: first thing in main, before any other thread exists.
    unsafe {
        std::env::set_var("GPUI_DISABLE_DIRECT_COMPOSITION", "1");
        if let Some(cache) = folders::cache() {
            std::env::set_var("WEBVIEW2_USER_DATA_FOLDER", cache.join("WebView2"));
        }
    }
    // What is printed goes to the debug log, where there is no terminal to print to.
    logging::keep_in_file();
    #[cfg(target_os = "linux")]
    if software_gl {
        eprintln!("nimbra: virtio GPU: software OpenGL (LIBGL_ALWAYS_SOFTWARE=1)");
    }
    // The engine's folders, before it opens anything.
    folders::install();
    // Reads the account's sign-in and mail while the app and its window start.
    app::prefetch();
    // Assistants, if the user turned them on (`mcp`): their own thread.
    mcp::start_if_on();
    memory::install();
    // Before any window builds its pipelines.
    erase::install();
    quitting::install();
    popup::install();
    // Nimbra quits by itself when its last window closes (`on_window_closed`), unless it is
    // away in the tray (`tray`): GPUI's own quitting with the last window (Windows, Linux)
    // would end it there.
    let app = gpui_platform::application()
        .with_assets(Assets)
        .with_quit_mode(gpui::QuitMode::Explicit);
    // Clicking the Dock icon while the window is hidden brings it back.
    app.on_reopen(show_main_window);
    // Links from other apps, also the one that launched Nimbra: they wait for the app.
    app.on_open_urls(|urls| integration::post(integration::Event::OpenUrls(urls)));
    app.run(|cx: &mut App| {
        // GTK's loop, for the web views (Linux).
        #[cfg(target_os = "linux")]
        gtk_loop::install(cx);
        integration::install();
        // The icon picked in Settings, back on the Dock.
        app_icon::restore();
        app::install_system_actions(cx);
        cx.text_system()
            .add_fonts(vec![
                Cow::Borrowed(include_bytes!("../assets/fonts/Geist-Regular.ttf").as_slice()),
                Cow::Borrowed(include_bytes!("../assets/fonts/Geist-Medium.ttf").as_slice()),
                Cow::Borrowed(include_bytes!("../assets/fonts/Geist-SemiBold.ttf").as_slice()),
                Cow::Borrowed(include_bytes!("../assets/fonts/GeistMono-Regular.ttf").as_slice()),
                Cow::Borrowed(include_bytes!("../assets/fonts/GeistMono-Medium.ttf").as_slice()),
                Cow::Borrowed(
                    include_bytes!("../assets/fonts/InstrumentSerif-Regular.ttf").as_slice(),
                ),
                Cow::Borrowed(
                    include_bytes!("../assets/fonts/InstrumentSerif-Italic.ttf").as_slice(),
                ),
            ])
            .expect("bundled fonts should load");

        // Arrows and the like go to a web view that has the keyboard, not through GPUI.
        webkeys::install();
        cx.on_action(|_: &AboutNimbra, _| about::show());
        cx.on_action(|_: &ReportProblem, cx| help::report_problem(cx));
        cx.on_action(|_: &ReleaseNotes, cx| help::release_notes(cx));
        cx.on_action(|_: &HideApp, cx| cx.hide());
        cx.on_action(|_: &HideOthers, cx| cx.hide_other_apps());
        cx.on_action(|_: &ShowAll, cx| cx.unhide_other_apps());
        // ⌘Q from any window. ⌘W in a window other than the main one (a message, a
        // composer, Settings) closes it; the main window handles its own ⌘W (it hides).
        cx.on_action(|_: &Quit, cx| cx.quit());
        cx.on_action(|_: &HideWindow, cx| {
            let main = MAIN_WINDOW.with(|main| main.get());
            if let Some(window) = cx.active_window()
                && Some(window) != main
            {
                // After this key press is handled: the window is busy dispatching it now.
                cx.defer(move |cx| {
                    window
                        .update(cx, |_, window, _| window.remove_window())
                        .ok();
                });
            }
        });
        // The language, before any menu or window says anything.
        let settings = crate::settings::load();
        crate::i18n::set(crate::i18n::resolve(settings.language.as_deref()));
        crate::notify::set_actions(&settings.notification_actions);
        // The keys and the menu bar, with the shortcuts changed on this Mac.
        shortcuts::set_current(shortcuts::load());
        apply_shortcuts(cx);

        // The interface zoom and colours, before anything is sized or drawn.
        // The size picked, or the largest below it that fits the screen.
        crate::ui::set_zoom_to_fit(settings.zoom(), cx);
        crate::theme::set_colors(settings.theme_colors);
        crate::theme::set_custom(settings.custom_colors.clone());
        // The tray icon first: opened at login (`--background`) with Nimbra kept in the
        // tray, it starts there, checking for mail, with no window (`tray::start_away`).
        system::prevent_app_nap();
        tray::install();
        let away = tray::launched_at_login() && tray::keeps(cx);
        if !(away && tray::start_away(cx)) {
            open_main_window(cx, None);
            if away {
                // Windows: hidden at once, as the close button does.
                if let Some(main) = MAIN_WINDOW.with(|main| main.get()) {
                    main.update(cx, |_, window, cx| tray::put_away(window, cx))
                        .ok();
                }
            }
        }
        // Quit with the main window. A menu pop-up closing must not end the app.
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() && !tray::holds_app() {
                cx.quit();
            }
        })
        .detach();
        // Set up notifications before anything else, so a click on one that launched the
        // app is not missed (it waits in `integration` until the app reads it).
        notify::show_while_active();
        meeting_alert::start(cx);
        if !away {
            cx.activate(true);
        }
    });
}

/// Opens the main window, around `app` when it comes back from the tray (Linux and
/// Windows: `tray`), else around a new app.
pub(crate) fn open_main_window(cx: &mut App, app: Option<gpui::Entity<Nimbra>>) {
    const MIN_SIZE: (f32, f32) = crate::ui::MIN_WINDOW;
    // Back where it was, on the same display, if that is still connected.
    let saved = window_frame::load().and_then(|saved| {
        let display = cx
            .displays()
            .into_iter()
            .find(|d| d.uuid().is_ok_and(|id| id.to_string() == saved.display))?;
        let size = display.bounds().size;
        let whole = window_frame::Frame {
            x: 0.,
            y: 0.,
            width: size.width.into(),
            height: size.height.into(),
            maximized: false,
        };
        Some((
            display.id(),
            window_frame::clamp(saved.frame, &[whole], MIN_SIZE)?,
        ))
    });
    let mut bounds = Bounds::centered(None, size(to_screen(1480.), to_screen(920.)), cx);
    // NIMBRA_SHIFT=<px> nudges the window sideways (used to test the backdrop blur).
    if let Some(shift) = std::env::var("NIMBRA_SHIFT")
        .ok()
        .and_then(|v| v.parse::<f32>().ok())
    {
        bounds.origin.x += to_screen(shift);
    }
    let window_bounds = match saved {
        Some((_, frame)) => {
            let restored = Bounds::new(
                point(px(frame.x), px(frame.y)),
                size(px(frame.width), px(frame.height)),
            );
            if frame.maximized {
                WindowBounds::Maximized(restored)
            } else {
                WindowBounds::Windowed(restored)
            }
        }
        None => WindowBounds::Windowed(bounds),
    };
    let main_window = cx
        .open_window_sync(
            WindowOptions {
                window_background: WindowBackgroundAppearance::Blurred,
                window_min_size: Some(size(to_screen(MIN_SIZE.0), to_screen(MIN_SIZE.1))),
                ..crate::ui::app_window(
                    "Nimbra",
                    window_bounds,
                    saved.map(|(display, _)| display),
                    18.,
                )
            },
            |window, cx| {
                blur::apply(window, 40);
                // The desktop switching between light and dark (macOS tells the app
                // through AppKit, `integration`).
                #[cfg(target_os = "linux")]
                window
                    .observe_window_appearance(|_, _| {
                        integration::post(integration::Event::Appearance)
                    })
                    .detach();
                // The glass shows the desktop picture, not the windows behind.
                wallpaper::install(window);
                // Hovers and the pointer follow it with another app in front too.
                blur::track_pointer_always(window);
                // On a Mac the red close button hides the window, as ⌘W does: the Dock
                // brings it back. Elsewhere there is nothing to bring it back from, so
                // the close button quits, the same way as Ctrl+Q (what has to be
                // finished first still is: `Nimbra::finish_before_quit`).
                window.on_window_should_close(cx, |window, cx| {
                    if cfg!(target_os = "macos") {
                        blur::set_visible(window, false);
                    } else if tray::keeps(cx) {
                        // Off to the tray, still checking for mail (`tray`). After this event:
                        // the window may go.
                        let handle = window.window_handle();
                        cx.defer(move |cx| {
                            handle
                                .update(cx, |_, window, cx| tray::put_away(window, cx))
                                .ok();
                        });
                    } else {
                        cx.quit();
                    }
                    false
                });
                // The app as it was when its window was closed to the tray, or a new one.
                let view = app.unwrap_or_else(|| cx.new(Nimbra::new));
                view.update(cx, |_, cx| keep_frame(window, cx));
                window.focus(&view.read(cx).focus_handle(), cx);
                view
            },
        )
        .expect("window should open");
    MAIN_WINDOW.with(|main| main.set(Some(main_window.into())));
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{KeyContext, Keymap, Keystroke};

    /// Every key the app binds, as `apply_shortcuts` binds them.
    fn keymap() -> Keymap {
        let mut keymap = Keymap::new(input::bindings());
        keymap.add_bindings(app::compose_pill_bindings());
        keymap.add_bindings(shortcuts::bindings(&Default::default()));
        keymap.add_bindings(fixed_bindings());
        keymap
    }

    /// The actions `keys` (one keystroke after another) run with the keyboard in `path`
    /// (the key contexts from the window's root down).
    fn run(keymap: &Keymap, path: &[&str], keys: &[&str]) -> Vec<String> {
        let path: Vec<KeyContext> = path.iter().map(|c| KeyContext::parse(c).unwrap()).collect();
        let mut typed = Vec::new();
        let mut actions = Vec::new();
        for key in keys {
            typed.push(Keystroke::parse_with_os(key, crate::shortcuts::OS).unwrap());
            let (bindings, pending) = keymap.bindings_for_input(&typed, &path);
            actions.extend(bindings.iter().map(|b| b.action().name().to_string()));
            if !pending {
                typed.clear();
            }
        }
        actions
    }

    /// Keys typed in a sheet over the main window (a password, say): bare letters,
    /// digits, punctuation, the list's keys, and the composer's and mail view's chords.
    fn typed_keys() -> Vec<String> {
        let mut keys: Vec<String> = ('a'..='z').map(String::from).collect();
        keys.extend(('a'..='z').map(|c| format!("shift-{c}")));
        keys.extend(('0'..='9').map(String::from));
        keys.extend(
            [
                "-",
                "=",
                "/",
                "shift-/",
                "?",
                ".",
                ",",
                "[",
                "]",
                "space",
                "shift-space",
                "enter",
                "backspace",
                "delete",
                "up",
                "down",
                "home",
                "end",
                "cmd-enter",
                "ctrl-enter",
                "cmd-s",
                "cmd-shift-a",
                "cmd-shift-enter",
                "cmd-shift-f",
                "cmd-shift-s",
                "cmd-z",
                "cmd-f",
                "cmd-backspace",
                "cmd-1",
                "cmd-up",
                // The fields' word and line keys.
                "alt-left",
                "alt-right",
                "alt-shift-left",
                "alt-shift-right",
                "shift-cmd-left",
                "shift-cmd-right",
                "shift-home",
                "shift-end",
                "alt-backspace",
                "alt-delete",
                "cmd-delete",
                "ctrl-e",
            ]
            .map(String::from),
        );
        keys
    }

    #[test]
    fn keys_in_a_sheet_never_reach_the_window_beneath() {
        let keymap = keymap();
        // With a field of the sheet focused, only the field's own keys apply; with none
        // (a dialog's buttons), none at all.
        for path in [vec![shortcuts::MODAL, "TextInput"], vec![shortcuts::MODAL]] {
            for key in typed_keys() {
                for action in run(&keymap, &path, &[key.as_str()]) {
                    assert!(
                        action.starts_with("text_input::"),
                        "{key} in {path:?} runs {action}"
                    );
                }
            }
            // Sequences too (G then I: Inbox).
            for second in ["i", "s", "d", "t", "a", "b", "l"] {
                let actions = run(&keymap, &path, &["g", second]);
                assert!(
                    actions.is_empty(),
                    "g {second} in {path:?} runs {actions:?}"
                );
            }
        }
        // A field in a sheet moves and deletes by word and line as anywhere else.
        for (key, action) in [
            ("alt-left", "text_input::WordLeft"),
            ("alt-shift-right", "text_input::SelectWordRight"),
            ("alt-backspace", "text_input::DeleteWordLeft"),
            ("cmd-backspace", "text_input::DeleteToStart"),
            ("shift-cmd-left", "text_input::SelectToStart"),
        ] {
            assert_eq!(
                run(&keymap, &[shortcuts::MODAL, "TextInput"], &[key]),
                [action]
            );
        }
        // Escape still closes the sheet.
        assert_eq!(
            run(&keymap, &[shortcuts::MODAL, "TextInput"], &["escape"]),
            ["nimbra::Dismiss"]
        );
    }

    #[test]
    fn the_same_keys_act_without_a_sheet() {
        // What a sheet turns off, so that the test above checks something.
        let keymap = keymap();
        assert_eq!(run(&keymap, &["Mail"], &["c"]), ["nimbra::Compose"]);
        assert_eq!(run(&keymap, &["Mail"], &["g", "i"]), ["nimbra::GoInbox"]);
        assert_eq!(
            run(&keymap, &["Composer", "TextInput"], &["cmd-enter"]),
            ["nimbra::SendMail"]
        );
    }

    #[test]
    fn a_field_keeps_its_word_and_line_keys() {
        // In the composer's fields and the search field, the field's own meaning wins:
        // ⌘⌫ deletes to the start of the line there, and trashes only in the list.
        let keymap = keymap();
        for path in [
            vec!["Mail", "Composer", "TextInput"],
            vec!["Mail", "TextInput"],
        ] {
            for (key, action) in [
                ("alt-left", "text_input::WordLeft"),
                ("alt-right", "text_input::WordRight"),
                ("alt-shift-left", "text_input::SelectWordLeft"),
                ("alt-shift-right", "text_input::SelectWordRight"),
                ("shift-cmd-left", "text_input::SelectToStart"),
                ("shift-cmd-right", "text_input::SelectToEnd"),
                ("shift-home", "text_input::SelectToStart"),
                ("shift-end", "text_input::SelectToEnd"),
                ("alt-backspace", "text_input::DeleteWordLeft"),
                ("alt-delete", "text_input::DeleteWordRight"),
                ("cmd-backspace", "text_input::DeleteToStart"),
                ("cmd-delete", "text_input::DeleteToEnd"),
                ("ctrl-e", "text_input::End"),
                ("ctrl-a", "text_input::SelectAll"),
            ] {
                assert_eq!(run(&keymap, &path, &[key]), [action], "{key} in {path:?}");
            }
        }
        assert_eq!(
            run(&keymap, &["Mail"], &["cmd-backspace"]),
            ["nimbra::Trash"]
        );
    }
}
