//! Spark-style upcoming meeting reminder: watches macOS Calendar (EventKit) and,
//! 2 minutes before a meeting with a Zoom/Telemost/Meet/Teams/Kontur Talk link,
//! displays both a floating always-on-top Join popup and a macOS notification.

use std::collections::HashSet;
use std::sync::{LazyLock, Mutex};
use std::time::Duration;

use chrono::{Local, TimeZone};
use gpui::{
    App, AppContext, Context, InteractiveElement, IntoElement, ParentElement, Render, SharedString,
    StatefulInteractiveElement, Styled, Window, WindowBounds, WindowKind, WindowOptions, div,
    point, size,
};

use crate::calendar_macos::{self, Access, CalendarEvent};
use crate::theme::{SANS, Theme};
use crate::ui::dp;

/// Poll macOS Calendar every 20 seconds on a background thread (or sooner on EventKit change).
const POLL_SECS: u64 = 20;
/// Snooze duration when clicking «1 мин».
const SNOOZE_SECS: u64 = 60;
/// Popup card size (design points) plus transparent margin for shadow.
const CARD_W: f32 = 360.;
const CARD_H: f32 = 132.;
const MARGIN: f32 = 16.;

fn lead_secs() -> i64 {
    let mins = crate::calendar_prefs::load().lead_mins.clamp(1, 30);
    (mins * 60) as i64
}

static NEXT_MEETING: LazyLock<Mutex<Option<CalendarEvent>>> = LazyLock::new(|| Mutex::new(None));

/// Returns the next upcoming video meeting within the next hour (cached by the background
/// watcher so UI rendering never blocks on EventKit).
pub fn next_upcoming_meeting() -> Option<CalendarEvent> {
    let ev = NEXT_MEETING.lock().ok()?.clone()?;
    let now = Local::now().timestamp();
    if ev.start_ts - now < -120 || ev.start_ts - now > 3600 {
        return None;
    }
    Some(ev)
}

/// Starts the background calendar watcher on macOS.
pub fn start(cx: &mut App) {
    if std::env::var_os("NIMBRA_MEETING_TEST").is_some() {
        let now = Local::now().timestamp();
        let sample = CalendarEvent {
            id: format!("test:{now}"),
            calendar_id: String::new(),
            title: "Еженедельный созвон команды".to_string(),
            start_ts: now + lead_secs(),
            end_ts: now + lead_secs() + 1800,
            link: crate::meeting_links::MeetingLink {
                url: "https://us02web.zoom.us/j/81234567890".to_string(),
                provider: crate::meeting_links::Provider::Zoom,
            },
        };
        cx.spawn(async move |cx| {
            cx.background_executor()
                .timer(Duration::from_secs(2))
                .await;
            let _ = cx.update(|cx| alert_for(sample, cx));
        })
        .detach();
    }

    if !calendar_macos::available() {
        return;
    }

    if calendar_macos::access() == Access::NotDetermined {
        calendar_macos::request_access(|granted| {
            eprintln!("nimbra: calendar access granted={granted}");
            if granted {
                calendar_macos::start_observing_changes();
            }
        });
    } else {
        calendar_macos::start_observing_changes();
    }

    cx.spawn(async move |cx| {
        let mut alerted: HashSet<String> = HashSet::new();
        let mut last_gen = calendar_macos::change_generation();
        loop {
            let events = cx
                .background_executor()
                .spawn(async { calendar_macos::upcoming_meetings(3600.0) })
                .await;
            let prefs = crate::calendar_prefs::load();
            let events: Vec<CalendarEvent> = events
                .into_iter()
                .filter(|ev| !prefs.hidden_calendars.contains(&ev.calendar_id))
                .collect();
            let lead = (prefs.lead_mins.clamp(1, 30) * 60) as i64;
            let now = Local::now().timestamp();

            // Update the cached next meeting for the sidebar pill.
            let next_one = events
                .iter()
                .find(|ev| (-120..=3600).contains(&(ev.start_ts - now)))
                .cloned();
            let changed = if let Ok(mut slot) = NEXT_MEETING.lock() {
                if *slot != next_one {
                    *slot = next_one;
                    true
                } else {
                    false
                }
            } else {
                false
            };
            if changed {
                let tray_info = NEXT_MEETING.lock().ok().and_then(|slot| {
                    slot.as_ref().map(|ev| {
                        let diff = ev.start_ts - now;
                        let when = if diff <= 30 {
                            "Сейчас".to_string()
                        } else {
                            let mins = (diff + 30) / 60;
                            format!("через {mins} мин")
                        };
                        let label = format!(
                            "Подключиться ({when}): {} · {}",
                            ev.title,
                            ev.link.provider.label()
                        );
                        (label, ev.link.url.clone())
                    })
                });
                let _ = cx.update(|cx| {
                    crate::tray::set_next_meeting(tray_info);
                    if let Some(win) = crate::main_window(cx) {
                        let _ = win.update(cx, |_, _, cx| cx.notify());
                    }
                });
            }

            // Prune old alerted ids once the meeting is well in the past.
            if alerted.len() > 200 {
                alerted.clear();
            }
            for event in events {
                let until = event.start_ts - now;
                if (-60..=lead).contains(&until) && alerted.insert(event.id.clone()) {
                    let _ = cx.update(|cx| alert_for(event, cx));
                }
            }
            // Wait up to POLL_SECS, waking early if EventKit fires EKEventStoreChangedNotification.
            for _ in 0..(POLL_SECS / 2) {
                cx.background_executor()
                    .timer(Duration::from_secs(2))
                    .await;
                let g = calendar_macos::change_generation();
                if g != last_gen {
                    last_gen = g;
                    break;
                }
            }
        }
    })
    .detach();
}

