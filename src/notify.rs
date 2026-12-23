//! System notifications for new mail.
//!
//! On a Mac through the UserNotifications framework; on Windows as toasts
//! (`notify_windows.rs`), and on Linux through the desktop's notification server
//! (`freedesktop::notifications`), which look and act the same. The Mac's framework needs a
//! real app bundle (it identifies the app by its bundle id), so nothing happens when the
//! bare binary is run with `cargo run`. Banners show whether or not Nimbra is the front app
//! (see `show_while_active`).
//!
//! A notification's id is `acct:<account>:<thread>` (older ones: a bare thread id, of the
//! account shown). Each account's are grouped together; a thread's has Archive and Mark as
//! Read; answers reach the app as `integration::Event::Notification`.

#![cfg_attr(
    not(any(target_os = "macos", target_os = "windows", target_os = "linux")),
    allow(dead_code)
)]

use crate::integration::NoteAction;
use gpui::SharedString;
use nimbra_core::settings::NotificationAction;

#[cfg(target_os = "windows")]
#[path = "notify_windows.rs"]
mod toasts;
#[cfg(target_os = "windows")]
use toasts::read_settings;
#[cfg(target_os = "windows")]
pub use toasts::{
    accepts_notifications, forward, launch_link, preview_sound, request_permission, show_from,
    show_while_active, welcome_sound, withdraw,
};

/// What a notification is about. `thread` is "more" for the summary of several.
#[derive(Debug, PartialEq, Eq)]
struct About {
    account: Option<String>,
    thread: String,
}

/// What notification `id` is about, as the account (when known) and the thread.
#[cfg(target_os = "linux")]
pub(crate) fn about_note(id: &str) -> Option<(Option<String>, String)> {
    about(id).map(|about| (about.account, about.thread))
}

fn about(id: &str) -> Option<About> {
    if id == "test" {
        return None;
    }
    Some(
        match id
            .strip_prefix("acct:")
            .and_then(|rest| rest.split_once(':'))
        {
            Some((account, thread)) => About {
                account: Some(account.to_string()),
                thread: thread.to_string(),
            },
            None => About {
                account: None,
                thread: id.to_string(),
            },
        },
    )
}

/// The ids a thread's notification may have been shown under (on a Mac).
#[cfg_attr(target_os = "windows", allow(dead_code))]
fn ids_of(account: &str, thread: &str) -> [String; 2] {
    [format!("acct:{account}:{thread}"), thread.to_string()]
}

#[cfg_attr(any(target_os = "windows", target_os = "linux"), allow(dead_code))]
const CATEGORY: &str = "thread";
#[cfg(target_os = "macos")]
const MEETING_CATEGORY: &str = "meeting";
#[cfg(target_os = "macos")]
const MEETING_JOIN: &str = "join";
pub(crate) const ARCHIVE: &str = "archive";
pub(crate) const MARK_READ: &str = "read";
pub(crate) const TRASH: &str = "trash";

#[cfg(target_os = "macos")]
static MEETING_URLS: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<String, String>>> =
    std::sync::LazyLock::new(Default::default);

pub(crate) fn action_of(identifier: &str) -> NoteAction {
    match identifier {
        ARCHIVE => NoteAction::Archive,
        MARK_READ => NoteAction::MarkRead,
        TRASH => NoteAction::Trash,
        _ => NoteAction::Open,
    }
}

/// The buttons mail notifications show (Settings › Notifications), a bit for each of
/// `NotificationAction::ALL`: Archive and Mark as Read until the settings are read.
static BUTTONS: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0b011);

/// Mail notifications show `actions` from now on. A Mac's are registered again with
/// `set_buttons`, which this leaves to its caller (at launch, before the center is set up).
pub fn set_actions(actions: &[NotificationAction]) {
    BUTTONS.store(bits_of(actions), std::sync::atomic::Ordering::Relaxed);
}

fn bits_of(actions: &[NotificationAction]) -> u8 {
    NotificationAction::ALL
        .iter()
        .enumerate()
        .filter(|(_, action)| actions.contains(action))
        .fold(0u8, |bits, (i, _)| bits | 1 << i)
}

/// The buttons a mail notification shows now, in order: each one's identifier and its
/// label in the language shown.
pub(crate) fn buttons() -> Vec<(&'static str, SharedString)> {
    buttons_in(BUTTONS.load(std::sync::atomic::Ordering::Relaxed))
}

fn buttons_in(bits: u8) -> Vec<(&'static str, SharedString)> {
    NotificationAction::ALL
        .iter()
        .enumerate()
        .filter(|(i, _)| bits & 1 << i != 0)
        .map(|(_, action)| match action {
            NotificationAction::Archive => (ARCHIVE, t!("system-notification-archive")),
            NotificationAction::MarkRead => (MARK_READ, t!("system-notification-mark-read")),
            NotificationAction::Trash => (TRASH, t!("system-notification-trash")),
        })
        .collect()
}

/// Whether notifications can work in this process.
#[cfg(target_os = "macos")]
#[allow(unexpected_cfgs)] // emitted by the objc crate's macros
pub fn available() -> bool {
    use objc::runtime::Object;
    use objc::{class, msg_send, sel, sel_impl};
    // SAFETY: plain message sends to NSBundle on the main thread.
    unsafe {
        let bundle: *mut Object = msg_send![class!(NSBundle), mainBundle];
        let id: *mut Object = msg_send![bundle, bundleIdentifier];
        !id.is_null()
    }
}

#[cfg(target_os = "macos")]
#[link(name = "UserNotifications", kind = "framework")]
unsafe extern "C" {}

/// An autoreleased NSString.
#[cfg(target_os = "macos")]
#[allow(unexpected_cfgs)]
unsafe fn ns_string(text: &str) -> *mut objc::runtime::Object {
    use objc::runtime::Object;
    use objc::{class, msg_send, sel, sel_impl};
    // SAFETY: the bytes are valid for their length and copied by the string.
    unsafe {
        let object: *mut Object = msg_send![class!(NSString), alloc];
        let object: *mut Object =
            msg_send![object, initWithBytes: text.as_ptr() length: text.len() encoding: 4usize];
        msg_send![object, autorelease]
    }
}

