//! Native macOS Calendar (EventKit) reader for upcoming video meetings.
//!
//! Mirrors `system_contacts_macos.rs`: requires `NSCalendarsFullAccessUsageDescription`
//! (or `NSCalendarsUsageDescription`) in the app bundle's `Info.plist` and the
//! `com.apple.security.personal-information.calendars` entitlement. Outside a signed app
//! bundle (bare `cargo run`), it safely reports unavailable and never triggers TCC aborts.

use crate::meeting_links::MeetingLink;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CalendarEvent {
    /// Unique per occurrence (`<eventIdentifier>:<start_ts>`).
    pub id: String,
    pub title: String,
    /// Unix timestamp in seconds.
    pub start_ts: i64,
    pub end_ts: i64,
    pub link: MeetingLink,
}

/// Any calendar event (with or without a video call link, including all-day events),
/// for the built-in Calendar window (Today / Week / Month views).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CalendarItem {
    pub id: String,
    pub title: String,
    pub start_ts: i64,
    pub end_ts: i64,
    pub all_day: bool,
    pub calendar: String,
    /// Calendar color as `#rrggbb` (from `EKCalendar.color`), if available.
    pub color: Option<String>,
    pub location: Option<String>,
    pub notes: Option<String>,
    pub link: Option<MeetingLink>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    NotDetermined,
    Authorized,
    Denied,
    Restricted,
}

/// Opens a validated meeting URL in the system handler (Zoom app or browser).
pub fn open_meeting_url(url: &str) {
    if !crate::meeting_links::is_safe_meeting_url(url) {
        return;
    }
    #[cfg(target_os = "macos")]
    let _ = std::process::Command::new("/usr/bin/open")
        .arg(url)
        .spawn();
}

#[cfg(target_os = "macos")]
#[allow(unexpected_cfgs)]
mod macos {
    use super::{Access, CalendarEvent, CalendarItem};
    use objc::runtime::{BOOL, Object, YES};
    use objc::{class, msg_send, sel, sel_impl};
    use std::sync::Once;
    use std::sync::atomic::{AtomicU64, Ordering};

    #[link(name = "EventKit", kind = "framework")]
    unsafe extern "C" {}

    static CHANGE_GEN: AtomicU64 = AtomicU64::new(0);
    static OBSERVER_INIT: Once = Once::new();

    /// Registers a process-wide observer for `EKEventStoreChangedNotification` so UI views
    /// and the meeting watcher can react immediately when macOS Calendar or Exchange events change.
    pub fn start_observing_changes() {
        if access() != Access::Authorized {
            return;
        }
        OBSERVER_INIT.call_once(|| {
            let handler = block::ConcreteBlock::new(move |_note: *mut Object| {
                CHANGE_GEN.fetch_add(1, Ordering::Relaxed);
            })
            .copy();
            unsafe {
                objc::rc::autoreleasepool(|| {
                    // EventKit delivers change notifications only while an EKEventStore is alive.
                    let store: *mut Object = msg_send![class!(EKEventStore), new];
                    if store.is_null() {
                        return;
                    }
                    let center: *mut Object = msg_send![class!(NSNotificationCenter), defaultCenter];
                    let name = ns_string("EKEventStoreChangedNotification");
                    let nil: *mut Object = std::ptr::null_mut();
                    let _token: *mut Object = msg_send![
                        center,
                        addObserverForName: name
                                    object: store
                                     queue: nil
                                usingBlock: &*handler
                    ];
                    // Intentionally keep `store` and `_token` alive for the process lifetime.
                    std::mem::forget(handler);
                });
            }
        });
    }

    pub fn change_generation() -> u64 {
        CHANGE_GEN.load(Ordering::Relaxed)
    }

