//! Right-side Calendar drawer panel (macOS EventKit): displays a compact Month grid on top
//! and the selected day's events directly below, with one-click Join buttons for Zoom,
//! Yandex Telemost, Google Meet, Microsoft Teams and Kontur Talk.

use std::collections::BTreeMap;

use chrono::{Datelike, Duration, Local, NaiveDate, TimeZone};
use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, ParentElement, Render, SharedString,
    StatefulInteractiveElement, Styled, Window, div, px,
};

use crate::calendar_macos::{self, Access, CalendarItem};
use crate::theme::{SANS, Theme};

/// Width of the right-side calendar drawer (in design points).
pub const PANEL_WIDTH: f32 = 340.;

pub struct CalendarWindow {
    /// Selected day whose events are shown below the month grid.
    selected: NaiveDate,
    /// Currently displayed month (always day 1 of that month).
    month: NaiveDate,
    events: Vec<CalendarItem>,
    loading: bool,
    access: Access,
    last_gen: u64,
    expanded: Option<String>,
    copied_id: Option<String>,
    on_close: Option<Box<dyn Fn(&mut Window, &mut gpui::App) + 'static>>,
}

impl CalendarWindow {
    pub fn new(
        on_close: impl Fn(&mut Window, &mut gpui::App) + 'static,
        cx: &mut Context<Self>,
    ) -> Self {
        let today = Local::now().date_naive();
        let month = NaiveDate::from_ymd_opt(today.year(), today.month(), 1).unwrap_or(today);
        let access = calendar_macos::access();
        calendar_macos::start_observing_changes();
        let mut this = Self {
            selected: today,
            month,
            events: Vec::new(),
            loading: false,
            access,
            last_gen: calendar_macos::change_generation(),
            expanded: None,
            copied_id: None,
            on_close: Some(Box::new(on_close)),
        };
        this.reload(cx);
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_secs(2))
                    .await;
                let generation = calendar_macos::change_generation();
                let keep = this
                    .update(cx, |this, cx| {
                        if generation != this.last_gen {
                            this.last_gen = generation;
                            this.reload(cx);
                        }
                    })
                    .is_ok();
                if !keep {
                    break;
                }
            }
        })
        .detach();
        this
    }

    pub fn refresh_on_open(&mut self, cx: &mut Context<Self>) {
        self.reload(cx);
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        self.access = calendar_macos::access();
        self.last_gen = calendar_macos::change_generation();
        if self.access != Access::Authorized {
            self.events.clear();
            self.loading = false;
            cx.notify();
            return;
        }
        calendar_macos::start_observing_changes();
        let first = self.month;
        let last = next_month(first) - Duration::days(1);
        let start_ts = day_start_ts(first);
        let end_ts = day_start_ts(last + Duration::days(1)) - 1;
        self.loading = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let items = cx
                .background_executor()
                .spawn(async move { calendar_macos::events_in_range(start_ts, end_ts) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.events = items;
                this.loading = false;
                cx.notify();
            });
        })
        .detach();
    }

    fn jump_today(&mut self, cx: &mut Context<Self>) {
        let today = Local::now().date_naive();
        let same_month =
            self.month.year() == today.year() && self.month.month() == today.month();
        self.selected = today;
        self.month = NaiveDate::from_ymd_opt(today.year(), today.month(), 1).unwrap_or(today);
        if same_month {
            cx.notify();
        } else {
            self.reload(cx);
        }
    }

    fn shift_month(&mut self, forward: bool, cx: &mut Context<Self>) {
        self.month = if forward {
            next_month(self.month)
        } else {
            prev_month(self.month)
        };
        let today = Local::now().date_naive();
        if self.month.year() == today.year() && self.month.month() == today.month() {
            self.selected = today;
        } else {
            self.selected = self.month;
        }
        self.reload(cx);
    }

    fn request_calendar_access(&mut self, cx: &mut Context<Self>) {
        let entity = cx.entity().downgrade();
        let (tx, rx) = futures::channel::oneshot::channel::<bool>();
        calendar_macos::request_access(move |granted| {
            let _ = tx.send(granted);
        });
        cx.spawn(async move |_, cx| {
            let _ = rx.await;
            let _ = entity.update(cx, |this, cx| {
                this.reload(cx);
            });
        })
        .detach();
    }

    fn events_on(&self, day: NaiveDate) -> Vec<&CalendarItem> {
        let day_start = day_start_ts(day);
        let day_end = day_start_ts(day + Duration::days(1));
        self.events
            .iter()
            .filter(|ev| {
                if ev.all_day {
                    ev.start_ts < day_end && ev.end_ts > day_start
                } else {
                    ev.start_ts >= day_start && ev.start_ts < day_end
                }
            })
            .collect()
    }

    fn render_event_card(
        &self,
        ev: &CalendarItem,
        idx: usize,
        now_ts: i64,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let active = !ev.all_day && ev.start_ts <= now_ts && now_ts <= ev.end_ts;
        let is_expanded = self.expanded.as_deref() == Some(ev.id.as_str());
        let is_copied = self.copied_id.as_deref() == Some(ev.id.as_str());
        let time_text: SharedString = if ev.all_day {
            "Весь день".into()
        } else {
            format!("{} – {}", fmt_hhmm(ev.start_ts), fmt_hhmm(ev.end_ts)).into()
        };
        let title: SharedString = ev.title.clone().into();
        let mut subtitle_parts = Vec::new();
        if !ev.calendar.is_empty() {
            subtitle_parts.push(ev.calendar.clone());
        }
        if let Some(loc) = &ev.location {
            if !loc.starts_with("http://") && !loc.starts_with("https://") {
                subtitle_parts.push(loc.clone());
            }
        }
        let subtitle: Option<SharedString> =
            (!subtitle_parts.is_empty()).then(|| subtitle_parts.join(" · ").into());
        let ev_id = ev.id.clone();

        let action_row = ev.link.as_ref().map(|link| {
            let url = link.url.clone();
            let copy_url = link.url.clone();
            let copy_ev_id = ev.id.clone();
            let label: SharedString = format!("Подключиться · {}", link.provider.label()).into();
            let hover = t.hover;
            div()
                .mt(px(6.))
                .w_full()
                .flex()
                .items_center()
                .gap(px(6.))
                .child(
                    div()
                        .id(("cal-join", idx))
                        .flex_1()
                        .h(px(28.))
                        .rounded(px(7.))
                        .bg(t.violet)
                        .hover(|s| s.opacity(0.9))
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(12.))
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(gpui::white())
                        .child(label)
                        .on_click(move |_, _, _| {
                            calendar_macos::open_meeting_url(&url);
                        }),
                )
                .child(
                    div()
                        .id(("cal-copy", idx))
                        .px(px(9.))
                        .h(px(28.))
                        .rounded(px(7.))
                        .bg(t.surface)
                        .border_1()
                        .border_color(t.border)
                        .hover(move |s| s.bg(hover))
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(11.5))
                        .text_color(if is_copied { t.mint } else { t.text2 })
                        .child(if is_copied { "✓" } else { "Копир." })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                                copy_url.clone(),
                            ));
                            this.copied_id = Some(copy_ev_id.clone());
                            cx.notify();
                            let reset_id = copy_ev_id.clone();
                            cx.spawn(async move |this, cx| {
                                cx.background_executor()
                                    .timer(std::time::Duration::from_secs(2))
                                    .await;
                                let _ = this.update(cx, |this, cx| {
                                    if this.copied_id.as_deref() == Some(reset_id.as_str()) {
                                        this.copied_id = None;
                                        cx.notify();
                                    }
                                });
                            })
                            .detach();
                        })),
                )
        });

        let accent = ev
            .color
            .as_deref()
            .and_then(crate::theme::hex_color)
            .unwrap_or(t.violet);

        let details = (is_expanded && ev.notes.is_some()).then(|| {
            let notes: SharedString = ev.notes.clone().unwrap_or_default().into();
            div()
                .mt(px(4.))
                .pt(px(5.))
                .border_t_1()
                .border_color(t.border)
                .text_size(px(11.5))
                .text_color(t.text2)
                .child(notes)
        });

        div()
            .id(("cal-card", idx))
            .w_full()
            .rounded(px(10.))
            .bg(t.raised)
            .border_1()
            .border_color(if active { accent } else { t.border })
            .px(px(11.))
            .py(px(9.))
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| {
                if this.expanded.as_deref() == Some(ev_id.as_str()) {
                    this.expanded = None;
                } else {
                    this.expanded = Some(ev_id.clone());
                }
                cx.notify();
            }))
            .flex()
            .flex_row()
            .items_stretch()
            .gap(px(10.))
            .child(div().w(px(3.)).flex_none().rounded(px(2.)).bg(accent))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(
                        div()
                            .text_size(px(11.5))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(if active { accent } else { t.text3 })
                            .child(time_text),
                    )
                    .child(
                        div()
                            .text_size(px(13.))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(t.text)
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(title),
                    )
                    .children(subtitle.map(|sub| {
                        div()
                            .text_size(px(11.5))
                            .text_color(t.text3)
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(sub)
                    }))
                    .children(details)
                    .children(action_row),
            )
            .into_any_element()
    }

    fn render_month(
        &self,
        today: NaiveDate,
        now_ts: i64,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let first = self.month;
        let days_in_month = (next_month(first) - first).num_days() as usize;
        let leading = first.weekday().num_days_from_monday() as usize;
        let total_cells = (leading + days_in_month).div_ceil(7) * 7;

        let mut day_colors: BTreeMap<NaiveDate, Vec<gpui::Hsla>> = BTreeMap::new();
        for d in 0..days_in_month {
            let day = first + Duration::days(d as i64);
            let evs = self.events_on(day);
            if !evs.is_empty() {
                let mut cols: Vec<gpui::Hsla> = Vec::with_capacity(3);
                for ev in evs.iter().take(3) {
                    let c = ev
                        .color
                        .as_deref()
                        .and_then(crate::theme::hex_color)
                        .unwrap_or(t.violet);
                    cols.push(c);
                }
                day_colors.insert(day, cols);
            }
        }

        let weekdays = ["Пн", "Вт", "Ср", "Чт", "Пт", "Сб", "Вс"];
        let header_row = div()
            .flex()
            .w_full()
            .children(weekdays.into_iter().enumerate().map(|(i, w)| {
                let weekend = i >= 5;
                div()
                    .flex_1()
                    .py(px(3.))
                    .text_center()
                    .text_size(px(10.5))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(if weekend { t.rose.opacity(0.8) } else { t.text3 })
                    .child(w)
            }));

        let mut rows = Vec::new();
        for row_idx in 0..(total_cells / 7) {
            let mut cells = Vec::new();
            for col in 0..7 {
                let cell_i = row_idx * 7 + col;
                if cell_i < leading || cell_i >= leading + days_in_month {
                    cells.push(div().flex_1().h(px(36.)).into_any_element());
                    continue;
                }
                let day = first + Duration::days((cell_i - leading) as i64);
                let is_today = day == today;
                let is_selected = day == self.selected;
                let is_weekend = col >= 5;
                let dots = day_colors.get(&day).cloned().unwrap_or_default();
                let hover = t.hover;

                cells.push(
                    div()
                        .id(("cal-day", cell_i))
                        .flex_1()
                        .h(px(36.))
                        .m(px(1.5))
                        .rounded(px(7.))
                        .bg(if is_selected {
                            t.violet
                        } else if is_today {
                            t.selected
                        } else {
                            gpui::transparent_black()
                        })
                        .border_1()
                        .border_color(if is_today && !is_selected {
                            t.violet
                        } else {
                            gpui::transparent_black()
                        })
                        .hover(move |s| if is_selected { s } else { s.bg(hover) })
                        .cursor_pointer()
                        .flex()
                        .flex_col()
                        .items_center()
                        .justify_center()
                        .gap(px(2.))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.selected = day;
                            cx.notify();
                        }))
                        .child(
                            div()
                                .text_size(px(12.))
                                .font_weight(if is_today || is_selected {
                                    gpui::FontWeight::SEMIBOLD
                                } else {
                                    gpui::FontWeight::NORMAL
                                })
                                .text_color(if is_selected {
                                    gpui::white()
                                } else if is_today {
                                    t.violet
                                } else if is_weekend {
                                    t.text3
                                } else {
                                    t.text
                                })
                                .child(day.day().to_string()),
                        )
                        .child(
                            div()
                                .h(px(4.))
                                .flex()
                                .items_center()
                                .gap(px(2.))
                                .children(dots.into_iter().map(move |dot_c| {
                                    let bg = if is_selected { gpui::white() } else { dot_c };
                                    div().w(px(3.5)).h(px(3.5)).rounded_full().bg(bg)
                                })),
                        )
                        .into_any_element(),
                );
            }
            rows.push(div().flex().w_full().children(cells));
        }

        let day_items = self.events_on(self.selected);
        let day_list: AnyElement = if day_items.is_empty() {
            div()
                .py(px(18.))
                .text_center()
                .text_size(px(12.5))
                .text_color(t.text3)
                .child("На этот день событий нет")
                .into_any_element()
        } else {
            let show_now_line = self.selected == today;
            let mut now_inserted = false;
            let mut cards: Vec<AnyElement> = Vec::with_capacity(day_items.len() + 1);
            let now_marker = |t: &Theme, now_ts: i64| {
                let label: SharedString = format!("Сейчас · {}", fmt_hhmm(now_ts)).into();
                div()
                    .w_full()
                    .py(px(2.))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(div().size(px(6.)).rounded_full().bg(t.rose))
                    .child(
                        div()
                            .text_size(px(10.5))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(t.rose)
                            .child(label),
                    )
                    .child(div().flex_1().h(px(1.)).bg(t.rose.opacity(0.45)))
                    .into_any_element()
            };
            for (i, ev) in day_items.into_iter().enumerate() {
                if show_now_line && !now_inserted && !ev.all_day && ev.start_ts > now_ts {
                    cards.push(now_marker(t, now_ts));
                    now_inserted = true;
                }
                cards.push(self.render_event_card(ev, i, now_ts, t, cx));
            }
            if show_now_line && !now_inserted {
                cards.push(now_marker(t, now_ts));
            }
            div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .children(cards)
                .into_any_element()
        };

        div()
            .flex_1()
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(
                div()
                    .flex_none()
                    .px(px(10.))
                    .pt(px(8.))
                    .pb(px(8.))
                    .border_b_1()
                    .border_color(t.border)
                    .flex()
                    .flex_col()
                    .child(header_row)
                    .children(rows),
            )
            .child(
                div()
                    .id("cal-month-day-scroll")
                    .flex_1()
                    .overflow_y_scroll()
                    .px(px(14.))
                    .py(px(12.))
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(
                        div()
                            .text_size(px(12.))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(t.text2)
                            .child(day_heading(self.selected, today)),
                    )
                    .child(day_list),
            )
            .into_any_element()
    }
}