#[cfg(target_os = "macos")]
#[allow(unexpected_cfgs)]
unsafe fn rust_string(string: *mut objc::runtime::Object) -> Option<String> {
    use objc::{msg_send, sel, sel_impl};
    if string.is_null() {
        return None;
    }
    // SAFETY: a live NSString; its UTF-8 bytes are copied before returning.
    unsafe {
        let utf8: *const std::os::raw::c_char = msg_send![string, UTF8String];
        (!utf8.is_null()).then(|| {
            std::ffi::CStr::from_ptr(utf8)
                .to_string_lossy()
                .into_owned()
        })
    }
}

#[cfg(target_os = "macos")]
#[allow(unexpected_cfgs)]
unsafe fn center() -> *mut objc::runtime::Object {
    use objc::{class, msg_send, sel, sel_impl};
    // SAFETY: only called inside an app bundle (`available`).
    unsafe { msg_send![class!(UNUserNotificationCenter), currentNotificationCenter] }
}

/// Whether macOS lets Nimbra badge its icon (Notifications settings), as last read. Until
/// read, and outside an app bundle, it does.
static BADGES: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

pub fn badges_allowed() -> bool {
    BADGES.load(std::sync::atomic::Ordering::Relaxed)
}

/// Whether macOS lets Nimbra show notifications, as last read; like `BADGES`.
static ALERTS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

pub fn alerts_allowed() -> bool {
    ALERTS.load(std::sync::atomic::Ordering::Relaxed)
}

/// Logs (to stderr) whether macOS currently allows this app to notify. Diagnostic only:
/// prints a status number, never any mail content.
pub fn log_permission() {
    read_settings(true);
}

/// Reads again whether badges are allowed (they are changed in System Settings).
pub fn refresh_settings() {
    read_settings(false);
}

