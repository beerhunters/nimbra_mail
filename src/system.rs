//! Small system integrations: the unread count on the app's icon, the display options,
//! opening at login, and (on Linux) opening a link.

/// Shows `count` on the Dock icon and the menu bar status item, or nothing for zero.
#[cfg(target_os = "macos")]
#[allow(unexpected_cfgs)] // emitted by the objc crate's macros
pub fn set_badge(count: u32) {
    use objc::runtime::Object;
    use objc::{class, msg_send, sel, sel_impl};

    crate::tray::set_unread(count);

    let label = if count == 0 {
        String::new()
    } else if count > 9999 {
        "9999+".to_string()
    } else {
        count.to_string()
    };
    let Ok(label) = std::ffi::CString::new(label) else {
        return;
    };
    // SAFETY: called on the main thread; the dock tile and the string are live AppKit
    // objects for the duration of the call.
    unsafe {
        let app: *mut Object = msg_send![class!(NSApplication), sharedApplication];
        let tile: *mut Object = msg_send![app, dockTile];
        if tile.is_null() {
            return;
        }
        let text: *mut Object = msg_send![class!(NSString), stringWithUTF8String: label.as_ptr()];
        let _: () = msg_send![tile, setBadgeLabel: text];
    }
}

/// On the taskbar button (`taskbar`).
#[cfg(target_os = "windows")]
pub fn set_badge(count: u32) {
    crate::taskbar::set_badge(count);
}

/// On the launcher's icon (`freedesktop`).
#[cfg(target_os = "linux")]
pub fn set_badge(count: u32) {
    crate::freedesktop::set_badge(count);
}

#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
pub fn set_badge(_count: u32) {}

/// Disables macOS App Nap so background mail and calendar polling timers are never throttled
/// while the window is hidden or minimized, while still allowing the Mac to sleep when idle.
#[cfg(target_os = "macos")]
#[allow(unexpected_cfgs)]
pub fn prevent_app_nap() {
    use objc::runtime::Object;
    use objc::{class, msg_send, sel, sel_impl};
    use std::sync::Once;

    static INIT: Once = Once::new();
    INIT.call_once(|| {
        // NSActivityUserInitiatedAllowingIdleSystemSleep = 0x00FFFFFF & ~NSActivityIdleSystemSleepDisabled (1 << 20).
        const OPTIONS: u64 = 0x00FF_FFFF & !(1 << 20);
        unsafe {
            let info: *mut Object = msg_send![class!(NSProcessInfo), processInfo];
            if info.is_null() {
                return;
            }
            let reason = c"Background mail and calendar polling";
            let ns_reason: *mut Object =
                msg_send![class!(NSString), stringWithUTF8String: reason.as_ptr()];
            let token: *mut Object =
                msg_send![info, beginActivityWithOptions: OPTIONS reason: ns_reason];
            if !token.is_null() {
                // Keep the activity assertion alive for the lifetime of the app.
                let _: *mut Object = msg_send![token, retain];
            }
        }
    });
}

#[cfg(not(target_os = "macos"))]
pub fn prevent_app_nap() {}

/// Whether the Mac is set to reduce motion (System Settings › Accessibility), as last
/// told: it is read once and again on every change, not on each frame.
pub fn reduces_motion() -> bool {
    crate::integration::display_options().reduce_motion
}

#[cfg(target_os = "macos")]
#[link(name = "ServiceManagement", kind = "framework")]
unsafe extern "C" {}

/// Whether this system can open Nimbra at login: on the Mac from macOS 13 (SMAppService),
/// so on macOS 12 Settings leaves the switch out.
#[cfg(target_os = "macos")]
pub fn can_open_at_login() -> bool {
    objc::runtime::Class::get("SMAppService").is_some()
}

#[cfg(target_os = "linux")]
pub fn can_open_at_login() -> bool {
    true
}

#[cfg(target_os = "windows")]
pub fn can_open_at_login() -> bool {
    true
}

#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
pub fn can_open_at_login() -> bool {
    false
}

/// Whether Nimbra is set to open at login.
#[cfg(target_os = "macos")]
#[allow(unexpected_cfgs)]
pub fn opens_at_login() -> bool {
    use objc::runtime::{Class, Object};
    use objc::{msg_send, sel, sel_impl};
    let Some(class) = Class::get("SMAppService") else {
        return false;
    };
    // SAFETY: main thread; SMAppService exists (macOS 13+), checked above.
    unsafe {
        let service: *mut Object = msg_send![class, mainAppService];
        if service.is_null() {
            return false;
        }
        let status: isize = msg_send![service, status];
        status == 1 // SMAppServiceStatusEnabled
    }
}