fn alert_for(event: CalendarEvent, cx: &mut App) {
    let subtitle = format!(
        "{} · {}",
        event.link.provider.label(),
        countdown_text(event.start_ts)
    );
    crate::notify::show_meeting(&event.id, &event.title, &subtitle, &event.link.url);
    open_popup(event, cx);
}

fn countdown_text(start_ts: i64) -> String {
    let diff = start_ts - Local::now().timestamp();
    if diff <= 0 {
        "Начинается сейчас!".to_string()
    } else {
        let mins = diff / 60;
        let secs = diff % 60;
        format!("Через {mins:02}:{secs:02}")
    }
}

#[cfg(target_os = "macos")]
#[allow(unexpected_cfgs)]
pub fn play_sound_named(name: &str) {
    if name.trim().is_empty() {
        return;
    }
    use objc::runtime::Object;
    use objc::{class, msg_send, sel, sel_impl};
    let Ok(cname) = std::ffi::CString::new(name.trim()) else {
        return;
    };
    unsafe {
        objc::rc::autoreleasepool(|| {
            let ns_name: *mut Object =
                msg_send![class!(NSString), stringWithUTF8String: cname.as_ptr()];
            let sound: *mut Object = msg_send![class!(NSSound), soundNamed: ns_name];
            if !sound.is_null() {
                let _: bool = msg_send![sound, play];
            }
        });
    }
}

#[cfg(not(target_os = "macos"))]
pub fn play_sound_named(_name: &str) {}

fn play_meeting_chime() {
    let sound = crate::calendar_prefs::load().meeting_sound;
    play_sound_named(&sound);
}

fn time_range(start_ts: i64, end_ts: i64) -> String {
    let fmt = |ts: i64| {
        Local
            .timestamp_opt(ts, 0)
            .single()
            .map(|dt| dt.format("%H:%M").to_string())
            .unwrap_or_default()
    };
    let s = fmt(start_ts);
    let e = fmt(end_ts);
    if e.is_empty() { s } else { format!("{s} – {e}") }
}

fn open_popup(event: CalendarEvent, cx: &mut App) {
    let slot = crate::popup_stack::PopupSlot::acquire(CARD_H);
    let win_w = CARD_W + MARGIN * 2.;
    let win_h = CARD_H + MARGIN * 2.;
    let display = cx.primary_display();
    let (display_id, origin) = match display {
        Some(d) => {
            let b = d.bounds();
            let x = b.origin.x + b.size.width - gpui::px(win_w) - gpui::px(12.);
            let y = b.origin.y + gpui::px(36. + slot.top_offset);
            (Some(d.id()), point(x, y))
        }
        None => (None, point(gpui::px(40.), gpui::px(40. + slot.top_offset))),
    };
    let bounds = gpui::Bounds {
        origin,
        size: size(gpui::px(win_w), gpui::px(win_h)),
    };
    let _ = cx.open_window_sync(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: None,
            kind: WindowKind::PopUp,
            display_id,
            focus: false,
            is_movable: true,
            is_resizable: false,
            is_minimizable: false,
            window_background: gpui::WindowBackgroundAppearance::Transparent,
            ..Default::default()
        },
        |window, cx| {
            crate::blur::no_window_shadow(window);
            float_above_all(window);
            cx.new(|cx| MeetingAlertView::new(event, slot, window, cx))
        },
    );
}

#[cfg(target_os = "macos")]
#[allow(unexpected_cfgs)]
fn float_above_all(window: &Window) {
    use objc::{msg_send, sel, sel_impl};
    let Some(ns_window) = crate::appkit::ns_window(window) else {
        return;
    };
    // NSStatusWindowLevel (25) floats above normal app windows;
    // CanJoinAllSpaces (1 << 0) | FullScreenAuxiliary (1 << 8) shows on every Space and over full-screen apps.
    const LEVEL: isize = 25;
    const BEHAVIOR: usize = (1 << 0) | (1 << 8);
    unsafe {
        let _: () = msg_send![ns_window, setLevel: LEVEL];
        let _: () = msg_send![ns_window, setCollectionBehavior: BEHAVIOR];
    }
}

#[cfg(not(target_os = "macos"))]
fn float_above_all(_window: &Window) {}