impl Render for CalendarWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let dark = matches!(
            window.appearance(),
            gpui::WindowAppearance::Dark | gpui::WindowAppearance::VibrantDark
        );
        let t = Theme::of(dark);
        let today = Local::now().date_naive();
        let now_ts = Local::now().timestamp();
        let hover = t.hover;

        let body: AnyElement = match self.access {
            Access::NotDetermined => div()
                .flex_1()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(12.))
                .px(px(20.))
                .child(
                    div()
                        .text_size(px(13.))
                        .text_color(t.text2)
                        .text_center()
                        .child("Разрешите Nimbra чтение Календаря macOS"),
                )
                .child(
                    div()
                        .id("cal-grant-btn")
                        .px(px(14.))
                        .h(px(32.))
                        .rounded(px(8.))
                        .bg(t.violet)
                        .hover(|s| s.opacity(0.9))
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .text_size(px(12.5))
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(gpui::white())
                        .child("Разрешить доступ")
                        .on_click(cx.listener(|this, _, _, cx| this.request_calendar_access(cx))),
                )
                .into_any_element(),
            Access::Denied | Access::Restricted => div()
                .flex_1()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(8.))
                .px(px(20.))
                .child(
                    div()
                        .text_size(px(13.5))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(t.text)
                        .child("Нет доступа к Календарю"),
                )
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(t.text3)
                        .text_center()
                        .child("Системные настройки › Конфиденциальность и безопасность › Календари › Nimbra"),
                )
                .into_any_element(),
            Access::Authorized => self.render_month(today, now_ts, &t, cx),
        };

        let month_title: SharedString =
            format!("{} {}", month_nominative(self.month.month()), self.month.year()).into();
        let refresh_label: SharedString = if self.loading { "…" } else { "↻" }.into();

        div()
            .w(px(PANEL_WIDTH))
            .h_full()
            .flex_none()
            .bg(t.surface)
            .border_l_1()
            .border_color(t.border_strong)
            .text_color(t.text)
            .font_family(SANS)
            .flex()
            .flex_col()
            .child(
                div()
                    .flex_none()
                    .pt(px(12.))
                    .pb(px(10.))
                    .px(px(14.))
                    .border_b_1()
                    .border_color(t.border)
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_size(px(14.))
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(t.text)
                                    .child(month_title),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(4.))
                                    .child(
                                        div()
                                            .id("cal-refresh")
                                            .w(px(26.))
                                            .h(px(26.))
                                            .rounded(px(6.))
                                            .hover(move |s| s.bg(hover))
                                            .cursor_pointer()
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .text_size(px(14.))
                                            .text_color(t.text2)
                                            .child(refresh_label)
                                            .on_click(
                                                cx.listener(|this, _, _, cx| this.reload(cx)),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .id("cal-close")
                                            .w(px(26.))
                                            .h(px(26.))
                                            .rounded(px(6.))
                                            .hover(move |s| s.bg(hover))
                                            .cursor_pointer()
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .text_size(px(14.))
                                            .text_color(t.text2)
                                            .child("×")
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                if let Some(cb) = &this.on_close {
                                                    cb(window, cx);
                                                }
                                            })),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(4.))
                            .child(
                                div()
                                    .id("cal-prev")
                                    .w(px(28.))
                                    .h(px(24.))
                                    .rounded(px(6.))
                                    .bg(t.raised)
                                    .border_1()
                                    .border_color(t.border)
                                    .hover(move |s| s.bg(hover))
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(px(13.))
                                    .text_color(t.text2)
                                    .child("‹")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.shift_month(false, cx);
                                    })),
                            )
                            .child(
                                div()
                                    .id("cal-now")
                                    .flex_1()
                                    .h(px(24.))
                                    .rounded(px(6.))
                                    .bg(t.raised)
                                    .border_1()
                                    .border_color(t.border)
                                    .hover(move |s| s.bg(hover))
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(px(11.5))
                                    .text_color(t.text2)
                                    .child("Сегодня")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.jump_today(cx);
                                    })),
                            )
                            .child(
                                div()
                                    .id("cal-next")
                                    .w(px(28.))
                                    .h(px(24.))
                                    .rounded(px(6.))
                                    .bg(t.raised)
                                    .border_1()
                                    .border_color(t.border)
                                    .hover(move |s| s.bg(hover))
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(px(13.))
                                    .text_color(t.text2)
                                    .child("›")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.shift_month(true, cx);
                                    })),
                            ),
                    ),
            )
            .child(body)
    }
}