#[cfg(target_os = "macos")]
#[allow(unexpected_cfgs)]
fn read_settings(log: bool) {
    use objc::runtime::Object;
    use objc::{msg_send, sel, sel_impl};
    if !available() {
        if log {
            eprintln!("nimbra: notifications unavailable (not running from Nimbra.app)");
        }
        return;
    }
    let handler = block::ConcreteBlock::new(move |settings: *mut Object| {
        if settings.is_null() {
            return;
        }
        // Status: 0 not decided, 1 denied, 2 allowed, 3 provisional, 4 ephemeral.
        // A setting: 0 not supported, 1 disabled, 2 enabled.
        // SAFETY: the framework passes a live UNNotificationSettings.
        let (status, alert, badge): (isize, isize, isize) = unsafe {
            (
                msg_send![settings, authorizationStatus],
                msg_send![settings, alertSetting],
                msg_send![settings, badgeSetting],
            )
        };
        if log {
            eprintln!("nimbra: notification permission status={status} alerts={alert}");
        }
        let allowed = badge != 1;
        let alerts = status != 1 && alert != 1;
        let badges_changed = BADGES.swap(allowed, std::sync::atomic::Ordering::Relaxed) != allowed;
        let alerts_changed = ALERTS.swap(alerts, std::sync::atomic::Ordering::Relaxed) != alerts;
        if badges_changed || alerts_changed {
            crate::integration::post(crate::integration::Event::BadgeSetting);
        }
    })
    .copy();
    // SAFETY: main thread, inside an app bundle; the block is heap-copied and called on a
    // background queue, where it only reads numbers and posts an event.
    unsafe {
        let _: () = msg_send![center(), getNotificationSettingsWithCompletionHandler: &*handler];
    }
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn read_settings(_log: bool) {}

/// Lets banners appear while Nimbra is the front app too (by default macOS drops a
/// notification silently when its app is active), takes the answers to notifications, and
/// registers the actions on a thread's notification.
#[cfg(target_os = "macos")]
#[allow(unexpected_cfgs)]
pub fn show_while_active() {
    use objc::declare::ClassDecl;
    use objc::runtime::{Class, Object, Protocol, Sel};
    use objc::{class, msg_send, sel, sel_impl};
    use std::sync::Once;

    // Banner, list (Notification Center) and sound.
    const PRESENT: usize = (1 << 4) | (1 << 3) | (1 << 1);

    extern "C" fn will_present(
        _: &Object,
        _: Sel,
        _center: *mut Object,
        _notification: *mut Object,
        handler: *mut Object,
    ) {
        if handler.is_null() {
            return;
        }
        // SAFETY: the framework passes a live completion block taking the options.
        let handler = handler as *mut block::Block<(usize,), ()>;
        unsafe { (*handler).call((PRESENT,)) };
    }

    // May be called on any thread: it only reads the response and posts an event.
    extern "C" fn did_receive(
        _: &Object,
        _: Sel,
        _center: *mut Object,
        response: *mut Object,
        handler: *mut Object,
    ) {
        // SAFETY: the framework passes a live UNNotificationResponse and completion block;
        // strings are copied out before returning, inside a pool of our own.
        unsafe {
            objc::rc::autoreleasepool(|| {
                if response.is_null() {
                    return;
                }
                let action = rust_string(msg_send![response, actionIdentifier]);
                let notification: *mut Object = msg_send![response, notification];
                if notification.is_null() {
                    return;
                }
                let request: *mut Object = msg_send![notification, request];
                if request.is_null() {
                    return;
                }
                let id = rust_string(msg_send![request, identifier]);
                if let Some(meeting_id) = id.as_deref().filter(|s| s.starts_with("meeting:")) {
                    let act = action.as_deref().unwrap_or_default();
                    let clicked_join = act == MEETING_JOIN
                        || act == "com.apple.UNNotificationDefaultActionIdentifier"
                        || act.is_empty();
                    let url = MEETING_URLS
                        .lock()
                        .ok()
                        .and_then(|mut map| map.remove(meeting_id));
                    if clicked_join && let Some(url) = url {
                        crate::calendar_macos::open_meeting_url(&url);
                    }
                    return;
                }
                if let Some(about) = id.as_deref().and_then(about) {
                    crate::integration::post(crate::integration::Event::Notification {
                        account: about.account,
                        thread: about.thread,
                        action: action_of(action.as_deref().unwrap_or_default()),
                    });
                }
            });
            if !handler.is_null() {
                let handler = handler as *mut block::Block<(), ()>;
                (*handler).call(());
            }
        }
    }

    static SET: Once = Once::new();
    if !available() {
        return;
    }
    SET.call_once(|| {
        let Some(mut decl) = ClassDecl::new("NimbraNotificationDelegate", class!(NSObject)) else {
            return;
        };
        if let Some(protocol) = Protocol::get("UNUserNotificationCenterDelegate") {
            decl.add_protocol(protocol);
        }
        // SAFETY: the signatures match the delegate methods
        // userNotificationCenter:willPresentNotification:withCompletionHandler: and
        // userNotificationCenter:didReceiveNotificationResponse:withCompletionHandler:.
        unsafe {
            decl.add_method(
                sel!(userNotificationCenter:willPresentNotification:withCompletionHandler:),
                will_present as extern "C" fn(&Object, Sel, *mut Object, *mut Object, *mut Object),
            );
            decl.add_method(
                sel!(userNotificationCenter:didReceiveNotificationResponse:withCompletionHandler:),
                did_receive as extern "C" fn(&Object, Sel, *mut Object, *mut Object, *mut Object),
            );
        }
        decl.register();
        let Some(class) = Class::get("NimbraNotificationDelegate") else {
            return;
        };
        // SAFETY: main thread; the delegate is created once and deliberately never freed,
        // because the notification center only keeps a weak reference to it.
        unsafe {
            let delegate: *mut Object = msg_send![class, new];
            let center = center();
            let _: () = msg_send![center, setDelegate: delegate];
        }
        set_buttons();
    });
}

/// Gives a mail notification its buttons (`buttons`), in the language shown; again after
/// the language or the buttons change, so the next notification's follow them.
#[cfg(target_os = "macos")]
#[allow(unexpected_cfgs)]
pub fn set_buttons() {
    use objc::runtime::Object;
    use objc::{class, msg_send, sel, sel_impl};

    if !available() {
        return;
    }
    // SAFETY: main thread. The actions, category and set are autoreleased and retained by
    // the center, which replaces the categories it had.
    unsafe {
        let center = center();
        // No options: the action runs without bringing Nimbra forward.
        let action = |id: &str, title: &str| -> *mut Object {
            msg_send![class!(UNNotificationAction),
                actionWithIdentifier: ns_string(id) title: ns_string(title) options: 0usize]
        };
        let actions: Vec<*mut Object> = buttons()
            .iter()
            .map(|(id, label)| action(id, label))
            .collect();
        if actions.iter().any(|a| a.is_null()) {
            return;
        }
        let actions: *mut Object = msg_send![class!(NSArray),
            arrayWithObjects: actions.as_ptr() count: actions.len()];
        let intents: *mut Object = msg_send![class!(NSArray), array];
        let category: *mut Object = msg_send![class!(UNNotificationCategory),
            categoryWithIdentifier: ns_string(CATEGORY)
                           actions: actions
                 intentIdentifiers: intents
                           options: 0usize];
        if category.is_null() {
            return;
        }
        let join_action = action(MEETING_JOIN, "Подключиться");
        let join_actions: *mut Object = msg_send![class!(NSArray),
            arrayWithObjects: &join_action as *const *mut Object count: 1usize];
        let meeting_category: *mut Object = msg_send![class!(UNNotificationCategory),
            categoryWithIdentifier: ns_string(MEETING_CATEGORY)
                           actions: join_actions
                 intentIdentifiers: intents
                           options: 0usize];
        let categories: *mut Object = if !meeting_category.is_null() {
            let list = [category, meeting_category];
            msg_send![class!(NSSet), setWithObjects: list.as_ptr() count: list.len()]
        } else {
            msg_send![class!(NSSet), setWithObject: category]
        };
        let _: () = msg_send![center, setNotificationCategories: categories];
    }
}

/// Posts a macOS notification for an upcoming calendar meeting with a "Подключиться" button.
#[cfg(target_os = "macos")]
#[allow(unexpected_cfgs)]
pub fn show_meeting(event_id: &str, title: &str, subtitle: &str, url: &str) {
    use objc::runtime::Object;
    use objc::{class, msg_send, sel, sel_impl};

    if !available() || !crate::meeting_links::is_safe_meeting_url(url) {
        return;
    }
    let note_id = format!("meeting:{event_id}");
    if let Ok(mut map) = MEETING_URLS.lock() {
        if map.len() > 64 {
            map.clear();
        }
        map.insert(note_id.clone(), url.to_string());
    }
    unsafe {
        objc::rc::autoreleasepool(|| {
            let content: *mut Object = msg_send![class!(UNMutableNotificationContent), new];
            if content.is_null() {
                return;
            }
            let _: () = msg_send![content, setTitle: ns_string(title)];
            let _: () = msg_send![content, setSubtitle: ns_string(subtitle)];
            let _: () = msg_send![content, setBody: ns_string("Нажмите, чтобы подключиться к встрече")];
            let _: () = msg_send![content, setCategoryIdentifier: ns_string(MEETING_CATEGORY)];
            let sound: *mut Object = msg_send![class!(UNNotificationSound), defaultSound];
            let _: () = msg_send![content, setSound: sound];
            let nil: *mut Object = std::ptr::null_mut();
            let request: *mut Object = msg_send![
                class!(UNNotificationRequest),
                requestWithIdentifier: ns_string(&note_id)
                              content: content
                              trigger: nil
            ];
            let _: () = msg_send![content, release];
            if !request.is_null() {
                let _: () = msg_send![center(), addNotificationRequest: request withCompletionHandler: nil];
            }
        });
    }
}

#[cfg(not(target_os = "macos"))]
pub fn show_meeting(_event_id: &str, _title: &str, _subtitle: &str, _url: &str) {}

/// Wait for the system's answer before trying a sample notification. An error
/// differs from a user declining permission.
#[cfg(target_os = "macos")]
#[allow(unexpected_cfgs)]
pub async fn authorize() -> Option<bool> {
    use objc::runtime::{BOOL, Object, YES};
    use objc::{msg_send, sel, sel_impl};
    if !available() {
        return None;
    }
    const OPTIONS: usize = (1 << 2) | (1 << 1) | 1;
    let (done, answer) = futures::channel::oneshot::channel();
    {
        let done = std::cell::Cell::new(Some(done));
        let handler = block::ConcreteBlock::new(move |granted: BOOL, error: *mut Object| {
            if let Some(done) = done.take() {
                let result = if error.is_null() {
                    Some(granted == YES)
                } else {
                    // SAFETY: the authorization callback supplies a live NSError.
                    unsafe { log_error("authorization", error) };
                    None
                };
                done.send(result).ok();
            }
        })
        .copy();
        // SAFETY: main thread, inside an app bundle. The framework copies the
        // completion block and keeps it until the answer arrives.
        unsafe {
            let _: () = msg_send![center(), requestAuthorizationWithOptions: OPTIONS
                                                     completionHandler: &*handler];
        }
    }
    let result = answer.await.ok().flatten();
    log_permission();
    result
}

/// Log only the system domain and numeric code. NSError's description and user
/// info can contain details of the message.
#[cfg(target_os = "macos")]
#[allow(unexpected_cfgs)]
unsafe fn log_error(step: &str, error: *mut objc::runtime::Object) {
    use objc::{msg_send, sel, sel_impl};
    // SAFETY: callers check the NSError passed to a completion block for null.
    unsafe {
        let code: isize = msg_send![error, code];
        let domain = rust_string(msg_send![error, domain]).unwrap_or_default();
        eprintln!("nimbra: notification {step} failed ({domain} {code})");
    }
}

#[cfg(not(target_os = "macos"))]
pub async fn authorize() -> Option<bool> {
    request_permission();
    log_permission();
    Some(alerts_allowed())
}

pub async fn start_notifications(test: bool) {
    let allowed = authorize().await;
    if should_test(test, allowed) {
        show("test", "Nimbra", &t!("app-mailbox-notify-test"), true);
    }
}

fn should_test(test: bool, allowed: Option<bool>) -> bool {
    test && allowed == Some(true)
}

thread_local! {
    /// The sound being previewed: kept until it is done, or it would stop at once.
    static PLAYING: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
}

/// Plays the mail sound now (Settings' preview), as a notification would. Nothing when the
/// app has no sound of its own (a bare debug binary).
#[cfg(target_os = "macos")]
pub fn preview_sound() {
    play(MAIL_SOUND);
}

/// The hello that greets a new user, with the first screen's animation.
#[cfg(target_os = "macos")]
pub fn welcome_sound() {
    play("welcome.caf");
}

/// Plays one of the app's own sounds (in its Resources) now. Nothing when it has none (a
/// bare debug binary).
#[cfg(target_os = "macos")]
#[allow(unexpected_cfgs)]
fn play(name: &str) {
    use objc::runtime::Object;
    use objc::{class, msg_send, sel, sel_impl};
    let bundled = std::env::current_exe()
        .ok()
        .and_then(|exe| Some(exe.parent()?.parent()?.join("Resources").join(name)));
    // A debug build run from the repo plays them from assets/sounds.
    #[cfg(debug_assertions)]
    let bundled = bundled.filter(|path| path.exists()).or_else(|| {
        Some(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("assets/sounds")
                .join(name),
        )
    });
    let Some(path) = bundled.filter(|path| path.exists()) else {
        return;
    };
    // SAFETY: main thread; an NSSound made here and kept (retained) in PLAYING until the
    // next one replaces it, so it plays to the end.
    unsafe {
        if let Some(old) = PLAYING.with(|p| p.take()) {
            let old = old as *mut Object;
            let _: () = msg_send![old, stop];
            let _: () = msg_send![old, release];
        }
        let sound: *mut Object = msg_send![class!(NSSound), alloc];
        let sound: *mut Object = msg_send![sound, initWithContentsOfFile: ns_string(&path.to_string_lossy())
                                                   byReference: true];
        if sound.is_null() {
            return;
        }
        let _: bool = msg_send![sound, play];
        PLAYING.with(|p| p.set(Some(sound as usize)));
    }
}

#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
pub fn preview_sound() {}

#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
pub fn welcome_sound() {}

/// The sound every mail notification plays: a file in the app's Resources (macOS takes
/// AIFF, WAV or CAF of up to 30 seconds).
#[cfg(target_os = "macos")]
const MAIL_SOUND: &str = "mail.caf";

/// The name the chime is installed under in `~/Library/Sounds`.
#[cfg(target_os = "macos")]
const INSTALLED_SOUND: &str = "Nimbra.caf";

/// Puts the chime where notifications can find it, once a run, and gives its name. macOS
/// looks for a notification's sound in `~/Library/Sounds` (an app outside the App Store
/// has no container of its own), not in the app, so it is copied there, and again when a
/// new version brings a different one. `None` when the app has no chime (a bare debug
/// binary) or it cannot be copied: the system's sound plays then.
#[cfg(target_os = "macos")]
fn mail_sound() -> Option<&'static str> {
    static INSTALLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    let installed = *INSTALLED.get_or_init(|| {
        let install = || -> Option<()> {
            let exe = std::env::current_exe().ok()?;
            let bundled =
                std::fs::read(exe.parent()?.parent()?.join("Resources").join(MAIL_SOUND)).ok()?;
            let sounds = std::path::Path::new(&std::env::var_os("HOME")?).join("Library/Sounds");
            let target = sounds.join(INSTALLED_SOUND);
            if std::fs::read(&target).ok().as_deref() != Some(bundled.as_slice()) {
                std::fs::create_dir_all(&sounds).ok()?;
                // Written whole, then renamed into place.
                let partial = sounds.join(".Nimbra.caf.partial");
                std::fs::write(&partial, &bundled).ok()?;
                std::fs::rename(&partial, &target).ok()?;
            }
            Some(())
        };
        install().is_some()
    });
    installed.then_some(INSTALLED_SOUND)
}