/// Turns opening at login on or off. Needs macOS 13 and the app bundle (Nimbra.app).
#[cfg(target_os = "macos")]
#[allow(unexpected_cfgs)]
pub fn set_open_at_login(on: bool) -> Result<(), String> {
    use objc::runtime::{BOOL, Class, NO, Object};
    use objc::{msg_send, sel, sel_impl};
    if std::env::current_exe()
        .map(|exe| !exe.to_string_lossy().contains(".app/Contents/MacOS/"))
        .unwrap_or(true)
    {
        return Err(t!("system-login-item-needs-app").to_string());
    }
    let Some(class) = Class::get("SMAppService") else {
        return Err(t!("system-login-item-needs-macos-13").to_string());
    };
    // SAFETY: main thread; SMAppService exists, checked above; the error out-pointer is
    // a local that AppKit may fill with an autoreleased NSError.
    unsafe {
        let service: *mut Object = msg_send![class, mainAppService];
        if service.is_null() {
            return Err(t!("system-login-item-unavailable").to_string());
        }
        let mut error: *mut Object = std::ptr::null_mut();
        let ok: BOOL = if on {
            msg_send![service, registerAndReturnError: &mut error]
        } else {
            msg_send![service, unregisterAndReturnError: &mut error]
        };
        if ok == NO {
            return Err(if on {
                t!("system-login-item-refused-macos").to_string()
            } else {
                t!("system-login-item-off-failed").to_string()
            });
        }
    }
    Ok(())
}

/// An XDG autostart entry (the Background portal inside Flatpak).
#[cfg(target_os = "linux")]
pub fn opens_at_login() -> bool {
    crate::freedesktop::opens_at_login()
}

#[cfg(target_os = "linux")]
pub fn set_open_at_login(on: bool) -> Result<(), String> {
    crate::freedesktop::set_open_at_login(on)
}

/// Windows: the user's own Run key, which Windows starts at sign-in (and lists, with a
/// switch, in Settings › Apps › Startup).
#[cfg(target_os = "windows")]
const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
#[cfg(target_os = "windows")]
const RUN_VALUE: &str = "Nimbra";

/// A value named Nimbra in the user's Run key.
#[cfg(target_os = "windows")]
pub fn opens_at_login() -> bool {
    use windows::Win32::Foundation::ERROR_SUCCESS;
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_SZ, RegGetValueW};
    use windows::core::HSTRING;
    // SAFETY: the strings live through the call; only the value's presence is asked for.
    unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            &HSTRING::from(RUN_KEY),
            &HSTRING::from(RUN_VALUE),
            RRF_RT_REG_SZ,
            None,
            None,
            None,
        ) == ERROR_SUCCESS
    }
}

/// Adds Nimbra to the user's Run key, quoted and told it was opened at login
/// (`tray::AT_LOGIN`), or takes it out.
#[cfg(target_os = "windows")]
pub fn set_open_at_login(on: bool) -> Result<(), String> {
    use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
    use windows::Win32::System::Registry::{
        HKEY_CURRENT_USER, REG_SZ, RegDeleteKeyValueW, RegSetKeyValueW,
    };
    use windows::core::HSTRING;
    let key = HSTRING::from(RUN_KEY);
    let name = HSTRING::from(RUN_VALUE);
    if !on {
        // SAFETY: the strings live through the call.
        let deleted = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, &key, &name) };
        return if deleted == ERROR_SUCCESS || deleted == ERROR_FILE_NOT_FOUND {
            Ok(())
        } else {
            Err(t!("system-login-item-off-failed").to_string())
        };
    }
    let exe =
        std::env::current_exe().map_err(|_| t!("system-login-item-no-program").to_string())?;
    let command = format!("\"{}\" {}", exe.display(), crate::tray::AT_LOGIN);
    let data: Vec<u16> = command.encode_utf16().chain(Some(0)).collect();
    // SAFETY: the strings and the data live through the call; the size is in bytes.
    let written = unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            &key,
            &name,
            REG_SZ.0,
            Some(data.as_ptr().cast()),
            (data.len() * 2) as u32,
        )
    };
    if written == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(t!("system-login-item-save-failed").to_string())
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
pub fn opens_at_login() -> bool {
    false
}

#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
pub fn set_open_at_login(_on: bool) -> Result<(), String> {
    Err(t!("system-login-item-macos-only").to_string())
}

/// Opens a checked link (web or mail) with the desktop's own app for it, through GIO (the
/// document portal inside Flatpak). Never through a shell. From the AppImage, through the
/// system's xdg-open with the system's environment instead: the GIO inside would start the
/// browser with the AppImage's GTK, and needs a helper the AppImage doesn't carry.
#[cfg(target_os = "linux")]
pub fn open_link(link: &str) {
    use gtk::gio;
    if std::env::var_os("NIMBRA_APPIMAGE_ENV").is_some() {
        let mut command = std::process::Command::new("xdg-open");
        command
            .arg(link)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        gpui::restore_host_environment(&mut command);
        match command.spawn() {
            // Waited for off this thread, so it leaves no zombie behind.
            Ok(mut child) => drop(std::thread::spawn(move || child.wait())),
            Err(error) => eprintln!("nimbra: could not open a link ({error})"),
        }
        return;
    }
    if let Err(error) = gio::AppInfo::launch_default_for_uri(link, None::<&gio::AppLaunchContext>) {
        eprintln!("nimbra: could not open a link ({error})");
    }
}
