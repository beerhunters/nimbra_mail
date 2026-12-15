//! Nimbra in the tray: closing the main window leaves Nimbra running, checking for mail and
//! notifying, with its icon in the tray (Windows, Linux) to bring the window back.
//!
//! How the window goes away depends on the system:
//! - macOS hides it (`blur::set_visible`), as it always has: the Dock brings it back.
//! - Windows hides it too (`ShowWindow`), and shows it again as it was.
//! - Linux cannot hide a window (Wayland has no such thing), so the window closes and the
//!   app is kept here, away (`AWAY`): the next main window opens around it, as it was, with
//!   its mail, accounts and checks never stopped (`main::open_main_window`). What lived in
//!   the window goes first (`Nimbra::leave_window`).

use std::cell::{Cell, RefCell};

use gpui::{App, AppContext as _, Entity, Window};

use crate::app::Nimbra;

#[cfg(target_os = "linux")]
#[path = "tray_linux.rs"]
mod platform;
#[cfg(target_os = "windows")]
#[path = "tray_windows.rs"]
mod platform;
#[cfg(target_os = "macos")]
#[path = "tray_macos.rs"]
mod platform;
#[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
mod platform {
    pub struct Labels {
        pub open: String,
        pub check: String,
        pub quit: String,
    }
    pub fn install(_labels: Labels) -> bool {
        false
    }
    pub fn remove() {}
    pub fn available() -> bool {
        false
    }
}

/// What was clicked: the icon (Open) or an item of its menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Clicked {
    Open,
    Compose,
    Calendar,
    Check,
    Quit,
}

thread_local! {
    /// Linux: the app whose window closed to the tray, until a window opens around it again.
    static AWAY: RefCell<Option<Entity<Nimbra>>> = const { RefCell::new(None) };
    /// The icon shows: there is a tray to go back to.
    static SHOWN: Cell<bool> = const { Cell::new(false) };
    /// The setting, as loaded at launch and changed since (`TrayPrefs::keep_in_tray`).
    static KEPT: Cell<bool> = const { Cell::new(true) };
}

/// The tray's preferences, only the desktop app's: kept in `tray.json` in the data folder.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct TrayPrefs {
    /// Nimbra's icon in the tray (the menu bar on macOS), and closing the window leaves
    /// Nimbra running there. On unless turned off.
    pub keep_in_tray: bool,
}

impl Default for TrayPrefs {
    fn default() -> Self {
        TrayPrefs { keep_in_tray: true }
    }
}

fn prefs_path() -> Option<std::path::PathBuf> {
    crate::folders::data_file("tray.json")
}

/// The saved preferences; the defaults where none are saved (or the file isn't understood).
pub fn load() -> TrayPrefs {
    crate::window_frame::kept()
        .then(prefs_path)
        .flatten()
        .and_then(|path| std::fs::read(path).ok())
        .map(|bytes| parse(&bytes))
        .unwrap_or_default()
}

fn parse(bytes: &[u8]) -> TrayPrefs {
    serde_json::from_slice(bytes).unwrap_or_default()
}

/// Saves them off the main thread, written whole or not at all.
fn save(prefs: TrayPrefs) {
    let Some(path) = prefs_path().filter(|_| crate::window_frame::kept()) else {
        return;
    };
    std::thread::spawn(move || {
        let partial = path.with_extension("json.partial");
        let written = path
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| serde_json::to_vec(&prefs).map_err(std::io::Error::other))
            .and_then(|json| std::fs::write(&partial, json))
            .and_then(|()| std::fs::rename(&partial, &path));
        if written.is_err() {
            eprintln!("nimbra: could not save the tray's preferences");
        }
    });
}

/// Shows the icon in the tray as the app starts, unless turned off.
pub fn install() {
    let on = load().keep_in_tray;
    KEPT.with(|k| k.set(on));
    if on {
        show_icon();
    }
}

/// Whether Nimbra is kept in the tray (the setting, whether or not this desktop has one).
pub fn kept_in_tray() -> bool {
    KEPT.with(Cell::get)
}