    unsafe fn calendar_hex_color(cal: *mut Object) -> Option<String> {
        if cal.is_null() {
            return None;
        }
        unsafe {
            let color: *mut Object = msg_send![cal, color];
            if color.is_null() {
                return None;
            }
            let srgb: *mut Object = msg_send![class!(NSColorSpace), sRGBColorSpace];
            if srgb.is_null() {
                return None;
            }
            let rgb: *mut Object = msg_send![color, colorUsingColorSpace: srgb];
            if rgb.is_null() {
                return None;
            }
            let r: f64 = msg_send![rgb, redComponent];
            let g: f64 = msg_send![rgb, greenComponent];
            let b: f64 = msg_send![rgb, blueComponent];
            let to_u8 = |v: f64| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
            Some(format!("#{:02x}{:02x}{:02x}", to_u8(r), to_u8(g), to_u8(b)))
        }
    }

    unsafe fn ns_string(text: &str) -> *mut Object {
        unsafe {
            let object: *mut Object = msg_send![class!(NSString), alloc];
            let object: *mut Object = msg_send![
                object,
                initWithBytes: text.as_ptr()
                       length: text.len()
                     encoding: 4usize
            ];
            msg_send![object, autorelease]
        }
    }

    unsafe fn rust_string(string: *mut Object) -> Option<String> {
        if string.is_null() {
            return None;
        }
        unsafe {
            let utf8: *const std::os::raw::c_char = msg_send![string, UTF8String];
            (!utf8.is_null()).then(|| {
                std::ffi::CStr::from_ptr(utf8)
                    .to_string_lossy()
                    .into_owned()
            })
        }
    }

    pub fn available() -> bool {
        unsafe {
            objc::rc::autoreleasepool(|| {
                let bundle: *mut Object = msg_send![class!(NSBundle), mainBundle];
                let id: *mut Object = msg_send![bundle, bundleIdentifier];
                if id.is_null() {
                    return false;
                }
                let full: *mut Object = msg_send![
                    bundle,
                    objectForInfoDictionaryKey: ns_string("NSCalendarsFullAccessUsageDescription")
                ];
                let legacy: *mut Object = msg_send![
                    bundle,
                    objectForInfoDictionaryKey: ns_string("NSCalendarsUsageDescription")
                ];
                !full.is_null() || !legacy.is_null()
            })
        }
    }

    pub fn access() -> Access {
        if !available() {
            return Access::Restricted;
        }
        // EKEntityTypeEvent = 0
        // 0 NotDetermined, 1 Restricted, 2 Denied, 3 FullAccess/Authorized, 4 WriteOnly
        let raw: isize = unsafe {
            msg_send![
                class!(EKEventStore),
                authorizationStatusForEntityType: 0usize
            ]
        };
        match raw {
            0 => Access::NotDetermined,
            3 => Access::Authorized,
            2 => Access::Denied,
            _ => Access::Restricted,
        }
    }

    pub fn request_access(done: impl FnOnce(bool) + Send + 'static) {
        if !available() {
            done(false);
            return;
        }
        let done = std::sync::Mutex::new(Some(done));
        let handler = block::ConcreteBlock::new(move |granted: BOOL, _error: *mut Object| {
            if let Some(cb) = done.lock().ok().and_then(|mut slot| slot.take()) {
                cb(granted == YES);
            }
        })
        .copy();

        unsafe {
            objc::rc::autoreleasepool(|| {
                let store: *mut Object = msg_send![class!(EKEventStore), new];
                if store.is_null() {
                    return;
                }
                let full_sel = sel!(requestFullAccessToEventsWithCompletion:);
                let supports_full: BOOL = msg_send![store, respondsToSelector: full_sel];
                if supports_full == YES {
                    let _: () =
                        msg_send![store, requestFullAccessToEventsWithCompletion: &*handler];
                } else {
                    let _: () = msg_send![
                        store,
                        requestAccessToEntityType: 0usize
                                       completion: &*handler
                    ];
                }
                let _: () = msg_send![store, release];
            });
        }
    }