/// Opens macOS System Settings directly on the Notifications pane.
pub fn open_system_settings() {
    #[cfg(target_os = "macos")]
    let _ = std::process::Command::new("/usr/bin/open")
        .arg("x-apple.systempreferences:com.apple.Notifications-Settings.extension")
        .spawn();
}

/// Sends a test notification right now (and shows the built-in fallback banner if macOS
/// currently blocks `UNUserNotificationCenter`).
pub fn send_test(sound: bool, cx: &mut gpui::App) {
    refresh_settings();
    show(
        "test",
        "Nimbra",
        "Тестовое уведомление — пуши работают!",
        sound,
    );
    if !alerts_allowed() {
        show_mail_fallback(
            "test".to_string(),
            "Nimbra".to_string(),
            "Уведомления macOS отключены — показан резервный баннер".to_string(),
            sound,
            cx,
        );
    }
}

/// Built-in floating top-right banner used as a fallback when macOS blocks
/// `UNUserNotificationCenter` (`alerts_allowed() == false`). Clicking opens the thread.
pub fn show_mail_fallback(
    id: String,
    title: String,
    body: String,
    sound: bool,
    cx: &mut gpui::App,
) {
    use gpui::{
        AppContext as _, InteractiveElement, IntoElement, ParentElement, Render,
        StatefulInteractiveElement, Styled, Window, WindowBounds, WindowKind, WindowOptions, div,
        point, px, size,
    };

    if sound {
        preview_sound();
    }

    const CARD_W: f32 = 340.;
    const CARD_H: f32 = 82.;
    const MARGIN: f32 = 14.;
    let slot = crate::popup_stack::PopupSlot::acquire(CARD_H);
    let win_w = CARD_W + MARGIN * 2.;
    let win_h = CARD_H + MARGIN * 2.;
    let display = cx.primary_display();
    let (display_id, origin) = match display {
        Some(d) => {
            let b = d.bounds();
            let x = b.origin.x + b.size.width - px(win_w) - px(12.);
            let y = b.origin.y + px(36. + slot.top_offset);
            (Some(d.id()), point(x, y))
        }
        None => (None, point(px(40.), px(40. + slot.top_offset))),
    };
    let bounds = gpui::Bounds {
        origin,
        size: size(px(win_w), px(win_h)),
    };

    struct FallbackBanner {
        id: String,
        title: SharedString,
        body: SharedString,
        _slot: crate::popup_stack::PopupSlot,
    }

    impl Render for FallbackBanner {
        fn render(
            &mut self,
            window: &mut Window,
            cx: &mut gpui::Context<Self>,
        ) -> impl IntoElement {
            let dark = matches!(
                window.appearance(),
                gpui::WindowAppearance::Dark | gpui::WindowAppearance::VibrantDark
            );
            let t = crate::theme::Theme::of(dark);
            let note_id = self.id.clone();
            div()
                .size_full()
                .p(crate::ui::dp(MARGIN))
                .font_family(crate::theme::SANS)
                .child(
                    div()
                        .id("mail-fallback-banner")
                        .w(crate::ui::dp(CARD_W))
                        .h(crate::ui::dp(CARD_H))
                        .rounded(crate::ui::dp(12.))
                        .bg(t.raised)
                        .border_1()
                        .border_color(t.border_strong)
                        .shadow_lg()
                        .px(crate::ui::dp(14.))
                        .py(crate::ui::dp(10.))
                        .cursor_pointer()
                        .flex()
                        .flex_col()
                        .justify_center()
                        .gap(crate::ui::dp(3.))
                        .on_click(cx.listener(move |_, _, window, _| {
                            if let Some(a) = about(&note_id) {
                                crate::integration::post(crate::integration::Event::Notification {
                                    account: a.account,
                                    thread: a.thread,
                                    action: NoteAction::Open,
                                });
                            }
                            window.remove_window();
                        }))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(crate::ui::dp(8.))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_size(crate::ui::dp(13.))
                                        .font_weight(gpui::FontWeight::SEMIBOLD)
                                        .text_color(t.text)
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .text_ellipsis()
                                        .child(self.title.clone()),
                                )
                                .child(
                                    div()
                                        .text_size(crate::ui::dp(10.5))
                                        .text_color(t.violet)
                                        .child("Nimbra"),
                                ),
                        )
                        .child(
                            div()
                                .text_size(crate::ui::dp(12.))
                                .text_color(t.text2)
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .child(self.body.clone()),
                        ),
                )
        }
    }

    let _ = cx.open_window_sync(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: None,
            kind: WindowKind::PopUp,
            display_id,
            focus: false,
            is_movable: false,
            is_resizable: false,
            is_minimizable: false,
            window_background: gpui::WindowBackgroundAppearance::Transparent,
            ..Default::default()
        },
        |window, cx| {
            crate::blur::no_window_shadow(window);
            #[cfg(target_os = "macos")]
            #[allow(unexpected_cfgs)]
            if let Some(ns_window) = crate::appkit::ns_window(window) {
                use objc::{msg_send, sel, sel_impl};
                const LEVEL: isize = 25;
                const BEHAVIOR: usize = (1 << 0) | (1 << 8);
                unsafe {
                    let _: () = msg_send![ns_window, setLevel: LEVEL];
                    let _: () = msg_send![ns_window, setCollectionBehavior: BEHAVIOR];
                }
            }
            cx.new(|cx| {
                cx.spawn_in(window, async move |this, cx| {
                    cx.background_executor()
                        .timer(std::time::Duration::from_secs(7))
                        .await;
                    let _ = this.update_in(cx, |_, window, _| {
                        window.remove_window();
                    });
                })
                .detach();
                FallbackBanner {
                    id,
                    title: title.into(),
                    body: body.into(),
                    _slot: slot,
                }
            })
        },
    );
}