fn day_start_ts(day: NaiveDate) -> i64 {
    let naive = day.and_hms_opt(0, 0, 0).unwrap();
    Local
        .from_local_datetime(&naive)
        .earliest()
        .or_else(|| Local.from_local_datetime(&naive).latest())
        .map(|dt| dt.timestamp())
        .unwrap_or(0)
}

fn fmt_hhmm(ts: i64) -> String {
    Local
        .timestamp_opt(ts, 0)
        .single()
        .map(|dt| dt.format("%H:%M").to_string())
        .unwrap_or_default()
}

fn next_month(d: NaiveDate) -> NaiveDate {
    if d.month() == 12 {
        NaiveDate::from_ymd_opt(d.year() + 1, 1, 1).unwrap_or(d)
    } else {
        NaiveDate::from_ymd_opt(d.year(), d.month() + 1, 1).unwrap_or(d)
    }
}

fn prev_month(d: NaiveDate) -> NaiveDate {
    if d.month() == 1 {
        NaiveDate::from_ymd_opt(d.year() - 1, 12, 1).unwrap_or(d)
    } else {
        NaiveDate::from_ymd_opt(d.year(), d.month() - 1, 1).unwrap_or(d)
    }
}

fn weekday_short(day: NaiveDate) -> &'static str {
    match day.weekday() {
        chrono::Weekday::Mon => "Пн",
        chrono::Weekday::Tue => "Вт",
        chrono::Weekday::Wed => "Ср",
        chrono::Weekday::Thu => "Чт",
        chrono::Weekday::Fri => "Пт",
        chrono::Weekday::Sat => "Сб",
        chrono::Weekday::Sun => "Вс",
    }
}