    /// Reads upcoming non-all-day, non-canceled events with a supported video call link
    /// starting between `now - 60s` and `now + window_secs`.
    pub fn upcoming_meetings(window_secs: f64) -> Vec<CalendarEvent> {
        if access() != Access::Authorized {
            return Vec::new();
        }
        unsafe {
            objc::rc::autoreleasepool(|| {
                let store: *mut Object = msg_send![class!(EKEventStore), new];
                if store.is_null() {
                    return Vec::new();
                }
                let now: *mut Object = msg_send![class!(NSDate), date];
                let start: *mut Object = msg_send![now, dateByAddingTimeInterval: -60.0_f64];
                let end: *mut Object = msg_send![now, dateByAddingTimeInterval: window_secs];
                let nil: *mut Object = std::ptr::null_mut();
                let predicate: *mut Object = msg_send![
                    store,
                    predicateForEventsWithStartDate: start
                                            endDate: end
                                          calendars: nil
                ];
                let mut result = Vec::new();
                if !predicate.is_null() {
                    let events: *mut Object =
                        msg_send![store, eventsMatchingPredicate: predicate];
                    if !events.is_null() {
                        let count: usize = msg_send![events, count];
                        for i in 0..count {
                            let ev: *mut Object = msg_send![events, objectAtIndex: i];
                            if ev.is_null() {
                                continue;
                            }
                            let all_day: BOOL = msg_send![ev, isAllDay];
                            if all_day == YES {
                                continue;
                            }
                            // EKEventStatusCanceled = 3
                            let status: isize = msg_send![ev, status];
                            if status == 3 {
                                continue;
                            }
                            let start_date: *mut Object = msg_send![ev, startDate];
                            let end_date: *mut Object = msg_send![ev, endDate];
                            if start_date.is_null() {
                                continue;
                            }
                            let start_ts: f64 = msg_send![start_date, timeIntervalSince1970];
                            let end_ts: f64 = if end_date.is_null() {
                                start_ts + 1800.0
                            } else {
                                msg_send![end_date, timeIntervalSince1970]
                            };
                            let url_obj: *mut Object = msg_send![ev, URL];
                            let url_str = if url_obj.is_null() {
                                None
                            } else {
                                rust_string(msg_send![url_obj, absoluteString])
                            };
                            let location = rust_string(msg_send![ev, location]);
                            let notes = rust_string(msg_send![ev, notes]);
                            let Some(link) = crate::meeting_links::extract(
                                url_str.as_deref(),
                                location.as_deref(),
                                notes.as_deref(),
                            ) else {
                                continue;
                            };
                            let title = rust_string(msg_send![ev, title])
                                .filter(|s| !s.trim().is_empty())
                                .unwrap_or_else(|| "Созвон".to_string());
                            let raw_id = rust_string(msg_send![ev, eventIdentifier])
                                .unwrap_or_else(|| title.clone());
                            let start_sec = start_ts.round() as i64;
                            let end_sec = end_ts.round() as i64;
                            result.push(CalendarEvent {
                                id: format!("{raw_id}:{start_sec}"),
                                title,
                                start_ts: start_sec,
                                end_ts: end_sec,
                                link,
                            });
                        }
                    }
                }
                let _: () = msg_send![store, release];
                result.sort_by_key(|e| e.start_ts);
                result
            })
        }
    }