/// Shows a notification. `id` identifies it (see the module), so the same thread never
/// stacks up twice; `sound` plays Nimbra's mail sound with it.
pub fn show(id: &str, title: &str, body: &str, sound: bool) {
    show_from(id, title, body, sound, None);
}

/// Who a new mail is from, for its notification.
pub struct Sender<'a> {
    /// The Mac shows the sender as a person (`from_sender`); a toast or a Linux notification
    /// has the title for it.
    #[cfg_attr(any(target_os = "windows", target_os = "linux"), allow(dead_code))]
    pub name: &'a str,
    #[cfg_attr(any(target_os = "windows", target_os = "linux"), allow(dead_code))]
    pub address: &'a str,
    /// Their picture: PNG, JPEG or GIF bytes.
    pub picture: Option<&'a [u8]>,
}

/// As `show`, for mail from `sender`: with the app's Communication Notifications
/// entitlement (`communicates`), the sender's picture stands in for the app's icon, as in
/// Messages; without it, the picture shows beside the text.
#[cfg(target_os = "macos")]
#[allow(unexpected_cfgs)]
pub fn show_from(id: &str, title: &str, body: &str, sound: bool, sender: Option<Sender<'_>>) {
    use objc::runtime::Object;
    use objc::{class, msg_send, sel, sel_impl};
    if !available() {
        return;
    }
    let about = about(id);
    // SAFETY: main thread, inside an app bundle; every object created here is autoreleased
    // or released before returning.
    unsafe {
        let content: *mut Object = msg_send![class!(UNMutableNotificationContent), new];
        if content.is_null() {
            return;
        }
        let _: () = msg_send![content, setTitle: ns_string(title)];
        let _: () = msg_send![content, setBody: ns_string(body)];
        if sound {
            // Nimbra's own chime (from assets/sounds, installed by `mail_sound`), or the
            // system's when the app has none.
            let sound: *mut Object = match mail_sound() {
                Some(name) => {
                    msg_send![class!(UNNotificationSound), soundNamed: ns_string(name)]
                }
                None => msg_send![class!(UNNotificationSound), defaultSound],
            };
            let _: () = msg_send![content, setSound: sound];
        }
        if let Some(about) = &about {
            let group = format!("acct:{}", about.account.as_deref().unwrap_or_default());
            let _: () = msg_send![content, setThreadIdentifier: ns_string(&group)];
            if about.thread != "more" {
                let _: () = msg_send![content, setCategoryIdentifier: ns_string(CATEGORY)];
            }
        }
        let mut shown: *mut Object = content;
        if let Some(sender) = &sender {
            let conversation = about.as_ref().map_or(id, |about| about.thread.as_str());
            let from = if communicates() {
                from_sender(content, sender, conversation)
            } else {
                std::ptr::null_mut()
            };
            if from.is_null() {
                if let Some(picture) = sender.picture {
                    attach(content, picture);
                }
            } else {
                shown = from;
            }
        }
        let nil: *mut Object = std::ptr::null_mut();
        let request: *mut Object = msg_send![class!(UNNotificationRequest),
            requestWithIdentifier: ns_string(id) content: shown trigger: nil];
        if !request.is_null() {
            let handler = block::ConcreteBlock::new(|error: *mut Object| {
                if !error.is_null() {
                    // The framework supplies a live NSError for this callback.
                    log_error("submission", error);
                }
            })
            .copy();
            let _: () = msg_send![center(), addNotificationRequest: request withCompletionHandler: &*handler];
        }
        let _: () = msg_send![content, release];
    }
}