struct MeetingAlertView {
    event: CalendarEvent,
    countdown: SharedString,
    range: SharedString,
    urgent: bool,
    _slot: crate::popup_stack::PopupSlot,
}

impl MeetingAlertView {
    fn new(
        event: CalendarEvent,
        slot: crate::popup_stack::PopupSlot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let start_ts = event.start_ts;
        let now = Local::now().timestamp();
        let mut chimed = now >= start_ts;
        if chimed {
            play_meeting_chime();
        }
        let countdown: SharedString = countdown_text(start_ts).into();
        let range: SharedString = time_range(start_ts, event.end_ts).into();
        let urgent = start_ts - now <= 30;
        cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_secs(1))
                    .await;
                let now = Local::now().timestamp();
                // Auto-dismiss 5 minutes after the meeting started.
                if now > start_ts + 300 {
                    let _ = this.update_in(cx, |_, window, _| {
                        window.remove_window();
                    });
                    break;
                }
                if !chimed && now >= start_ts {
                    chimed = true;
                    play_meeting_chime();
                }
                let updated: SharedString = countdown_text(start_ts).into();
                let is_urgent = start_ts - now <= 30;
                if this
                    .update(cx, |this, cx| {
                        this.countdown = updated;
                        this.urgent = is_urgent;
                        cx.notify();
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        Self {
            event,
            countdown,
            range,
            urgent,
            _slot: slot,
        }
    }
}

impl Render for MeetingAlertView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let dark = matches!(
            window.appearance(),
            gpui::WindowAppearance::Dark | gpui::WindowAppearance::VibrantDark
        );
        let t = Theme::of(dark);
        let url = self.event.link.url.clone();
        let provider = self.event.link.provider.label();
        let title: SharedString = self.event.title.clone().into();
        let meta: SharedString = format!("{} · {}", self.countdown, self.range).into();

        div()
            .size_full()
            .p(dp(MARGIN))
            .font_family(SANS)
            .on_key_down(|ev, window, _| {
                if ev.keystroke.key == "escape" {
                    window.remove_window();
                }
            })
            .child(
                div()
                    .w(dp(CARD_W))
                    .h(dp(CARD_H))
                    .rounded(dp(14.))
                    .bg(t.raised)
                    .border_1()
                    .border_color(t.border_strong)
                    .shadow_lg()
                    .px(dp(16.))
                    .py(dp(13.))
                    .flex()
                    .flex_col()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(dp(4.))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        div()
                                            .text_size(dp(11.5))
                                            .font_weight(gpui::FontWeight::SEMIBOLD)
                                            .text_color(t.violet)
                                            .child(provider),
                                    )
                                    .child(
                                        div()
                                            .text_size(dp(11.5))
                                            .font_weight(if self.urgent {
                                                gpui::FontWeight::SEMIBOLD
                                            } else {
                                                gpui::FontWeight::NORMAL
                                            })
                                            .text_color(if self.urgent { t.rose } else { t.text3 })
                                            .child(meta),
                                    ),
                            )
                            .child(
                                div()
                                    .text_size(dp(14.))
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(t.text)
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .child(title),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(dp(8.))
                            .child(
                                div()
                                    .id("meeting-join-btn")
                                    .flex_1()
                                    .h(dp(32.))
                                    .rounded(dp(8.))
                                    .bg(t.violet)
                                    .hover(|s| s.opacity(0.9))
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(dp(13.))
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(gpui::white())
                                    .child("Подключиться")
                                    .on_click(move |_, window, _| {
                                        calendar_macos::open_meeting_url(&url);
                                        window.remove_window();
                                    }),
                            )
                            .child(
                                div()
                                    .id("meeting-snooze-btn")
                                    .px(dp(11.))
                                    .h(dp(32.))
                                    .rounded(dp(8.))
                                    .bg(t.hover)
                                    .border_1()
                                    .border_color(t.border)
                                    .hover(|s| s.bg(t.selected))
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(dp(12.5))
                                    .text_color(t.text2)
                                    .child("1 мин")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        let snoozed = this.event.clone();
                                        cx.spawn(async move |_, cx| {
                                            cx.background_executor()
                                                .timer(Duration::from_secs(SNOOZE_SECS))
                                                .await;
                                            let _ = cx.update(|cx| open_popup(snoozed, cx));
                                        })
                                        .detach();
                                        window.remove_window();
                                    })),
                            )
                            .child(
                                div()
                                    .id("meeting-dismiss-btn")
                                    .px(dp(12.))
                                    .h(dp(32.))
                                    .rounded(dp(8.))
                                    .bg(t.hover)
                                    .border_1()
                                    .border_color(t.border)
                                    .hover(|s| s.bg(t.selected))
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(dp(12.5))
                                    .text_color(t.text2)
                                    .child("Закрыть")
                                    .on_click(cx.listener(|_, _, window, _| {
                                        window.remove_window();
                                    })),
                            ),
                    ),
            )
    }
}