    /// Reads all non-canceled events (including all-day events and events without meeting
    /// links) in the `[start_ts, end_ts]` Unix timestamp range.
    pub fn events_in_range(start_ts: i64, end_ts: i64) -> Vec<CalendarItem> {
        if access() != Access::Authorized || end_ts <= start_ts {
            return Vec::new();
        }
        unsafe {
            objc::rc::autoreleasepool(|| {
                let store: *mut Object = msg_send![class!(EKEventStore), new];
                if store.is_null() {
                    return Vec::new();
                }
                let start: *mut Object =
                    msg_send![class!(NSDate), dateWithTimeIntervalSince1970: start_ts as f64];
                let end: *mut Object =
                    msg_send![class!(NSDate), dateWithTimeIntervalSince1970: end_ts as f64];
                let nil: *mut Object = std::ptr::null_mut();
                let predicate: *mut Object = msg_send![
                    store,
                    predicateForEventsWithStartDate: start
                                            endDate: end
                                          calendars: nil
                ];
                let mut result = Vec::new();
                if !predicate.is_null() {
                    let events: *mut Object =
                        msg_send![store, eventsMatchingPredicate: predicate];
                    if !events.is_null() {
                        let count: usize = msg_send![events, count];
                        for i in 0..count {
                            let ev: *mut Object = msg_send![events, objectAtIndex: i];
                            if ev.is_null() {
                                continue;
                            }
                            // EKEventStatusCanceled = 3
                            let status: isize = msg_send![ev, status];
                            if status == 3 {
                                continue;
                            }
                            let start_date: *mut Object = msg_send![ev, startDate];
                            let end_date: *mut Object = msg_send![ev, endDate];
                            if start_date.is_null() {
                                continue;
                            }
                            let ev_start: f64 = msg_send![start_date, timeIntervalSince1970];
                            let ev_end: f64 = if end_date.is_null() {
                                ev_start + 1800.0
                            } else {
                                msg_send![end_date, timeIntervalSince1970]
                            };
                            let all_day = {
                                let flag: BOOL = msg_send![ev, isAllDay];
                                flag == YES
                            };
                            let url_obj: *mut Object = msg_send![ev, URL];
                            let url_str = if url_obj.is_null() {
                                None
                            } else {
                                rust_string(msg_send![url_obj, absoluteString])
                            };
                            let location = rust_string(msg_send![ev, location])
                                .map(|s| s.trim().to_string())
                                .filter(|s| !s.is_empty());
                            let notes = rust_string(msg_send![ev, notes]);
                            let link = crate::meeting_links::extract(
                                url_str.as_deref(),
                                location.as_deref(),
                                notes.as_deref(),
                            );
                            let notes_clean = notes
                                .map(|s| s.trim().to_string())
                                .filter(|s| !s.is_empty())
                                .map(|s| {
                                    if s.chars().count() > 360 {
                                        let cut: String = s.chars().take(360).collect();
                                        format!("{cut}…")
                                    } else {
                                        s
                                    }
                                });
                            let cal_obj: *mut Object = msg_send![ev, calendar];
                            let calendar = if cal_obj.is_null() {
                                String::new()
                            } else {
                                rust_string(msg_send![cal_obj, title]).unwrap_or_default()
                            };
                            let color = calendar_hex_color(cal_obj);
                            let title = rust_string(msg_send![ev, title])
                                .filter(|s| !s.trim().is_empty())
                                .unwrap_or_else(|| "(Без названия)".to_string());
                            let raw_id = rust_string(msg_send![ev, eventIdentifier])
                                .unwrap_or_else(|| title.clone());
                            let start_sec = ev_start.round() as i64;
                            let end_sec = ev_end.round() as i64;
                            result.push(CalendarItem {
                                id: format!("{raw_id}:{start_sec}"),
                                title,
                                start_ts: start_sec,
                                end_ts: end_sec,
                                all_day,
                                calendar,
                                color,
                                location,
                                notes: notes_clean,
                                link,
                            });
                        }
                    }
                }
                let _: () = msg_send![store, release];
                result.sort_by_key(|e| (e.start_ts, !e.all_day));
                result
            })
        }
    }
}

#[cfg(target_os = "macos")]
pub use macos::{
    access, available, change_generation, events_in_range, request_access,
    start_observing_changes, upcoming_meetings,
};

#[cfg(not(target_os = "macos"))]
pub fn available() -> bool {
    false
}

#[cfg(not(target_os = "macos"))]
pub fn access() -> Access {
    Access::Restricted
}

#[cfg(not(target_os = "macos"))]
pub fn request_access(done: impl FnOnce(bool) + Send + 'static) {
    done(false);
}

#[cfg(not(target_os = "macos"))]
pub fn upcoming_meetings(_window_secs: f64) -> Vec<CalendarEvent> {
    Vec::new()
}

#[cfg(not(target_os = "macos"))]
pub fn events_in_range(_start_ts: i64, _end_ts: i64) -> Vec<CalendarItem> {
    Vec::new()
}

#[cfg(not(target_os = "macos"))]
pub fn start_observing_changes() {}

#[cfg(not(target_os = "macos"))]
pub fn change_generation() -> u64 {
    0
}