/// Whether this copy of the app was signed with the Communication Notifications entitlement
/// (from a provisioning profile: `scripts/sign-macos.sh`). Without it macOS shows no sender
/// in the icon's place, so the picture is attached instead.
#[cfg(target_os = "macos")]
fn communicates() -> bool {
    use std::ffi::c_void;
    #[link(name = "Security", kind = "framework")]
    unsafe extern "C" {
        fn SecTaskCreateFromSelf(allocator: *const c_void) -> *mut c_void;
        fn SecTaskCopyValueForEntitlement(
            task: *mut c_void,
            entitlement: *const c_void,
            error: *mut *mut c_void,
        ) -> *const c_void;
    }
    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFRelease(object: *const c_void);
        fn CFBooleanGetValue(boolean: *const c_void) -> bool;
        fn CFGetTypeID(object: *const c_void) -> usize;
        fn CFBooleanGetTypeID() -> usize;
    }
    static COMMUNICATES: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *COMMUNICATES.get_or_init(|| {
        // SAFETY: the task and the value are released once read; an NSString is a CFString.
        unsafe {
            let task = SecTaskCreateFromSelf(std::ptr::null());
            if task.is_null() {
                return false;
            }
            let name = ns_string("com.apple.developer.usernotifications.communication");
            let value =
                SecTaskCopyValueForEntitlement(task, name as *const c_void, std::ptr::null_mut());
            CFRelease(task);
            if value.is_null() {
                return false;
            }
            let on = CFGetTypeID(value) == CFBooleanGetTypeID() && CFBooleanGetValue(value);
            CFRelease(value);
            on
        }
    })
}