fn month_nominative(m: u32) -> &'static str {
    match m {
        1 => "Январь",
        2 => "Февраль",
        3 => "Март",
        4 => "Апрель",
        5 => "Май",
        6 => "Июнь",
        7 => "Июль",
        8 => "Август",
        9 => "Сентябрь",
        10 => "Октябрь",
        11 => "Ноябрь",
        12 => "Декабрь",
        _ => "",
    }
}

fn month_short(m: u32) -> &'static str {
    match m {
        1 => "янв",
        2 => "фев",
        3 => "мар",
        4 => "апр",
        5 => "май",
        6 => "июн",
        7 => "июл",
        8 => "авг",
        9 => "сен",
        10 => "окт",
        11 => "ноя",
        12 => "дек",
        _ => "",
    }
}

fn day_heading(day: NaiveDate, today: NaiveDate) -> String {
    if day == today {
        format!(
            "Сегодня · {}, {} {}",
            weekday_short(day),
            day.day(),
            month_short(day.month())
        )
    } else if day == today + Duration::days(1) {
        format!(
            "Завтра · {}, {} {}",
            weekday_short(day),
            day.day(),
            month_short(day.month())
        )
    } else {
        format!(
            "{}, {} {}",
            weekday_short(day),
            day.day(),
            month_short(day.month())
        )
    }
}