/// Turns keeping Nimbra in the tray on or off (Settings › General): the icon comes or goes
/// at once.
pub fn set_kept_in_tray(on: bool) {
    KEPT.with(|k| k.set(on));
    save(TrayPrefs { keep_in_tray: on });
    if on {
        show_icon();
    } else {
        hide_icon();
    }
}

/// Whether this desktop can show a tray icon (Linux: one with a tray; plain GNOME has
/// none without an extension).
pub fn available() -> bool {
    SHOWN.with(Cell::get) || platform::available()
}

/// Shows the unread count beside the tray icon where supported (macOS menu bar).
pub fn set_unread(count: u32) {
    #[cfg(target_os = "macos")]
    platform::set_unread(count);
    #[cfg(not(target_os = "macos"))]
    let _ = count;
}

/// Updates the upcoming-meeting quick-join item in the tray menu (macOS menu bar).
pub fn set_next_meeting(info: Option<(String, String)>) {
    #[cfg(target_os = "macos")]
    platform::set_next_meeting(info);
    #[cfg(not(target_os = "macos"))]
    let _ = info;
}

fn show_icon() {
    if SHOWN.with(Cell::get) {
        return;
    }
    let shown = platform::install(platform::Labels {
        open: t!("tray-open").to_string(),
        check: t!("tray-check").to_string(),
        quit: t!("tray-quit").to_string(),
    });
    SHOWN.with(|s| s.set(shown));
}

fn hide_icon() {
    platform::remove();
    SHOWN.with(|s| s.set(false));
}

/// Whether closing the main window keeps Nimbra in the tray: there is one to come back
/// from. macOS hides the window in any case (the Dock brings it back).
pub fn keeps(_cx: &App) -> bool {
    !cfg!(target_os = "macos") && SHOWN.with(Cell::get)
}

/// Whether the app is away in the tray with no window (Linux): closing its last window
/// must not quit it.
pub fn holds_app() -> bool {
    AWAY.with(|away| away.borrow().is_some())
}

/// Closes the main window to the tray.
pub fn put_away(window: &mut Window, cx: &mut App) {
    #[cfg(target_os = "linux")]
    {
        let Some(Some(app)) = window.root::<Nimbra>() else {
            return;
        };
        app.update(cx, |app, cx| app.leave_window(cx));
        AWAY.with(|away| *away.borrow_mut() = Some(app));
        window.remove_window();
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = cx;
        crate::blur::set_visible(window, false);
    }
}

/// The argument the login entries start Nimbra with (`system::set_open_at_login`).
pub const AT_LOGIN: &str = "--background";

/// Whether Nimbra was opened at login, by its own login entry.
pub fn launched_at_login() -> bool {
    std::env::args().skip(1).any(|arg| arg == AT_LOGIN)
}

/// Linux: starts the app away in the tray, with no window yet. False elsewhere, where the
/// window opens and is hidden instead.
pub fn start_away(cx: &mut App) -> bool {
    if !cfg!(target_os = "linux") {
        return false;
    }
    let app = cx.new(Nimbra::new);
    AWAY.with(|away| *away.borrow_mut() = Some(app));
    true
}

/// Brings the main window back from the tray. False when it was not away (Linux).
pub fn bring_back(cx: &mut App) -> bool {
    let Some(app) = AWAY.with(|away| away.borrow_mut().take()) else {
        return false;
    };
    crate::open_main_window(cx, Some(app));
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nimbra_stays_in_the_tray_unless_turned_off() {
        assert!(TrayPrefs::default().keep_in_tray);
        assert!(parse(b"{}").keep_in_tray);
        assert!(!parse(br#"{"keep_in_tray":false}"#).keep_in_tray);
        assert!(parse(b"not json").keep_in_tray);
    }

    #[test]
    fn the_login_argument_is_one_the_app_reads() {
        assert_eq!(AT_LOGIN, "--background");
        assert!(AT_LOGIN.starts_with("--"));
    }
}