/// `content` as a message from `sender` (Intents' `INSendMessageIntent`, donated as an
/// incoming interaction): its picture in the icon's place. Null when the system refuses it.
#[cfg(target_os = "macos")]
#[allow(unexpected_cfgs)]
unsafe fn from_sender(
    content: *mut objc::runtime::Object,
    sender: &Sender<'_>,
    conversation: &str,
) -> *mut objc::runtime::Object {
    use objc::runtime::Object;
    use objc::{class, msg_send, sel, sel_impl};
    #[link(name = "Intents", kind = "framework")]
    unsafe extern "C" {}
    /// `INPersonHandleTypeEmailAddress`, `INOutgoingMessageTypeOutgoingMessageText` and
    /// `INInteractionDirectionIncoming`.
    const EMAIL: isize = 1;
    const TEXT: isize = 1;
    const INCOMING: isize = 2;
    let nil: *mut Object = std::ptr::null_mut();
    // SAFETY: main thread; every object made here is autoreleased or released, and the
    // classes exist from macOS 12, which the app requires for notifications.
    unsafe {
        let handle: *mut Object = msg_send![class!(INPersonHandle), alloc];
        let handle: *mut Object =
            msg_send![handle, initWithValue: ns_string(sender.address) type: EMAIL];
        let image: *mut Object = match sender.picture {
            Some(bytes) => {
                let data: *mut Object = msg_send![class!(NSData),
                    dataWithBytes: bytes.as_ptr() length: bytes.len()];
                msg_send![class!(INImage), imageWithImageData: data]
            }
            None => nil,
        };
        let person: *mut Object = msg_send![class!(INPerson), alloc];
        let person: *mut Object = msg_send![person,
            initWithPersonHandle: handle
            nameComponents: nil
            displayName: ns_string(sender.name)
            image: image
            contactIdentifier: nil
            customIdentifier: ns_string(sender.address)];
        let intent: *mut Object = msg_send![class!(INSendMessageIntent), alloc];
        let intent: *mut Object = msg_send![intent,
            initWithRecipients: nil
            outgoingMessageType: TEXT
            content: nil
            speakableGroupName: nil
            conversationIdentifier: ns_string(conversation)
            serviceName: nil
            sender: person
            attachments: nil];
        if !image.is_null() {
            let _: () = msg_send![intent, setImage: image forParameterNamed: ns_string("sender")];
        }
        let interaction: *mut Object = msg_send![class!(INInteraction), alloc];
        let interaction: *mut Object = msg_send![interaction, initWithIntent: intent response: nil];
        let _: () = msg_send![interaction, setDirection: INCOMING];
        let _: () = msg_send![interaction, donateInteractionWithCompletion: nil];
        let mut error: *mut Object = nil;
        let updated: *mut Object =
            msg_send![content, contentByUpdatingWithProvider: intent error: &mut error];
        let _: () = msg_send![interaction, release];
        let _: () = msg_send![intent, release];
        let _: () = msg_send![person, release];
        let _: () = msg_send![handle, release];
        updated
    }
}

/// Attaches `picture` to `content`: the system takes it from a file, which it moves into its
/// own store when the request is added, so it is written to one of its own first and left
/// for the system to take.
#[cfg(target_os = "macos")]
#[allow(unexpected_cfgs)]
unsafe fn attach(content: *mut objc::runtime::Object, picture: &[u8]) {
    use objc::runtime::Object;
    use objc::{class, msg_send, sel, sel_impl};
    let extension = match picture {
        [0x89, b'P', b'N', b'G', ..] => "png",
        [0xff, 0xd8, ..] => "jpg",
        [b'G', b'I', b'F', ..] => "gif",
        _ => return,
    };
    let mut name = [0u8; 8];
    if getrandom::getrandom(&mut name).is_err() {
        return;
    }
    let name: String = name.iter().map(|b| format!("{b:02x}")).collect();
    let path = std::env::temp_dir().join(format!("nimbra-sender-{name}.{extension}"));
    if std::fs::write(&path, picture).is_err() {
        return;
    }
    // SAFETY: called from `show_with_picture` on the main thread with a live content object;
    // the URL and array are autoreleased.
    unsafe {
        let url: *mut Object =
            msg_send![class!(NSURL), fileURLWithPath: ns_string(&path.to_string_lossy())];
        let nil: *mut Object = std::ptr::null_mut();
        let mut error: *mut Object = std::ptr::null_mut();
        let attachment: *mut Object = msg_send![class!(UNNotificationAttachment),
            attachmentWithIdentifier: ns_string("sender") URL: url options: nil error: &mut error];
        if attachment.is_null() {
            // Refused: the system will not take it.
            let _ = std::fs::remove_file(&path);
            return;
        }
        let attachments: *mut Object = msg_send![class!(NSArray), arrayWithObject: attachment];
        let _: () = msg_send![content, setAttachments: attachments];
    }
}

/// Takes a thread's notification out of Notification Center (read, archived or deleted
/// here). Asynchronous; nothing happens when there is none.
#[cfg(target_os = "macos")]
#[allow(unexpected_cfgs)]
pub fn withdraw(account: &str, thread: &str) {
    use objc::runtime::Object;
    use objc::{class, msg_send, sel, sel_impl};
    if !available() {
        return;
    }
    // SAFETY: main thread, inside an app bundle; the strings and array are autoreleased.
    unsafe {
        let ids = ids_of(account, thread).map(|id| ns_string(&id));
        let ids: *mut Object =
            msg_send![class!(NSArray), arrayWithObjects: ids.as_ptr() count: ids.len()];
        if !ids.is_null() {
            let _: () = msg_send![center(), removeDeliveredNotificationsWithIdentifiers: ids];
        }
    }
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub fn request_permission() {}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub fn show_while_active() {}

/// Windows and Linux build a notification's buttons with it (`buttons`), in the language
/// shown.
#[cfg(not(target_os = "macos"))]
pub fn set_buttons() {}

#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
pub fn show_from(_id: &str, _title: &str, _body: &str, _sound: bool, _sender: Option<Sender<'_>>) {}

#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
pub fn withdraw(_account: &str, _thread: &str) {}

#[cfg(target_os = "linux")]
pub use linux::{play_mail_sound, preview_sound, show_from, welcome_sound, withdraw};

#[cfg(target_os = "linux")]
mod linux {
    use super::{Sender, about, ids_of};
    use std::path::PathBuf;

    const MAIL_SOUND: (&str, &[u8]) = ("mail.wav", include_bytes!("../assets/sounds/mail.wav"));
    const WELCOME_SOUND: (&str, &[u8]) = (
        "welcome.wav",
        include_bytes!("../assets/sounds/welcome.wav"),
    );

    /// Shows a notification for `id` (see the module), replacing the same thread's.
    pub fn show_from(id: &str, title: &str, body: &str, sound: bool, sender: Option<Sender<'_>>) {
        let actions = about(id).is_some_and(|about| about.thread != "more");
        let picture = sender
            .as_ref()
            .and_then(|sender| sender.picture)
            .and_then(picture_file);
        crate::freedesktop::notifications::show(id, title, body, actions, picture, sound);
    }

    /// Takes a thread's notification away (read, archived or deleted here).
    pub fn withdraw(account: &str, thread: &str) {
        for id in ids_of(account, thread) {
            crate::freedesktop::notifications::withdraw(&id);
        }
    }

    pub fn preview_sound() {
        play(MAIL_SOUND);
    }

    pub fn welcome_sound() {
        play(WELCOME_SOUND);
    }

    pub fn play_mail_sound() {
        play(MAIL_SOUND);
    }

    /// Plays one of the app's sounds with the desktop's own player (PipeWire's, PulseAudio's
    /// or ALSA's, whichever there is), from a copy in the cache. Never through a shell.
    fn play((name, sound): (&str, &[u8])) {
        let Some(file) = crate::folders::cache().map(|cache| cache.join("sounds").join(name))
        else {
            return;
        };
        let written = std::fs::read(&file).is_ok_and(|bytes| bytes == sound)
            || file
                .parent()
                .is_some_and(|folder| std::fs::create_dir_all(folder).is_ok())
                && std::fs::write(&file, sound).is_ok();
        if !written {
            return;
        }
        std::thread::spawn(move || {
            for player in ["pw-play", "paplay", "aplay"] {
                let played = std::process::Command::new(player)
                    .arg(&file)
                    .stdin(std::process::Stdio::null())
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .status();
                if played.is_ok_and(|status| status.success()) {
                    return;
                }
            }
        });
    }

    /// The sender's picture as a file in the cache (named after its contents, so the same
    /// one is written once): the notification server reads it from there. None when it is
    /// not a PNG, JPEG or GIF or cannot be written.
    fn picture_file(picture: &[u8]) -> Option<PathBuf> {
        use sha2::Digest;
        let extension = match picture {
            [0x89, b'P', b'N', b'G', ..] => "png",
            [0xff, 0xd8, ..] => "jpg",
            [b'G', b'I', b'F', ..] => "gif",
            _ => return None,
        };
        let digest = sha2::Sha256::digest(picture);
        let name: String = digest.iter().take(12).map(|b| format!("{b:02x}")).collect();
        let folder = crate::folders::cache()?.join("notification-pictures");
        let path = folder.join(format!("{name}.{extension}"));
        if !path.exists() {
            std::fs::create_dir_all(&folder).ok()?;
            std::fs::write(&path, picture).ok()?;
        }
        Some(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sample_requires_both_an_opt_in_and_permission() {
        assert!(!should_test(true, None));
        assert!(!should_test(true, Some(false)));
        assert!(!should_test(false, Some(true)));
        assert!(should_test(true, Some(true)));
    }

    #[test]
    fn an_id_says_whose_thread_it_is() {
        assert_eq!(
            about("acct:a1:t9"),
            Some(About {
                account: Some("a1".into()),
                thread: "t9".into()
            })
        );
        // The first account's id is "".
        assert_eq!(
            about("acct::t9"),
            Some(About {
                account: Some(String::new()),
                thread: "t9".into()
            })
        );
        assert_eq!(
            about("t9"),
            Some(About {
                account: None,
                thread: "t9".into()
            })
        );
        assert_eq!(about("test"), None);
    }

    #[test]
    fn a_thread_is_withdrawn_under_both_ids() {
        assert_eq!(ids_of("a1", "t9"), ["acct:a1:t9", "t9"]);
    }

    #[test]
    fn only_our_actions_act() {
        assert_eq!(action_of("archive"), NoteAction::Archive);
        assert_eq!(action_of("read"), NoteAction::MarkRead);
        assert_eq!(action_of("trash"), NoteAction::Trash);
        assert_eq!(
            action_of("com.apple.UNNotificationDefaultActionIdentifier"),
            NoteAction::Open
        );
        assert_eq!(
            action_of("com.apple.UNNotificationDismissActionIdentifier"),
            NoteAction::Open
        );
    }

    #[test]
    fn notifications_show_the_buttons_picked_in_order() {
        use NotificationAction::*;
        let ids = |actions: &[NotificationAction]| -> Vec<&str> {
            buttons_in(bits_of(actions))
                .into_iter()
                .map(|(id, _)| id)
                .collect()
        };
        assert_eq!(ids(&[Archive, MarkRead]), [ARCHIVE, MARK_READ]);
        assert_eq!(ids(&[Trash, Archive]), [ARCHIVE, TRASH]);
        assert_eq!(bits_of(&[Archive, MarkRead]), 0b011);
        assert!(ids(&[]).is_empty());
        // Each button comes back as the action it names.
        for (id, _) in buttons_in(bits_of(&NotificationAction::ALL)) {
            assert_ne!(action_of(id), NoteAction::Open);
        }
    }
}
