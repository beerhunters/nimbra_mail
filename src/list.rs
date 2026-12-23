//! The list of threads: its header and rows, pulling it down to reload, the pane for several
//! picked threads, and what an empty or cleared mailbox shows.

use super::finder::{found_preview, lit};
use super::*;
use crate::list_look::Density;
use crate::when::Age;
use nimbra_core::settings::RowButton;

/// Pull-to-refresh distances, in points: where a release triggers a refresh, where the
/// indicator rests while refreshing, and the distance the resistance is scaled to.
pub(super) const PULL_TRIGGER: f32 = 64.;

pub(super) const PULL_REST: f32 = 46.;

pub(super) const PULL_LIMIT: f32 = 420.;

/// Rubber-band resistance: the further the pull, the less the list follows.
pub(super) fn rubber_band(pull: f32) -> f32 {
    (1. - 1. / (pull * 0.55 / PULL_LIMIT + 1.)) * PULL_LIMIT
}

/// Where the indicator is, `start.elapsed()` after being let go.
///
/// Settling at the "checking" height uses a critically damped spring (no overshoot).
/// Going back up (to 0) is a short, plain ease-out: quick, with no spring tail.
pub(super) fn settle(from: f32, to: f32, start: std::time::Instant) -> f32 {
    let t = start.elapsed().as_secs_f32();
    if to == 0. {
        let p = (t / CLOSE_SECONDS).min(1.);
        return from * (1. - p).powi(3);
    }
    if t >= SETTLE_SECONDS {
        return to;
    }
    let k = 13. * t;
    to + (from - to) * (-k).exp() * (1. + k)
}

/// How long the pull-to-refresh strip takes to close.
pub(super) const CLOSE_SECONDS: f32 = 0.22;

pub(super) const SETTLE_SECONDS: f32 = 0.7;

/// How narrow and how wide the list can be dragged.
pub(super) const LIST_MIN: f32 = 300.;
pub(super) const LIST_MAX: f32 = 720.;
/// The least the reading pane keeps beside the list in a narrow window: room for its
/// toolbar's icons once they drop their words.
pub(super) const READER_MIN: f32 = 420.;

/// What a window too narrow for every pane goes without (design points). Tiling window
/// managers on Linux size a window below `ui::MIN_WINDOW`, which macOS and Windows never do,
/// so the steps sit below it: first the docked sidebar (it still floats in at the left
/// edge), then the list beside the reading pane, which shows as with No split. A sidebar
/// docked there all the same (← to it, or shown by hand) takes its room from the panes:
/// the reading pane gives way to it, as with No split, rather than being squeezed to a
/// column of single words, and comes back once the sidebar goes.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Narrow {
    pub no_sidebar: bool,
    pub no_split: bool,
}

impl Narrow {
    /// For a window `width` wide with a sidebar `docked` that wide (0 for none). Half a
    /// point of slack, for a window at exactly its smallest.
    pub(super) fn at(width: f32, docked: f32) -> Self {
        let no_sidebar = width < crate::ui::MIN_WINDOW.0 - 0.5;
        let room = if no_sidebar { width - docked } else { width };
        Narrow {
            no_sidebar,
            no_split: room < LIST_MIN + READER_MIN - 0.5,
        }
    }
}

/// The most Select all picks: more than that is loaded and acted on one by one, which
/// takes too long to be what was meant.
pub(super) const SELECT_ALL_MOST: usize = 2000;

impl Nimbra {
    /// Whether nothing on screen means Inbox Zero, rather than nothing in this mailbox.
    pub(super) fn is_zero(&self) -> bool {
        shows_zero(
            self.mailbox,
            self.is_demo(),
            self.all_cleared(),
            self.next_pages.contains_key(&self.mailbox),
            self.all_inboxes_whole,
        )
    }

    /// Every thread that is listed was cleared, rather than some being filtered away.
    pub(super) fn all_cleared(&self) -> bool {
        self.done.iter().all(|done| *done)
    }

    /// Relabels the rows' times ("9:41" becomes "Wed") and moves them from Today to Earlier
    /// once the day is over. Checked against the wall clock at each frame, a cheap read
    /// that also catches waking from sleep, and woken at midnight by one timer when
    /// nothing else is drawn.
    pub(super) fn roll_day(&mut self, cx: &mut Context<Self>) {
        if self.is_demo() {
            return;
        }
        let now = std::time::SystemTime::now();
        match self.day_ends {
            Some(end) if now < end => {
                if self.day_timer.is_none() {
                    self.wake_at_day_end(end.duration_since(now).unwrap_or_default(), cx);
                }
                return;
            }
            Some(_) => {
                for mail in self
                    .mails
                    .iter_mut()
                    .chain(self.cache.values_mut().flatten())
                {
                    mail.refresh_time();
                }
            }
            None => {}
        }
        let end = std::time::SystemTime::from(next_day_start(&chrono::Local::now()));
        self.day_ends = Some(end);
        self.wake_at_day_end(end.duration_since(now).unwrap_or_default(), cx);
    }

    fn wake_at_day_end(&mut self, wait: Duration, cx: &mut Context<Self>) {
        self.day_timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(wait + Duration::from_millis(500))
                .await;
            this.update(cx, |this, cx| {
                this.day_timer = None;
                cx.notify();
            })
            .ok();
        }));
    }

    /// What `save_if_zero_changed` goes by, taken without walking the rows' accounts: it
    /// runs on every redraw request, animation frames included.
    pub(super) fn zero_inputs(&self) -> ZeroInputs {
        ZeroInputs {
            mailbox: self.mailbox,
            ready: self.status == Status::Ready,
            whole: self.all_inboxes_whole,
            account_gen: self.account_gen,
            rows: (self.mails.as_ptr() as usize, self.mails.len()),
            left: self.done.iter().filter(|done| !**done).count(),
            saved_empty: self.inbox_saved_empty,
            saved_empty_elsewhere: self.inboxes_saved_empty.values().filter(|e| **e).count(),
            accounts: self.settings.accounts.len(),
            stores: usize::from(self.store.is_some()) + self.other_stores.len(),
        }
    }

    /// Everything listed was cleared and more is on its way: that is loading, not empty.
    pub(super) fn next_page_coming(&self) -> bool {
        !self.is_demo() && self.all_cleared() && self.more().is_some()
    }

    /// Still loading what was empty when it was last saved.
    pub(super) fn opening_to_zero(&self) -> bool {
        self.status == Status::Loading
            && match self.mailbox {
                View::Inbox => self.store.is_none() && self.inbox_saved_empty,
                View::ALL_INBOXES => self.all_inboxes_saved_empty,
                _ => false,
            }
    }

    /// Whether mail is known to be in some account's Inbox, whatever All inboxes last had.
    pub(super) fn inbox_has_mail(&self) -> bool {
        let here = self
            .cache
            .get(&View::Inbox)
            .is_some_and(|mails| !mails.is_empty());
        let elsewhere = self
            .account_unread
            .iter()
            .any(|(id, unread)| *id != self.account_id && *unread > 0);
        here || elsewhere
    }

    /// Threads picked with no split: the reading toolbar's actions, done to all of
    /// them, with how many are picked and ways to pick all or none. It takes the list
    /// header's place, where the reader's toolbar is when one is open, `width` wide.
    fn bulk_bar(&self, t: &Theme, width: f32, cx: &mut Context<Self>) -> Div {
        let targets = self.targets();
        let all = targets.len() >= self.visible().len();
        let starred = targets.iter().all(|i| self.mails[*i].starred);
        let count = if all {
            t!("list-all-selected", n = targets.len())
        } else {
            t!("list-selected", n = targets.len())
        };
        let word = |label: &str| 9. + text_width(label, 13.5, crate::theme::SANS, cx) * 1.05 + 9.;
        let extra = word(&count)
            + if all {
                0.
            } else {
                word(&t!("list-select-all"))
            };
        let narrow = width < super::reading::worded_bulk(extra, cx);
        let words = |label: String, color: Hsla| {
            div()
                .flex_none()
                .flex()
                .items_center()
                .h(dp(30.))
                .px(dp(9.))
                .rounded(dp(8.))
                .text_size(dp(13.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(color)
                .child(label)
        };
        let hover = t.hover;
        toolbar(t)
            // Where the reader has its list button: none picked, as Esc does.
            .child(
                icon_button(t, "x")
                    .id("clear-picked")
                    .press(t)
                    .tooltip(tip(t.dark, t!("list-clear-selection"), "esc"))
                    .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                        this.set_hint(*hovered, "Clear selection", "esc", cx)
                    }))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.picked.clear();
                        cx.notify();
                    })),
            )
            .child(toolbar_rule(t, 7., if narrow { 7. } else { 9. }))
            .map(|d| self.first_actions(d, t, narrow, cx))
            .child(words(count.to_string(), t.text3))
            .when(!all, |d| {
                d.child(
                    words(t!("list-select-all").to_string(), t.violet)
                        .id("select-all")
                        .ml(dp(-9.))
                        .cursor_pointer()
                        .hover(move |s| s.bg(hover))
                        .tooltip(tip(
                            t.dark,
                            t!("list-select-all"),
                            crate::shortcuts::label("select-all"),
                        ))
                        .on_click(cx.listener(|this, _, _, cx| this.select_all(cx))),
                )
            })
            .child(div().flex_1())
            .map(|d| self.last_actions(d, t, starred, cx))
    }

    /// ⌘A: every thread of the mailbox is picked, not only those listed so far: the rest
    /// of it loads page after page, each picked as it comes (`keep_selecting_all`), up to
    /// `SELECT_ALL_MOST`.
    pub(super) fn select_all(&mut self, cx: &mut Context<Self>) {
        let visible = self.visible();
        if visible.len() >= 2 {
            self.picked = visible.into_iter().take(SELECT_ALL_MOST).collect();
        }
        self.selecting_all = (self.more().is_some() && self.picked.len() < SELECT_ALL_MOST)
            .then_some((self.mailbox, self.picked.len()));
        cx.notify();
    }

    /// Select all, as pages of the mailbox land: picks what is listed now, and says whether
    /// to load the next page. It ends when the whole mailbox is in (or as much as loads), at
    /// `SELECT_ALL_MOST`, or when the mailbox or what is picked changed meanwhile.
    pub(super) fn keep_selecting_all(&mut self, cx: &mut Context<Self>) -> bool {
        let Some((view, picked)) = self.selecting_all else {
            return false;
        };
        if view != self.mailbox || self.picked.len() != picked {
            self.selecting_all = None;
            return false;
        }
        let visible = self.visible();
        if visible.len() >= 2 {
            self.picked = visible.into_iter().take(SELECT_ALL_MOST).collect();
        }
        let capped = self.picked.len() >= SELECT_ALL_MOST;
        let more = self.more().is_some() && !capped;
        self.selecting_all = more.then_some((view, self.picked.len()));
        if capped {
            self.notice = Some(t!(
                "list-selected-first",
                n = SELECT_ALL_MOST,
                count = crate::i18n::number(SELECT_ALL_MOST as u64)
            ));
        }
        cx.notify();
        more
    }

    /// Several threads picked, beside the list: the first few stacked as cards, and what can
    /// be done to all of them.
    pub(super) fn bulk_pane(&self, t: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let count = self.targets().len();
        let action = |id: &'static str, name: &'static str, label: SharedString| {
            button(t, ButtonKind::Secondary, &label, None)
                .id(id)
                .press_soft()
                .child(icon(name, 14., t.text2))
        };
        let row_of_actions = || div().flex().flex_wrap().justify_center().gap(dp(8.));
        let targets = self.targets();
        // The first on top; the next two peek out above it, narrower and fainter.
        const CARD_W: f32 = 300.;
        const CARD_H: f32 = 64.;
        const STEP: f32 = 10.;
        let behind = count.min(3) - 1;
        let card = |k: usize, i: usize| {
            let m = &self.mails[i];
            let inset = 14. * k as f32;
            div()
                .absolute()
                .top(dp(STEP * (behind - k) as f32))
                .left(dp(inset))
                .w(dp(CARD_W - 2. * inset))
                .h(dp(CARD_H))
                .rounded(dp(12.))
                .bg(t.raised)
                .border_1()
                .border_color(if k == 0 { t.border } else { t.border_strong })
                .shadow(vec![shadow(t.shadow, 6., 18., -4.)])
                .when(k > 0, |d| d.opacity(1. - 0.2 * k as f32))
                .when(k == 0, |d| {
                    d.flex()
                        .items_center()
                        .gap(dp(12.))
                        .px(dp(14.))
                        .child(avatar(m.tone, &m.initials, 32.))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .min_w(dp(0.))
                                .child(
                                    div()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .truncate()
                                        .child(m.sender.clone()),
                                )
                                .child(
                                    div()
                                        .text_color(t.text2)
                                        .truncate()
                                        .child(m.subject.clone()),
                                ),
                        )
                })
        };

        let inbox_like = inbox_like(self.mailbox);
        div()
            .flex_1()
            .min_w(dp(0.))
            .h_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(dp(18.))
            .bg(t.surface)
            // The first few picked, stacked as cards.
            .child(
                div()
                    .relative()
                    .flex_none()
                    .w(dp(CARD_W))
                    .h(dp(CARD_H + STEP * behind as f32))
                    .children(
                        targets
                            .iter()
                            .take(3)
                            .enumerate()
                            .rev()
                            .map(|(k, i)| card(k, *i)),
                    ),
            )
            .child(
                serif(&t!("list-bulk-selected", n = count), 44., t.text)
                    .px(dp(EMPTY_SIDE))
                    .text_center(),
            )
            // Two rows, what it is and where it goes, so a wrap never strands one button.
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(dp(8.))
                    .child(
                        row_of_actions()
                            .when(
                                inbox_like
                                    || matches!(
                                        self.mailbox.base(),
                                        View::Done
                                            | View::Spam
                                            | View::Trash
                                            | View::Snoozed
                                            | View::Reminders
                                    ),
                                |d| {
                                    d.child(
                                        action(
                                            "bulk-done",
                                            "done",
                                            if inbox_like {
                                                t!("list-mark-done")
                                            } else {
                                                t!("list-move-to-inbox")
                                            },
                                        )
                                        .on_click(cx.listener(|this, _, _, cx| this.mark_done(cx))),
                                    )
                                },
                            )
                            .child(
                                action("bulk-read", "mail", t!("list-read-or-unread"))
                                    .on_click(cx.listener(|this, _, _, cx| this.toggle_unread(cx))),
                            )
                            .child(
                                action("bulk-star", "star", t!("list-star"))
                                    .on_click(cx.listener(|this, _, _, cx| this.toggle_star(cx))),
                            ),
                    )
                    .child(
                        row_of_actions()
                            .when(!self.targets_in_folders(), |d| {
                                d.child(
                                    action("bulk-label", "tag", t!("list-label"))
                                        .relative()
                                        .child(menus::anchor_for(&self.menu_anchors, Menu::Labels))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.toggle_menu(Menu::Labels, window, cx)
                                        })),
                                )
                            })
                            .child(
                                action("bulk-move", "folder-input", t!("list-move-to"))
                                    .relative()
                                    .child(menus::anchor_for(&self.menu_anchors, Menu::MoveTo))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.toggle_menu(Menu::MoveTo, window, cx)
                                    })),
                            )
                            .when(inbox_like && !self.is_demo(), |d| {
                                d.child(action("bulk-snooze", "clock", t!("list-snooze")).on_click(
                                    cx.listener(|this, event: &gpui::ClickEvent, window, cx| {
                                        this.open_snooze(Some(event.position()), window, cx)
                                    }),
                                ))
                            })
                            .when(self.mailbox.base() != View::Spam && !self.is_demo(), |d| {
                                d.child(action("bulk-spam", "ban", t!("list-spam")).on_click(
                                    cx.listener(|this, _, _, cx| {
                                        this.remove_selected(mail::Change::Spam, cx)
                                    }),
                                ))
                            })
                            .child(
                                action("bulk-trash", "trash", t!("list-trash"))
                                    .on_click(cx.listener(|this, _, _, cx| this.trash(cx))),
                            ),
                    ),
            )
            .child(
                button(
                    t,
                    ButtonKind::Ghost,
                    &t!("list-clear-selection"),
                    Some("esc"),
                )
                .id("bulk-clear")
                .press_soft()
                .on_click(cx.listener(|this, _, _, cx| {
                    this.picked.clear();
                    cx.notify();
                })),
            )
    }

    /// Pull to refresh, in the style of the system's: the list stretches with rubber-band
    /// resistance, letting go past the threshold starts the refresh, and the indicator
    /// springs back when it is done. Only a trackpad gesture that begins with the list
    /// already at the top counts, so the momentum of a normal scroll up never triggers it.
    pub(super) fn pull_list(&mut self, event: &gpui::ScrollEvent, cx: &mut Context<Self>) {
        let at_top = f32::from(self.list_scroll.offset().y) >= -0.5;
        match event.touch_phase {
            gpui::TouchPhase::Started => {
                self.pull_armed = at_top && !self.pull_hold;
                return;
            }
            gpui::TouchPhase::Ended | gpui::TouchPhase::Cancelled => {
                self.pull_armed = false;
                if self.pull <= 0. {
                    return;
                }
                let shown = rubber_band(self.pull);
                self.pull = 0.;
                self.pull_gen += 1;
                self.pull_done = false;
                if shown >= PULL_TRIGGER && !self.fetching() {
                    // Settle at the resting height and stay there while mail is fetched.
                    self.pull_anim = Some((shown, PULL_REST, std::time::Instant::now()));
                    self.pull_hold = true;
                    self.reload(cx);
                } else {
                    self.pull_anim = Some((shown, 0., std::time::Instant::now()));
                }
                cx.notify();
                return;
            }
            gpui::TouchPhase::Moved => {}
        }
        if !self.pull_armed {
            return;
        }
        let dy = f32::from(event.delta.pixel_delta(to_screen(18.)).y);
        if (dy > 0. && at_top) || (dy < 0. && self.pull > 0.) {
            self.pull = (self.pull + dy).max(0.);
            self.pull_anim = None;
            // While the list is being pulled it must not scroll as well, or the two
            // movements fight each other.
            self.list_scroll.set_offset(gpui::point(px(0.), px(0.)));
            cx.notify();
        }
    }

    /// The strip at the top of the list while pulling, refreshing or settling.
    fn pull_indicator(&self, t: &Theme) -> Option<AnyElement> {
        let strip = |height: f32, label: SharedString, spin: bool, turn: f32| {
            let arrow = icon("reload", 15., t.violet);
            div()
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .gap(dp(8.))
                .h(dp(height.max(0.)))
                .overflow_hidden()
                .child(if spin {
                    crate::ui::spinning(arrow, Duration::from_millis(800)).into_any_element()
                } else {
                    arrow
                        .with_transformation(Transformation::rotate(percentage(turn)))
                        .into_any_element()
                })
                .child(meta(label, t.text3))
        };
        if self.pull > 0. {
            // Following the finger: no animation, just the stretched height.
            let shown = rubber_band(self.pull);
            let ready = shown >= PULL_TRIGGER;
            return Some(
                strip(
                    shown,
                    if ready {
                        t!("list-release-to-refresh")
                    } else {
                        t!("list-pull-to-refresh")
                    },
                    false,
                    (shown / PULL_TRIGGER).min(1.) * 0.75,
                )
                .opacity(0.45 + 0.55 * (shown / PULL_TRIGGER).min(1.))
                .into_any_element(),
            );
        }
        let (from, to, start) = self.pull_anim?;
        let label = if self.pull_hold {
            t!("list-checking-for-mail")
        } else if self.pull_done {
            t!("list-pull-done")
        } else {
            SharedString::default()
        };
        Some(
            strip(settle(from, to, start), label, self.pull_hold, 0.75)
                .with_animation(
                    ("pull-settle", self.pull_gen),
                    // The animation only keeps frames coming; the height follows the spring.
                    Animation::new(Duration::from_secs_f32(SETTLE_SECONDS + 0.1)),
                    move |strip, _| strip.h(dp(settle(from, to, start))),
                )
                .into_any_element(),
        )
    }

    /// The message list in a wrapper whose width slides open or shut after a toggle, the
    /// same way the sidebar does. Once it has finished closing it is not drawn at all.
    pub(super) fn list_slot(
        &self,
        t: &Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        const SLIDE: Duration = Duration::from_millis((PANEL_SLIDE_SECONDS * 1000.) as u64);
        let moving = self.list_toggled.is_some_and(|at| at.elapsed() < SLIDE);
        if !self.list_open && !moving {
            return None;
        }
        if self.list_fills() {
            return Some(self.list(t, window, cx).into_any_element());
        }
        let width = self.list_shown();
        // The list keeps its width while the slot around it grows or shrinks, so its rows
        // slide instead of re-wrapping on every frame.
        let slot = div()
            .flex()
            .justify_end()
            .flex_none()
            .h_full()
            .overflow_hidden()
            .child(
                div()
                    .flex_none()
                    .w(dp(width))
                    .h_full()
                    .child(self.list(t, window, cx)),
            );
        if !moving {
            return Some(slot.w(dp(width)).into_any_element());
        }
        let (from, to) = if self.list_open { (0., 1.) } else { (1., 0.) };
        Some(
            slot.with_animation(
                ("list-width", self.list_gen),
                Animation::new(SLIDE).with_easing(panel_ease),
                move |slot, delta| slot.w(dp(width * (from + (to - from) * delta))),
            )
            .into_any_element(),
        )
    }

    /// No split: picked in Settings › Appearance, or the window is too narrow for the list
    /// beside the reading pane (`Narrow`).
    pub(super) fn no_split(&self) -> bool {
        self.look.no_split || self.narrow.no_split
    }

    /// The list shown, at once, as when switching between beside and no split.
    pub(super) fn reset_list(&mut self) {
        self.list_open = true;
        self.list_toggled = None;
        self.focus_restore = None;
    }

    /// Fits the panes to `window`'s width each time it crosses one of `Narrow`'s steps. The
    /// sidebar sent away comes back once there is room, unless it was hidden or shown by
    /// hand meanwhile; the choice kept for the next launch stays as it was.
    pub(super) fn fit_panes(&mut self, window: &Window, cx: &mut Context<Self>) {
        let width = from_screen(window.bounds().size.width);
        let mut narrow = Narrow::at(width, 0.);
        let was = self.narrow;
        self.narrow.no_sidebar = narrow.no_sidebar;
        if narrow.no_sidebar != was.no_sidebar {
            let away = narrow.no_sidebar && self.sidebar_open && !self.sidebar_for_keys;
            let back = !narrow.no_sidebar
                && self.sidebar_narrowed
                && !self.sidebar_open
                && self.focus_restore.is_none();
            if away || back {
                self.slide_sidebar(cx);
                // The first frame (no frame kept yet): opening narrow, nothing slides.
                if self.frame.is_none() {
                    self.sidebar_toggled = None;
                }
            }
            if away && self.pane == Pane::Sidebar {
                self.pane = Pane::List;
            }
            self.sidebar_narrowed = away;
        }
        // The split, with the sidebar as it now is: docked (or on its way in), it takes its
        // room from the panes.
        let docked = if self.sidebar_open { self.side_w() } else { 0. };
        narrow = Narrow::at(width, docked);
        self.narrow = narrow;
        if narrow.no_split != was.no_split && !self.look.no_split {
            self.reset_list();
        }
    }

    /// Hides or shows the message list, leaving the reading pane the full width.
    pub(super) fn toggle_list(&mut self, cx: &mut Context<Self>) {
        if self.no_split() {
            return self.show_list(!self.list_open, cx);
        }
        self.list_open = !self.list_open;
        if self.list_open {
            self.focus_restore = None;
        }
        self.list_grab = None;
        self.list_toggled = (!crate::system::reduces_motion()).then(std::time::Instant::now);
        self.list_gen += 1;
        cx.notify();
    }

    /// No split: the list across the window, or the open conversation in its place (at
    /// once: nothing slides). Beside the reading pane it does nothing.
    pub(super) fn show_list(&mut self, open: bool, cx: &mut Context<Self>) {
        if self.no_split() && self.list_open != open {
            self.list_open = open;
            self.list_toggled = None;
            self.focus_restore = None;
            cx.notify();
        }
    }

    /// No split, and the list is showing: it has the window, and no conversation is open.
    pub(super) fn list_fills(&self) -> bool {
        self.no_split() && self.list_open
    }

    /// The list's width beside the reading pane: as dragged, but a narrow window takes it
    /// back (down to `LIST_MIN`) so the pane keeps `READER_MIN`. The dragged width is kept,
    /// and comes back when the window is wider again.
    pub(super) fn list_shown(&self) -> f32 {
        let window = self.frame.map_or(f32::MAX, |f| from_screen(f.size.width));
        let side = if self.sidebar_open { self.side_w() } else { 0. };
        self.list_width
            .min(window - side - READER_MIN)
            .max(LIST_MIN)
    }

    /// The list's width: as dragged beside the reading pane, else what the sidebar leaves.
    pub(super) fn list_w(&self) -> f32 {
        if self.list_fills() {
            self.frame
                .map_or(self.list_width, |f| from_screen(f.size.width))
                - self.sidebar_width(0.)
        } else {
            self.list_shown()
        }
    }

    /// A sidebar row with the keyboard's cursor on it: lit, ringed, and scrolled to.
    pub(super) fn cursor_on<E: Styled + ParentElement>(
        &self,
        el: E,
        t: &Theme,
        cursor: &Option<SidebarRow>,
        row: SidebarRow,
        open: bool,
        radius: f32,
    ) -> E {
        if cursor.as_ref() != Some(&row) {
            return el;
        }
        // Settings sits below the scrolled rows, always in view.
        let scrolled = row != SidebarRow::Settings;
        let el = if open { el } else { el.bg(t.hover) };
        let el = el.relative().child(
            div()
                .absolute()
                .inset_0()
                .rounded(dp(radius))
                .border_1()
                .border_color(t.mint),
        );
        if !scrolled {
            return el;
        }
        el.child(reveal(
            self.sidebar_scroll.clone(),
            self.reveal_cursor.clone(),
            SIDEBAR_CLEAR,
        ))
    }

    /// A row's sender picture, which turns into its checkbox under the pointer, and on
    /// every row while any is picked. A click on it picks the row (or not) without opening it.
    fn pick_box(
        &self,
        t: &Theme,
        i: usize,
        picked: bool,
        size: f32,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let m = &self.mails[i];
        let picking = !self.picked.is_empty();
        let side = (size * 0.64).round();
        let mark = div()
            .flex()
            .items_center()
            .justify_center()
            .size(dp(side))
            .rounded(dp(side * 0.3))
            .map(|d| {
                if picked {
                    d.bg(t.violet)
                        .child(icon("done", side * 0.75, gpui::white()))
                } else {
                    d.border_2().border_color(t.text3)
                }
            });
        div()
            .id(("pick", row_id(m, self.account_of(m))))
            .relative()
            .flex_none()
            .size(dp(size))
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .child(self.sender_avatar(m, self.in_drafts(), size))
                    .map(|d| {
                        if picking {
                            d.invisible()
                        } else {
                            d.group_hover("row", |s| s.invisible())
                        }
                    }),
            )
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(mark)
                    .when(!picking, |d| {
                        d.invisible().group_hover("row", |s| s.visible())
                    }),
            )
            .tooltip(tip(
                t.dark,
                if picked {
                    t!("list-deselect")
                } else {
                    t!("list-select")
                },
                "",
            ))
            // On press, kept from the row: it neither opens, nor stays lit as held.
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.close_swipe(cx);
                    if event.modifiers.shift {
                        this.click_row(i, event.modifiers, 1, cx);
                    } else {
                        this.toggle_pick(i, cx);
                    }
                }),
            )
    }

    fn row(&self, t: &Theme, i: usize, cx: &mut Context<Self>) -> Stateful<Div> {
        let m = &self.mails[i];
        // Snoozed here: a clock (a bell for a reminder) and the day it comes back.
        let snoozed = super::threads::snooze_of(
            self.snoozed.iter().chain(&self.snoozed_elsewhere),
            &self.account_id,
            self.account_of(m),
            m.id.as_deref(),
        );
        let picked = self.picked.contains(&i);
        let selected = i == self.selected && self.picked.len() < 2 && !self.aimless();
        // Every row has them under the pointer, each acting on its own row: the open one,
        // and the others too (they are not opened for it). Not while several are picked,
        // whose actions are the toolbar's, nor on a scheduled message.
        let quick = (selected || self.picked.len() < 2)
            && !self.in_scheduled()
            && !self.settings.row_buttons.is_empty();
        let scheduled_at = self.scheduled_draft_at(m);
        let hover = t.hover;
        // How many characters fit on a row at the list's current width (the text is cut
        // with an ellipsis by character count, so this follows the resize handle).
        let text = self.row_text();
        let width = self.list_w();
        let line = ((width - 120.) / text.char_w()).max(8.) as usize;
        // On a narrow list the tag gives way so the sender's name stays readable.
        let tag = row_tag(
            t,
            m,
            self.first_label(m)
                .map(|(index, label)| (label, self.label_tint(t, self.account_of(m), index))),
        )
        // By the list's width, not the text's: the pill keeps its own size.
        .filter(|_| width - 120. >= 36. * 7.4);
        // In search results, the mailbox each one is in (Inbox, Sent…, or Done when it has
        // no label or folder to say where), before its labels: the list mixes them. A
        // second label too, and how many more. Gives way on a narrow list, as the tag does.
        let search = self.mailbox.base() == View::Search;
        let roomy = width - 120. >= 36. * 7.4;
        let place = search
            .then(|| mailbox_of(&m.labels, m.tag.is_some() || self.first_label(m).is_some()))
            .flatten()
            .filter(|_| roomy);
        let (second, past) = if search && roomy && m.tag.is_none() {
            self.more_labels(m)
        } else {
            (None, 0)
        };
        // Where the sender would be cut for it, the second label is counted instead.
        let (second, past) = match second {
            Some(_) if width - 120. < 60. * 7.4 => (None, past + 1),
            second => (second, past),
        };
        let second = second.map(|(index, label)| {
            (
                short(&label.name, 18),
                self.label_tint(t, self.account_of(m), index),
            )
        });
        let past = (past > 0).then(|| format!("+{past}"));
        let tag_chars = [tag.as_ref(), second.as_ref()]
            .into_iter()
            .flatten()
            .map(|(label, _)| label.chars().count() + 6)
            .sum::<usize>()
            + place
                .as_ref()
                .map_or(0, |(_, name)| name.chars().count() + 6)
            + past.as_ref().map_or(0, |p| p.len() + 1);
        // The time, the count, the star and the tag keep their own size whatever the mail
        // text's: their room is counted at the default size (7.4pt a character), then in
        // characters of the row's text.
        let extras =
            13 + tag_chars + if m.thread.is_some() { 3 } else { 0 } + if m.starred { 3 } else { 0 };
        let extras = (extras as f32 * 7.4 / text.char_w()).ceil() as usize;
        // On one line, and across the window (no split), the paperclip is before the time,
        // where it is seen at a glance and always has its room.
        let by_time = text.one_line || self.no_split();
        let clip = m.has_attachments == Some(true) && by_time;
        let extras = extras + if clip { clip_chars(text.char_w()) } else { 0 };
        // On one line the sender has a column of its own, so subjects line up; the
        // subject and the start of the email have what the column and the extras leave.
        let sender_w = sender_column(width);
        let (sender_max, line) = if text.one_line {
            let column = (sender_w / text.char_w()) as usize;
            (column, line.saturating_sub(column + extras).max(8))
        } else {
            (line.saturating_sub(extras).max(6), line)
        };
        let files = files_beside_subject(m.has_attachments, line, text.char_w()).filter(|_| !clip);
        let subject_max = line - files.unwrap_or(0);
        let subject = m.shown_subject();
        let subject = short(&subject, subject_max);
        // A search's words, lit in its rows; the preview starts where they are found.
        let found: &[String] = if search { &self.search_words } else { &[] };
        let sender = m.shown_sender(self.mailbox.base() == View::Drafts);
        // On a line of its own the start of the email has the whole line; beside the
        // subject, what the subject leaves.
        let snippet_max = if text.own_lines {
            line
        } else {
            line.saturating_sub(subject.chars().count() + 2 + files.unwrap_or(0))
        };
        let snippet = if snippet_max >= 8 {
            short(&found_preview(m, found), snippet_max)
        } else {
            SharedString::default()
        };

        // Long subjects shrink with an ellipsis instead of spilling out of the row; the
        // snippet takes what is left, or a line of its own.
        let subject = div()
            .min_w(dp(0.))
            .whitespace_nowrap()
            .overflow_hidden()
            .font_weight(FontWeight::MEDIUM)
            .text_color(if selected { t.text } else { t.text2 })
            .child(lit(t, subject, found));
        // The paperclip keeps its size; the line keeps its height.
        let files = files.map(|_| {
            div()
                .flex()
                .flex_none()
                .items_center()
                .h(dp(text.second))
                .child(attachment_pill(t))
        });
        let snippet = div()
            .flex_1()
            .min_w(dp(0.))
            .whitespace_nowrap()
            .overflow_hidden()
            .text_color(t.text3)
            .child(lit(t, snippet, found));
        // On one line, between the sender's column and the time; else the lines under it.
        let line_of = |height: f32| div().flex().items_center().h(dp(height)).gap(dp(6.));
        let (beside, under) = if text.one_line {
            let words = line_of(text.first).flex_1().min_w(dp(0.));
            (
                Some(words.child(subject).children(files).child(snippet)),
                vec![],
            )
        } else if text.own_lines {
            let first = line_of(text.second).child(subject).children(files);
            (None, vec![first, line_of(text.second).child(snippet)])
        } else {
            let words = line_of(text.second).child(subject).children(files);
            (None, vec![words.child(snippet)])
        };

        // Its draft being saved: dimmed, and it does not open until the save is answered.
        let saving = self.draft_saving(m);
        div()
            .id(("row", row_id(m, self.account_of(m))))
            .group("row")
            .press(t)
            .relative()
            .flex()
            .flex_none()
            .h(dp(text.height()))
            .text_size(dp(text.size))
            .line_height(dp(text.line))
            .gap(dp(ROW_PAD))
            .px(dp(ROW_PAD))
            .py(dp(text.pad))
            .rounded(dp(12.))
            .when(!saving, |d| d.cursor_pointer())
            .when(saving, |d| {
                d.cursor_default()
                    .opacity(crate::theme::DISABLED)
                    .tooltip(crate::ui::tip(t.dark, t!("list-saving-to-drafts"), ""))
            })
            .when(selected || picked, |d| d.bg(t.selected))
            // Drawn over the row rather than as its border, which would take up space and
            // make the row (and those below it) jump.
            .when(picked, |d| {
                d.child(
                    div()
                        .absolute()
                        .inset_0()
                        .rounded(dp(12.))
                        .border_1()
                        .border_color(t.violet.opacity(0.5)),
                )
            })
            .when(!selected && !picked, |d| d.hover(move |s| s.bg(hover)))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &gpui::MouseDownEvent, window, cx| {
                    this.open_row_menu(i, event.position, window, cx)
                }),
            )
            // A right-click does not light it as held: the menu's own window takes the
            // release that would end that.
            .capture_any_mouse_down(|event, window, _| {
                if event.button == MouseButton::Right {
                    window.prevent_default();
                }
            })
            .on_click(cx.listener(move |this, event: &gpui::ClickEvent, _, cx| {
                // The release of a press that swiped it (Swipe with the mouse).
                if this.swiping.swiped_by_mouse() {
                    return;
                }
                this.click_row(i, event.modifiers(), event.click_count(), cx)
            }))
            // Dragged onto the sidebar: the inbox, Done, Trash, Spam, Starred, Snoozed or a
            // label (`drag_threads.rs`). A click still opens it: a drag starts as it moves.
            // Not with Swipe with the mouse on: pressing and moving swipes it instead.
            .when_some(
                (!saving && !self.swipes.mouse)
                    .then(|| self.dragged_threads(i, t.dark))
                    .flatten(),
                |d, dragged| {
                    d.on_drag(dragged, |dragged, grab, window, cx| {
                        crate::glide::start(dragged, grab, window, cx)
                    })
                },
            )
            // Its size, for its card when it is dragged (`drag_threads.rs`).
            .child(crate::glide::measure(
                super::drag_threads::ROWS,
                row_id(m, self.account_of(m)) as u64,
            ))
            // In Unified Inbox ("All inboxes"), show a thin vertical bar in the account's
            // configured color so corporate (Exchange) vs personal (Yandex) mail stands out.
            .when_some(
                self.mailbox
                    .is_every()
                    .then(|| self.account_color_of(m))
                    .flatten(),
                |d, accent| {
                    d.child(
                        div()
                            .absolute()
                            .left(dp(3.))
                            .top(dp(text.pad + 4.))
                            .w(dp(3.))
                            .h(dp((text.beside() - 8.).max(14.)))
                            .rounded_full()
                            .bg(accent),
                    )
                },
            )
            // The unread dot sits in the padding, so the avatar has the same space either side.
            .when(m.unread, |d| {
                d.child(
                    div()
                        .absolute()
                        .left(dp((ROW_PAD - 6.) / 2.))
                        // Level with the avatar's middle: the row's padding, then half of
                        // the lines it is beside.
                        .top(dp(text.pad + text.beside() / 2. - 3.))
                        .size(dp(6.))
                        .rounded_full()
                        .bg(t.violet),
                )
            })
            // In the middle of the sender's line and the subject's beside it, also when the
            // start of the email has a line of its own under them.
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .h(dp(text.beside()))
                    .child(self.pick_box(t, i, picked, text.avatar, cx)),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w(dp(0.))
                    .gap(dp(LINE_GAP))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(dp(8.))
                            .h(dp(text.first))
                            .map(|d| {
                                let name = div()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .min_w(dp(0.))
                                    .whitespace_nowrap()
                                    .overflow_hidden()
                                    .child(lit(t, short(&sender, sender_max), found));
                                let count = m.thread.clone().map(|n| mono(n, t.text3));
                                if text.one_line {
                                    d.child(
                                        div()
                                            .flex()
                                            .flex_none()
                                            .items_center()
                                            .gap(dp(8.))
                                            .w(dp(sender_w))
                                            .child(name)
                                            .children(count),
                                    )
                                } else {
                                    d.child(name).children(count)
                                }
                            })
                            // A point up: the star's points weigh its glyph low in its box, so centred it
                            // sat under the count and the pills beside it.
                            .when(m.starred, |d| {
                                d.child(
                                    div()
                                        .relative()
                                        .top(dp(-1.))
                                        .child(icon("star", 13., t.amber)),
                                )
                            })
                            // Half a point up: measured, its box and letters sat a third of a
                            // point below the name's middle, and its lowercase looked lower.
                            // Every account's results: whose each is.
                            .when(search && self.mailbox.is_every(), |d| {
                                d.children(self.account_mark(t, m, ("row-account", i)))
                            })
                            .children(place.map(|(icon_name, name)| {
                                place_chip(t, icon_name, &name).relative().top(dp(-0.5))
                            }))
                            .children(tag.into_iter().chain(second).map(|(label, tint)| {
                                pill(t, &label, tint).relative().top(dp(-0.5))
                            }))
                            .children(past.map(|past| meta(past, t.text3)))
                            .child(beside.unwrap_or_else(|| div().flex_1()))
                            .when(clip, |d| {
                                d.child(
                                    attachment_pill(t)
                                        .when(quick, |d| d.group_hover("row", |s| s.invisible())),
                                )
                            })
                            // Snoozed: when it comes back, in place of when it came. On the
                            // open row the quick actions take this place while it is hovered.
                            .child(
                                div()
                                    .flex()
                                    .flex_none()
                                    .items_center()
                                    // As wide as "Jul 29" at least, so the paperclips beside
                                    // it line up whatever the date.
                                    .when(by_time, |d| d.justify_end().min_w(dp(42.)))
                                    .children(snoozed.as_ref().map(|(name, when)| {
                                        super::threads::snooze_chip(t, name, when.clone())
                                    }))
                                    // A draft scheduled to send: when, in place of its date.
                                    .children(scheduled_at.filter(|_| snoozed.is_none()).map(
                                        |at| {
                                            super::threads::snooze_chip(
                                                t,
                                                "clock-arrow-up",
                                                crate::scheduled_box::when(at).into(),
                                            )
                                            .id(("draft-scheduled", i))
                                            .tooltip(tip(t.dark, t!("list-scheduled-to-send"), ""))
                                        },
                                    ))
                                    .when(snoozed.is_none() && scheduled_at.is_none(), |d| {
                                        d.child(mono(m.time.clone(), t.text3))
                                    })
                                    .when(quick, |d| d.group_hover("row", |s| s.invisible())),
                            )
                            // Quick actions on the open row, under the pointer: done, snooze,
                            // remind me. (The keyboard has E and H.) None on a scheduled
                            // message: its actions are in the reading pane.
                            .when(quick, |d| {
                                let quick = |id: &'static str, name: &'static str| {
                                    let (hover, bright) = (t.hover, t.text);
                                    div()
                                        .id((id, i))
                                        .group("quick")
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .size(dp(24.))
                                        .rounded(dp(6.))
                                        .cursor_pointer()
                                        .hover(move |s| s.bg(hover))
                                        .press(t)
                                        // Kept from the row, which would stay lit as held.
                                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                            cx.stop_propagation()
                                        })
                                        .child(
                                            icon(name, 15., t.text2)
                                                .group_hover("quick", move |s| {
                                                    s.text_color(bright)
                                                }),
                                        )
                                };
                                let buttons = self.row_buttons(i, m);
                                d.relative().child(
                                    div()
                                        .absolute()
                                        .right_0()
                                        .top(dp(-1.))
                                        .flex()
                                        .gap(dp(2.))
                                        .invisible()
                                        .group_hover("row", |s| s.visible())
                                        .children(buttons.into_iter().map(
                                            |(button, name, label, key)| {
                                                quick(row_button_id(button), name)
                                                    .tooltip(tip(t.dark, label, key))
                                                    .on_click(cx.listener(
                                                        move |this,
                                                              event: &gpui::ClickEvent,
                                                              window,
                                                              cx| {
                                                            cx.stop_propagation();
                                                            this.press_row_button(
                                                                i,
                                                                button,
                                                                event.position(),
                                                                window,
                                                                cx,
                                                            );
                                                        },
                                                    ))
                                            },
                                        )),
                                )
                            }),
                    )
                    .children(under),
            )
    }

    /// Unread picked with nothing unread left (read here, elsewhere, or none in the
    /// mailbox opened): back to All, where the read mail is, once the mailbox is listed.
    /// `listed_empty`: the Unread list has no row at all, which has no switch of its own
    /// to leave by, so it goes whatever the count says. Drawing can't switch it, so it is
    /// switched right after.
    fn leave_empty_unread(&self, listed_empty: bool, cx: &mut Context<Self>) {
        if !self.unread_only || (!listed_empty && (self.status != Status::Ready || self.fetching()))
        {
            return;
        }
        let this = cx.entity().downgrade();
        cx.defer(move |cx| {
            this.update(cx, |this, cx| {
                let none = listed_empty || (this.unread_shown() == 0 && !this.fetching());
                if this.unread_only && none {
                    this.set_unread_only(false, cx);
                }
            })
            .ok();
        });
    }

    fn list(&self, t: &Theme, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let unread = self.unread_shown();
        if unread == 0 {
            self.leave_empty_unread(false, cx);
        }
        let slots = self.list_slots(&self.visible());

        // The filters are the toolbar's actions (an icon and a word, 30pt tall): each has a
        // fixed width, so the active look behind them can slide from one to the other (and
        // nothing shifts when it does).
        // Nothing unread: the filter has no number, and can't be picked (picked already, it
        // stays, and All goes back).
        let unread_text = (unread > 0).then(|| unread.to_string());
        let unread_off = unread == 0 && !self.unread_only;
        let word = |label: &str| text_width(label, 13.5, crate::theme::SANS, cx);
        let (all_text, unread_word) = (t!("list-filter-all"), t!("list-filter-unread"));
        let widths = [
            9. + 16. + 6. + word(&all_text) + 9.,
            9. + 16.
                + 6.
                + word(&unread_word)
                + unread_text
                    .as_ref()
                    .map_or(0., |n| 6. + 7. * n.len() as f32)
                + 9.,
        ];
        // The filters and the 2pt between them.
        let mut switch_w = widths[0] + widths[1] + 2.;
        if self.is_demo() {
            switch_w += 2. + 140.;
        }
        // Dot, gap, padding and border around the pill's words.
        let offline_w = self
            .offline
            .then(|| 30. + text_width(&self.offline_label(), 12., crate::theme::SANS, cx));
        let fit = HeaderFit::new(
            self.list_w() - 1. - LIST_LEFT - LIST_RIGHT,
            switch_w,
            offline_w,
        );
        let hover = t.hover;
        let segment = |name: &str,
                       label: &str,
                       count: Option<(&str, Hsla)>,
                       active: bool,
                       off: bool,
                       width: f32| {
            let color = if active {
                t.text
            } else if off {
                t.faint
            } else {
                t.text2
            };
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(dp(6.))
                .w(dp(width))
                .h(dp(30.))
                .px(dp(9.))
                .rounded(dp(8.))
                .text_size(dp(13.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(color)
                .when(!active && !off, |d| d.hover(move |s| s.bg(hover)))
                .child(icon(name, 16., color))
                .child(label.to_string())
                .children(count.map(|(n, color)| mono(n.to_string(), color)))
        };
        // The highlight: where it is, and where it was before the last switch.
        let spot = |unread: bool| {
            if unread {
                (widths[0] + 2., widths[1])
            } else {
                (0., widths[0])
            }
        };
        let (to_x, to_w) = spot(self.unread_only);
        let (from_x, from_w) = spot(!self.unread_only);
        // The active one has the look a toolbar action has while it is pressed.
        let pill = div()
            .absolute()
            .top_0()
            .h(dp(30.))
            .rounded(dp(8.))
            .bg(t.selected);
        // Only right after a switch (not again each time the list is drawn anew).
        let switching = self
            .filter_switched
            .is_some_and(|at| at.elapsed() < Duration::from_millis(260))
            && !crate::system::reduces_motion();
        let pill = if self.filter_gen == 0 || !switching {
            pill.left(dp(to_x)).w(dp(to_w)).into_any_element()
        } else {
            pill.with_animation(
                ("filter-pill", self.filter_gen),
                Animation::new(Duration::from_millis(260)).with_easing(ease_out_quint()),
                move |d, delta| {
                    d.left(dp(from_x + (to_x - from_x) * delta))
                        .w(dp(from_w + (to_w - from_w) * delta))
                },
            )
            .into_any_element()
        };

        div()
            .flex()
            .flex_col()
            .flex_none()
            .relative()
            .w(dp(self.list_w()))
            .h_full()
            .bg(t.surface)
            .border_r_1()
            .border_color(t.border)
            // Drag the right edge to resize the list; double-click it to hide the list.
            .when(!self.list_fills(), |d| {
                d.child(
                    div()
                        .id("list-resize")
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .right(dp(-3.))
                        .w(dp(7.))
                        .cursor(gpui::CursorStyle::ResizeLeftRight)
                        .hover(|s| s.bg(gpui::white().opacity(0.06)))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, event: &gpui::MouseDownEvent, _, cx| {
                                // Twice: back to its first width.
                                if event.click_count == 2 {
                                    this.list_grab = None;
                                    this.list_width =
                                        crate::settings::Settings::default().list_width;
                                    this.keep_list_width(cx);
                                    cx.notify();
                                } else {
                                    this.list_grab =
                                        Some((from_screen(event.position.x), this.list_shown()));
                                }
                            }),
                        ),
                )
            })
            // With no split, any picked put their toolbar in the header's place, where
            // the reader's is when one is open.
            .child(if self.list_fills() && !self.picked.is_empty() {
                self.bulk_bar(t, self.list_w(), cx)
            } else {
                // One row on the top line (y = 25): the filters, then Offline and Compose.
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(dp(HEADER_GAP))
                    // With a line along its bottom, level with the reading toolbar's.
                    .h(dp(crate::ui::top_bar()))
                    .border_b_1()
                    .border_color(t.border)
                    .pl(dp(LIST_LEFT))
                    .pr(dp(LIST_RIGHT))
                    .on_mouse_down(MouseButton::Left, drag_or_zoom)
                    .child(
                        div()
                            .relative()
                            .flex()
                            .flex_none()
                            .gap(dp(2.))
                            .child(pill)
                            .child(
                                segment(
                                    "inbox",
                                    &all_text,
                                    None,
                                    !self.unread_only,
                                    false,
                                    widths[0],
                                )
                                .id("filter-all")
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.attachments_only = false;
                                    this.set_unread_only(false, cx);
                                })),
                            )
                            .child(
                                segment(
                                    "mail-dot",
                                    &unread_word,
                                    unread_text.as_deref().map(|n| (n, t.faint)),
                                    self.unread_only,
                                    unread_off,
                                    widths[1],
                                )
                                .id("filter-unread")
                                .when(!unread_off, |d| {
                                    d.cursor_pointer().on_click(
                                        cx.listener(|this, _, _, cx| {
                                            this.set_unread_only(true, cx)
                                        }),
                                    )
                                }),
                            )
                            .child({
                                let active = self.attachments_only;
                                let hover = t.hover;
                                let count = self
                                    .mails
                                    .iter()
                                    .enumerate()
                                    .filter(|&(i, m)| !self.done[i] && m.has_attachments == Some(true))
                                    .count();
                                let off = count == 0 && !active;
                                div()
                                    .id("filter-attachments")
                                    .h(dp(30.))
                                    .px(dp(9.))
                                    .rounded(dp(8.))
                                    .flex()
                                    .items_center()
                                    .gap(dp(5.))
                                    .when(active, |d| {
                                        d.bg(t.violet.opacity(0.14))
                                            .border_1()
                                            .border_color(t.violet.opacity(0.35))
                                    })
                                    .when(off, |d| d.opacity(crate::theme::DISABLED))
                                    .when(!active && !off, |d| {
                                        d.cursor_pointer().hover(move |s| s.bg(hover))
                                    })
                                    .when(active, |d| d.cursor_pointer())
                                    .tooltip(tip(t.dark, "Только с вложениями", ""))
                                    .when(!off, |d| {
                                        d.on_click(cx.listener(|this, _, _, cx| {
                                            this.attachments_only = !this.attachments_only;
                                            cx.notify();
                                        }))
                                    })
                                    .child(icon(
                                        "clip",
                                        14.,
                                        if active { t.violet } else { t.text2 },
                                    ))
                                    .when(count > 0, |d| {
                                        d.child(
                                            div()
                                                .text_size(dp(11.5))
                                                .text_color(if active { t.violet } else { t.faint })
                                                .child(count.to_string()),
                                        )
                                    })
                            })
                            .when(self.is_demo(), |d| {
                                d.child(segment(
                                    "reply",
                                    &t!("list-filter-needs-reply"),
                                    Some(("2", t.rose)),
                                    false,
                                    false,
                                    140.,
                                ))
                            }),
                    )
                    .child(div().flex_1().min_w(dp(0.)).mx(dp(-HEADER_GAP / 2.)))
                    .when(self.offline, |d| d.child(self.offline_pill(t, fit.words)))
                    // Compose as the reading toolbar's actions are: its icon and word (just
                    // the icon where the list is narrow). The word ends as far from the line
                    // as the rest of the bar's edges.
                    .child({
                        let worded = fit.compose != ComposeLook::Icon;
                        super::reading::action_button(t, "draft", &t!("list-compose"), worded)
                            .id("compose")
                            .mr(dp(if worded { -9. } else { -7. }))
                            .press(t)
                            .tooltip(tip(
                                t.dark,
                                t!("list-new-message"),
                                crate::shortcuts::label("compose"),
                            ))
                            .on_click(
                                cx.listener(|this, _, _, cx| {
                                    this.open_compose(ComposeKind::New, cx)
                                }),
                            )
                    })
            })
            // While mail is checked, a thin line glides along the top of the list, on the
            // header's line (`LoadingLine`).
            .child(self.checking_line.view(t, "checking-mail"))
            .children(self.search_heading(t))
            .child(self.rows(t, &slots, window, cx))
    }

    /// Only the rows in and near view are built; spacers of the exact height stand in for
    /// the rest, so scrolling, the scroll position and `near_list_end` work as before.
    fn rows(
        &self,
        t: &Theme,
        slots: &[Slot],
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let pull = self.pull_indicator(t);
        let row_h = self.row_height();
        let lead = self.pull_height().map_or(0., |h| h + SLOT_GAP);
        let view_h = from_screen(self.list_scroll.bounds().size.height);
        let target = self.pick_end.unwrap_or(self.selected);
        if view_h > 0.
            && self.reveal_row.replace(false)
            && let Some(k) = slots.iter().position(|s| *s == Slot::Row(target))
        {
            let top = lead + slot_top(slots, k, row_h);
            let scroll = -from_screen(self.list_scroll.offset().y);
            if let Some(to) = reveal_scroll(top, top + row_h, scroll, view_h) {
                self.list_scroll
                    .set_offset(gpui::point(px(0.), to_screen(-to)));
            }
        }
        // As GPUI will clamp it once laid out, so rows removed at the end of a scrolled
        // list never leave a frame with nothing drawn.
        let total = slot_top(slots, slots.len(), row_h);
        // Nor past the top: a fast scroll up at the top hands GPUI an offset above it, which
        // it clamps only once laid out. Read as is, rows were left out (or all of them, a
        // blank frame) for as long as the momentum lasted.
        let scroll = (-from_screen(self.list_scroll.offset().y))
            .min((lead + total + 10. - view_h).max(0.))
            .max(0.)
            - lead;
        // The window bounds the list's height, so this holds even before the first layout
        // or right after a resize, when the list's own bounds are a frame old.
        let tallest = from_screen(window.viewport_size().height);
        let (range, above, below) =
            window_of(slots, scroll - OVERDRAW, scroll + tallest + OVERDRAW, row_h);
        let group = |age: Age| {
            div()
                .flex_none()
                .h(dp(HEADER_H))
                .pl(dp(14.))
                .pt(dp(14.))
                .pb(dp(6.))
                .child(overline(age.heading(), t.faint))
        };
        // The group scrolled past stays pinned at the top until the next heading pushes it
        // out of view.
        let pinned = pinned_header(slots, scroll, row_h).map(|(age, top, past)| {
            // The fade comes in over the first rows scrolled past the heading, not all at once.
            let fade = Hsla {
                a: t.surface.a * (past / (PINNED_FADE / 2.)).clamp(0., 1.),
                ..t.surface
            };
            div()
                .absolute()
                .top(dp(top))
                .left(dp(LIST_LEFT))
                .right(dp(LIST_RIGHT))
                .child(div().bg(t.surface).child(group(age)))
                // Rows fade out under it rather than end at a hard edge.
                .child(div().h(dp(PINNED_FADE)).bg(crate::theme::gradient(
                    180.,
                    fade,
                    Hsla { a: 0., ..t.surface },
                )))
        });
        let first = range.start;
        // The section the first entry built is in, for a folding section's rows.
        let mut section = slots[..first].iter().rev().find_map(|s| match *s {
            Slot::Section(section) => Some(section),
            _ => None,
        });
        let rows = div()
            .id("rows")
            .flex()
            .flex_col()
            .flex_1()
            // The rows (a picked one's highlight) start and end where the header's switch
            // and Compose do.
            .pl(dp(LIST_LEFT))
            .pr(dp(LIST_RIGHT))
            .pb(dp(10.))
            .overflow_y_scroll()
            // Across is a row's swipe (`swiping.rs`), never a scroll of the list.
            .map(|mut d| {
                d.style().restrict_scroll_to_axis = Some(true);
                d
            })
            .track_scroll(&self.list_scroll)
            .on_scroll(cx.listener(|this, event, _, cx| this.pull_list(event, cx)))
            .children(pull.map(|strip| div().flex_none().mb(dp(SLOT_GAP)).child(strip)))
            .child(
                // The rows, in a box that does not move and hears the trackpad before the
                // list scrolls: a row's swipe takes its gestures (`swiping.rs`).
                div()
                    .flex()
                    .flex_col()
                    .flex_none()
                    .on_scroll(cx.listener(|this, event, window, cx| {
                        if this.swipe_wheel(event, window, cx) {
                            cx.stop_propagation();
                        }
                    }))
                    .child(div().flex_none().h(dp(above)))
                    .children(slots[range].iter().enumerate().map(|(n, slot)| {
                        if let Slot::Section(next) = *slot {
                            section = Some(next);
                        }
                        let el = match *slot {
                            Slot::Section(section) => self.section_heading(t, section, cx),
                            Slot::Header(age) => group(age).into_any_element(),
                            Slot::Row(i) => self.swipe_row(t, i, self.row(t, i, cx), window, cx),
                            // More is on its way: placeholder rows that breathe while the next
                            // page loads (it starts on its own as the end of the list comes near).
                            Slot::Waiting(n) => waiting_row(t, n),
                        };
                        let gap = if first + n > 0 { SLOT_GAP } else { 0. };
                        let el = div().flex_none().pt(dp(gap)).child(el).into_any_element();
                        // A section folding or unfolding: its rows shrink or grow as they fade.
                        match section
                            .filter(|_| !matches!(slot, Slot::Section(_)))
                            .and_then(|s| Some((s, self.fold_moving(s.fold_key())?)))
                        {
                            Some((s, fold)) => super::sidebar::folding_row(
                                el,
                                ("list-fold-row", fold * 100_000 + first + n),
                                !self.folded(s),
                                slot.height(row_h) + gap,
                            ),
                            None => el,
                        }
                    }))
                    .child(div().flex_none().h(dp(below))),
            );
        div()
            .relative()
            .flex()
            .flex_col()
            .flex_1()
            .min_h(dp(0.))
            // A pinned heading pushed up goes under the header, not over it.
            .overflow_hidden()
            .child(rows)
            .children(pinned)
    }

    /// Whether the list is in sections: Starred first (Settings › Appearance), in an inbox
    /// (All inboxes and Split Inbox's tabs too) with starred threads listed. Without any,
    /// it is the plain list.
    pub(super) fn in_sections(&self) -> bool {
        if !self.look.starred_first || !inbox_like(self.mailbox) {
            return false;
        }
        let query = self.demo_query();
        (0..self.mails.len()).any(|i| self.mails[i].starred && self.shows(i, &query))
    }

    pub(super) fn folded(&self, section: Section) -> bool {
        self.settings
            .collapsed
            .iter()
            .any(|k| k == section.fold_key())
    }

    /// Folded and done folding: its rows are out of the list.
    pub(super) fn folded_away(&self, section: Section) -> bool {
        self.folded(section) && self.fold_moving(section.fold_key()).is_none()
    }

    /// Folds a section away, or back, as a sidebar section folds. An open thread folded
    /// away stays open, as the sidebar's open mailbox stays.
    fn toggle_section(&mut self, section: Section, cx: &mut Context<Self>) {
        if !self.folded(section) {
            self.picked
                .retain(|i| Section::of(self.mails[*i].starred) != section);
        }
        self.toggle_fold(section.fold_key(), cx);
    }

    /// A section's heading: its title, as the groups' headings are, and the arrow that
    /// folds it, as a sidebar section's.
    fn section_heading(&self, t: &Theme, section: Section, cx: &mut Context<Self>) -> AnyElement {
        let bright = t.text2;
        div()
            .id(("list-section", section as usize))
            .group("list-section")
            .flex()
            .flex_none()
            .items_center()
            .gap(dp(4.))
            .h(dp(HEADER_H))
            .pl(dp(14.))
            .pt(dp(14.))
            .pb(dp(6.))
            .cursor_pointer()
            .child(
                overline(section.title(), t.text3)
                    .group_hover("list-section", move |s| s.text_color(bright)),
            )
            .child(super::sidebar::fold_chevron(
                icon("down", 11., t.text3)
                    .group_hover("list-section", move |s| s.text_color(bright)),
                !self.folded(section),
                self.fold_moving(section.fold_key())
                    .map(|n| ("list-section-arrow", 2 * n + section as usize)),
            ))
            .on_click(cx.listener(move |this, _, _, cx| this.toggle_section(section, cx)))
            .into_any_element()
    }

    /// The list's entries for the `visible` rows.
    fn list_slots(&self, visible: &[usize]) -> Vec<Slot> {
        if self.in_sections() {
            return sectioned(
                visible
                    .iter()
                    .map(|&i| (i, self.mails[i].starred, self.mails[i].age)),
                |section| self.folded_away(section),
                self.more().is_some(),
            );
        }
        let mut slots = slots(
            visible.iter().map(|&i| (i, self.mails[i].age)),
            self.more().is_some(),
        );
        // Scheduled is ahead in time, soonest first: no groups over it.
        if self.in_scheduled() {
            slots.retain(|slot| !matches!(slot, Slot::Header(_)));
        }
        slots
    }

    /// A thread row's text: the mail text size is the emails' alone, the list keeps its
    /// size (the interface zoom makes it bigger).
    pub(super) fn row_text(&self) -> RowText {
        self.row_text_at(self.no_split())
    }

    /// As `row_text`, across the window (`wide`, no split) or beside the reading pane.
    pub(super) fn row_text_at(&self, wide: bool) -> RowText {
        RowText::of(crate::settings::TextSize::Default)
            .with_own_lines(self.settings.subject_own_line)
            .with_density(self.look.density, wide)
    }

    /// A thread row's height, in points.
    fn row_height(&self) -> f32 {
        self.row_text().height()
    }

    /// The thread to hold in place while rows come in above it (`hold_anchor`), and where it
    /// starts in the list: the open one if it is in view, or the first in view. None at the
    /// top of the list (rows that come in show there) and before it is laid out.
    pub(super) fn list_anchor(&self) -> Option<(ThreadKey, f32)> {
        let height = from_screen(self.list_scroll.bounds().size.height);
        if height <= 0. {
            return None;
        }
        let slots = self.list_slots(&self.visible());
        let row_h = self.row_height();
        let lead = self.pull_height().map_or(0., |h| h + SLOT_GAP);
        let scroll = -from_screen(self.list_scroll.offset().y) - lead;
        let k = anchor_slot(&slots, self.selected, scroll, height, row_h)?;
        let Slot::Row(row) = slots[k] else {
            return None;
        };
        Some((
            self.thread_key(&self.mails[row]),
            slot_top(&slots, k, row_h),
        ))
    }

    /// Scrolls the list by as much as the anchor's thread (`list_anchor`) moved, so it stays
    /// where it was on screen.
    pub(super) fn hold_anchor(&self, (key, top): (ThreadKey, f32)) {
        let slots = self.list_slots(&self.visible());
        let Some(k) = slots
            .iter()
            .position(|s| matches!(*s, Slot::Row(i) if self.thread_key(&self.mails[i]) == key))
        else {
            return;
        };
        let moved = slot_top(&slots, k, self.row_height()) - top;
        if moved.abs() < 0.5 {
            return;
        }
        let scroll = (-from_screen(self.list_scroll.offset().y) + moved).max(0.);
        self.list_scroll
            .set_offset(gpui::point(px(0.), to_screen(-scroll)));
    }

    /// The pull-to-refresh strip's height now, when it is drawn.
    fn pull_height(&self) -> Option<f32> {
        if self.pull > 0. {
            return Some(rubber_band(self.pull));
        }
        self.pull_anim
            .map(|(from, to, start)| settle(from, to, start).max(0.))
    }

    /// A search's own line above its results: what was searched for (the search field in
    /// the sidebar cuts a long one), and how many results there are in all.
    fn search_heading(&self, t: &Theme) -> Option<Div> {
        if self.mailbox.base() != View::Search {
            return None;
        }
        let count = self.search_total().map(|(n, exact)| {
            let count = crate::i18n::number(n as u64);
            if exact {
                t!("list-search-count", n = n, count = count)
            } else {
                t!("list-search-about", n = n, count = count)
            }
        });
        Some(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(dp(10.))
                .h(dp(34.))
                .pl(dp(LIST_LEFT))
                .pr(dp(LIST_RIGHT))
                .child(
                    div()
                        .flex_1()
                        .min_w(dp(0.))
                        .truncate()
                        .text_size(dp(13.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(t.text2)
                        .child(t!("list-search-for", query = self.typed_query())),
                )
                .children(count.map(|words| meta(words, t.text3).flex_none().whitespace_nowrap())),
        )
    }

    /// An empty mailbox other than an inbox (which gets the Inbox Zero screen, see `shows_zero`).
    pub(super) fn empty_mailbox(&self, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let search = self.mailbox.base() == View::Search;
        // Attachments-only filter active with zero matching threads: offer one-click reset.
        if self.attachments_only {
            return div()
                .flex_1()
                .min_w(dp(0.))
                .h_full()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(dp(12.))
                .px(dp(EMPTY_SIDE))
                .text_center()
                .child(icon("clip", 24., t.text3))
                .child(
                    div()
                        .text_size(dp(13.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(t.text2)
                        .child(t!("extras-attachments-empty")),
                )
                .child(
                    button(t, ButtonKind::Secondary, &t!("extras-attachments-reset"), None)
                        .id("reset-attachments-filter")
                        .press_soft()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.attachments_only = false;
                            cx.notify();
                        })),
                )
                .into_any_element();
        }
        // Not empty at all: filtered, or the rest could not be had.
        let filtered = self.unread_only && !self.all_cleared();
        if filtered {
            // Nothing unread listed under Unread: back to All (`leave_empty_unread`), even
            // if the count still says otherwise (a thread not listed yet, a count behind).
            self.leave_empty_unread(true, cx);
            return div().into_any_element();
        }
        let unlisted = match self.mailbox {
            View::ALL_INBOXES => !self.all_inboxes_whole,
            view => self.next_pages.contains_key(&view),
        };
        let (title, line) = if search {
            (
                t!("list-empty-search-title"),
                t!(
                    "list-empty-search-line",
                    query = short(&self.typed_query(), 60)
                ),
            )
        } else if unlisted {
            (
                t!("list-empty-unlisted-title"),
                t!("list-empty-unlisted-line"),
            )
        } else {
            (
                t!("list-empty-title", mailbox = self.inbox_name()),
                match self.mailbox.base() {
                    View::Snoozed => t!("list-empty-snoozed-line"),
                    View::Scheduled => t!("list-empty-scheduled-line"),
                    View::Reminders => t!("list-empty-reminders-line"),
                    _ => t!("list-empty-line"),
                },
            )
        };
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
            .child(serif(&title, 56., t.text))
            .child(
                div()
                    .text_size(dp(15.))
                    .line_height(dp(24.))
                    .text_color(t.text2)
                    .child(line),
            )
            .into_any_element()
    }

    /// A star falls now and then while Inbox Zero is in front of you, drawn every frame
    /// while it falls; between falls one timer waits for the next and nothing is drawn.
    /// None with Reduce Motion, while the window is in the background, and while it comes up.
    pub(super) fn move_sky(
        &mut self,
        zero_shown: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !zero_shown {
            self.sky = None;
            self.sky_timer = None;
            return;
        }
        if self.arrival.is_some() {
            return;
        }
        let sky = self.sky.get_or_insert_with(crate::sky::Sky::new);
        let now = sky.now();
        if !window.is_window_active() || (!sky.falling() && crate::system::reduces_motion()) {
            sky.rest(now);
            self.sky_timer = None;
            return;
        }
        if sky.due(now) {
            sky.start(now);
        }
        if sky.falling() {
            self.sky_timer = None;
            window.request_animation_frame();
            return;
        }
        if self.sky_timer.is_some() {
            return;
        }
        let wait = Duration::from_secs_f32(sky.wait(now).unwrap_or(0.));
        self.sky_timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            this.update(cx, |this, cx| {
                this.sky_timer = None;
                cx.notify();
            })
            .ok();
        }));
    }

    /// The Inbox zero sky. `waiting`: an inbox known to be empty, shown at once while it is
    /// checked again: a light runs along the horizon until the check is through.
    pub(super) fn zero(
        &self,
        t: &Theme,
        waiting: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let ink = c(0xf5f3ef, 1.);
        let soft = c(0xffffff, 0.7);
        let arrival = self.arrival.unwrap_or(Arrival::SETTLED);
        // "Inbox zero." on one line: 120 pt, or smaller where the words are longer than the
        // pane is wide (as in some languages), within its sides.
        let headline = t!("list-inbox-zero");
        let headline_size = {
            const MOST: f32 = 120.;
            let room = self.frame.map_or(0., |f| from_screen(f.size.width))
                - self.sidebar_width(0.)
                - 2. * EMPTY_SIDE;
            let wide = text_width(&headline, MOST, crate::theme::serif(), cx);
            if room > 0. && wide > room {
                // A little under, for the italic word, which runs wider than it measures.
                (MOST * room / wide * 0.94).floor().max(40.)
            } else {
                MOST
            }
        };
        let settle = |d: Div, shown: f32| d.relative().top(dp(drop_for(shown))).opacity(shown);
        // Deterministic star field.
        let mut seed = 7u32;
        let mut rnd = move || {
            seed = (seed.wrapping_mul(9301).wrapping_add(49297)) % 233280;
            seed as f32 / 233280.
        };
        let stars: Vec<Div> = (0..48)
            .map(|i| {
                let (x, y, a) = (rnd(), rnd() * 0.42, 0.2 + rnd() * 0.6);
                let size = if a > 0.7 { 2.5 } else { 1.5 };
                div()
                    .absolute()
                    .left(relative(x))
                    .top(relative(y))
                    .size(dp(size))
                    .rounded_full()
                    .bg(c(0xffffff, a * arrival.star(i)))
            })
            .collect();
        let falling = self
            .sky
            .as_ref()
            .and_then(|sky| sky.fall(sky.now()))
            .map(|(fall, dots)| {
                div()
                    .absolute()
                    .left(relative(fall.x))
                    .top(relative(fall.y))
                    .children(dots.into_iter().map(|dot| {
                        div()
                            .absolute()
                            .left(dp(dot.x - dot.size / 2.))
                            .top(dp(dot.y - dot.size / 2.))
                            .size(dp(dot.size))
                            .rounded_full()
                            .bg(c(0xfffaf0, dot.alpha))
                    }))
            });
        // The sample inbox keeps the day its mail is from.
        let today = if self.is_demo() {
            chrono::NaiveDate::from_ymd_opt(2025, 11, 20)
                .map(|day| crate::i18n::upper(&crate::when::day(day, crate::when::FULL_DAY)))
                .unwrap_or_default()
        } else {
            crate::i18n::upper(&crate::when::local(
                chrono::Local::now(),
                crate::when::FULL_DAY,
            ))
        };
        let layer = |index: usize, angle: f32, color: u32, alpha: f32, end: f32| {
            let shown = arrival.glow(index);
            // Each reaches further from its edge as it brightens, so the light rises.
            let reach = end * (0.6 + 0.4 * shown);
            div()
                .absolute()
                .inset_0()
                .bg(fade(angle, color, alpha * shown, reach))
        };

        let below = if self.can_undo() {
            div()
                .flex()
                .items_center()
                .gap(dp(6.))
                .child(meta(t!("list-undo-press"), c(0xffffff, 0.5)))
                .child({
                    // ⌘Z undoes too, whatever Undo's own key is.
                    let key = crate::shortcuts::label("undo");
                    let fallback = t!("list-undo-key");
                    kbd(
                        &Theme::dark(),
                        if key.is_empty() { &fallback } else { &key },
                    )
                })
                .child(meta(t!("list-undo-after"), c(0xffffff, 0.5)))
        } else {
            // The day's line, centred; a quote has its author set apart below it.
            let today = crate::inspiration::line_for(chrono::Local::now().date_naive());
            let (line, author) = crate::inspiration::split(&today);
            div()
                .w_full()
                .px(dp(32.))
                .flex()
                .flex_col()
                .items_center()
                .gap(dp(12.))
                .child(
                    div()
                        .max_w(dp(620.))
                        .text_center()
                        .font_family(crate::theme::serif())
                        .when(crate::theme::serif_italic(), |d| d.italic())
                        .text_size(dp(28.))
                        .line_height(dp(34.))
                        .text_color(soft)
                        .child(line.to_string()),
                )
                .children(
                    author.map(|author| overline(crate::i18n::upper(author), c(0xffffff, 0.55))),
                )
        };

        div().flex_1().min_w(dp(0.)).h_full().bg(t.surface).child(
            div()
                .relative()
                .flex()
                .flex_col()
                .items_center()
                .size_full()
                .overflow_hidden()
                .bg(c(0x0a0912, 1.))
                // Aurora: GPUI has no blur filter, so the glow is layered two-stop gradients.
                .child(layer(0, 45., 0x6b4dff, 0.9, 0.62))
                .child(layer(2, 315., 0xffa94d, 0.6, 0.5))
                .child(layer(1, 0., 0xff4fa0, 0.55, 0.42))
                .child(layer(3, 300., 0x3fa9ff, 0.22, 0.4))
                .children(stars)
                .children(falling)
                // Two halves with the horizon between: each holds its content in its middle.
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_none()
                        .items_center()
                        .justify_center()
                        .w_full()
                        .h(relative(HORIZON))
                        .child(settle(overline(today, c(0xffffff, 0.55)), arrival.date()))
                        .child(div().h(dp(18.)).flex_none())
                        .child(settle(
                            serif(&headline, headline_size, ink)
                                .px(dp(EMPTY_SIDE))
                                .text_center(),
                            arrival.headline(),
                        ))
                        .child(div().h(dp(14.)).flex_none())
                        // As a real account shows it: the date and the headline; the day's
                        // thought is below the horizon.
                        .child(settle(div(), arrival.line())),
                )
                // Drawn out from the middle, and fading towards both ends. While it is
                // checked again, a light runs back and forth over it.
                .child(
                    div()
                        .relative()
                        .flex()
                        .flex_none()
                        .w(relative(arrival.horizon()))
                        .h(dp(1.))
                        .child(div().flex_1().h_full().bg(gradient(
                            90.,
                            c(0xffffff, 0.),
                            c(0xffffff, 0.28),
                        )))
                        .child(div().flex_1().h_full().bg(gradient(
                            90.,
                            c(0xffffff, 0.28),
                            c(0xffffff, 0.),
                        )))
                        // Over it, the loading bar, fading in and out.
                        .when(waiting, |d| {
                            d.child(
                                div()
                                    .absolute()
                                    .left_0()
                                    .right_0()
                                    .top(dp(-0.5))
                                    .child(self.zero_line.bar_only(t, "zero-waiting")),
                            )
                        }),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .items_center()
                        .justify_center()
                        .w_full()
                        .gap(dp(18.))
                        .child(settle(below, arrival.below())),
                )
                .child(self.zero_compose(arrival, cx)),
        )
    }

    /// Compose on Inbox zero: the list and its bar are gone, so a glass button in the top
    /// right corner, on the top line (y = 25) where the bar's own Compose sat. It comes in
    /// with the date.
    fn zero_compose(&self, arrival: Arrival, cx: &mut Context<Self>) -> impl IntoElement {
        let shown = arrival.date();
        let key = crate::shortcuts::label("compose");
        div()
            .id("zero-compose")
            .absolute()
            .top(dp(10. + drop_for(shown)))
            .right(dp(16.))
            .opacity(shown)
            .flex()
            .items_center()
            .gap(dp(8.))
            .h(dp(30.))
            .pl(dp(10.))
            .pr(dp(if key.is_empty() { 12. } else { 6. }))
            .rounded_full()
            .bg(c(0xffffff, 0.08))
            .border_1()
            .border_color(c(0xffffff, 0.16))
            .cursor_pointer()
            .hover(|s| s.bg(c(0xffffff, 0.14)).border_color(c(0xffffff, 0.24)))
            .active(|s| s.bg(c(0xffffff, 0.2)))
            .child(icon("draft", 15., c(0xffffff, 0.85)))
            .child(
                div()
                    .text_size(dp(13.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(c(0xffffff, 0.9))
                    .child(t!("list-compose")),
            )
            .when(!key.is_empty(), |d| d.child(kbd(&Theme::dark(), &key)))
            .on_click(cx.listener(|this, _, _, cx| this.open_compose(ComposeKind::New, cx)))
    }
}

/// When the day after `now` starts: its midnight, or the first moment of it where a
/// clock change skips midnight.
pub(super) fn next_day_start<Tz: chrono::TimeZone>(
    now: &chrono::DateTime<Tz>,
) -> chrono::DateTime<Tz> {
    let zone = now.timezone();
    now.date_naive()
        .succ_opt()
        .and_then(|day| {
            (0..24).find_map(|hour| {
                zone.from_local_datetime(&day.and_hms_opt(hour, 0, 0)?)
                    .earliest()
            })
        })
        .unwrap_or_else(|| now.clone() + chrono::Duration::days(1))
}

/// Whether an empty `view` is Inbox Zero rather than "Nothing in …": an account's Inbox or
/// one of its Split Inbox tabs, or All inboxes. Never while mail is filtered away (Unread:
/// not everything listed was `cleared`), while a page of it is still unchecked
/// (`unchecked_page`), or, for All inboxes, until every account's was listed whole.
pub(super) fn shows_zero(
    view: View,
    demo: bool,
    cleared: bool,
    unchecked_page: bool,
    all_inboxes_whole: bool,
) -> bool {
    match view {
        View::ALL_INBOXES => all_inboxes_whole && cleared,
        view if view.is_every() || !inbox_like(view) => false,
        _ if demo => true,
        _ => cleared && !unchecked_page,
    }
}

/// See `Nimbra::zero_inputs`. The rows are told apart by where they are kept, which changes
/// whenever a listing replaces them; marking done in place changes `left`.
#[derive(Clone, PartialEq)]
pub(super) struct ZeroInputs {
    mailbox: View,
    ready: bool,
    whole: bool,
    account_gen: u64,
    rows: (usize, usize),
    left: usize,
    saved_empty: bool,
    saved_empty_elsewhere: usize,
    accounts: usize,
    stores: usize,
}

/// The space either side of a row's avatar, and at the row's right.
pub(super) const ROW_PAD: f32 = 14.;

/// The list header's margins: All / Unread and Compose sit this far from the lines either
/// side, as far as the reading toolbar's first icon does from its edge.
pub(super) const LIST_LEFT: f32 = 18.;

pub(super) const LIST_RIGHT: f32 = 18.;

pub(super) const HEADER_GAP: f32 = 8.;

/// How Compose is drawn, as the room for it shrinks.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum ComposeLook {
    Keyed,
    Plain,
    Icon,
}

impl ComposeLook {
    pub(super) fn width(self) -> f32 {
        match self {
            // The button, less the 9 or 7 it reaches into the margin.
            ComposeLook::Keyed | ComposeLook::Plain => 92.,
            ComposeLook::Icon => 24.,
        }
    }
}

/// What fits in the list's one-row header. The list can be 300pt narrow, so first the
/// Offline pill loses its words, then Compose its key, then Compose its label.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct HeaderFit {
    pub(super) words: bool,
    pub(super) compose: ComposeLook,
}

impl HeaderFit {
    pub(super) fn new(room: f32, switch: f32, offline: Option<f32>) -> Self {
        use ComposeLook::{Icon, Keyed, Plain};
        for (words, compose) in [(true, Keyed), (false, Keyed), (false, Plain)] {
            let pill = offline.map_or(0., |wide| HEADER_GAP + if words { wide } else { 22. });
            if switch + pill + HEADER_GAP + compose.width() <= room {
                return HeaderFit { words, compose };
            }
        }
        HeaderFit {
            words: false,
            compose: Icon,
        }
    }
}

/// A row's tag: the sample mail's own, else the label given, in its colour.
pub(super) fn row_tag(
    t: &Theme,
    m: &Mail,
    label: Option<(&mail::Label, Hsla)>,
) -> Option<(SharedString, Hsla)> {
    match &m.tag {
        Some((name, accent)) => Some((name.clone(), t.accent(*accent))),
        None => label.map(|(label, tint)| (short(&label.name, 18), tint)),
    }
}

/// The mailbox a search result is in, as the sidebar names it and with its icon, from the
/// labels every account gives a thread (an IMAP account's folders are given Gmail's): where
/// it really is first (Scheduled to send from here, Trash, Spam), then Inbox, Drafts, Sent,
/// and otherwise Done, unless it is `filed` under a label or folder of its own, which
/// says where it is better. A thread with no labels at all is not guessed at.
pub(super) fn mailbox_of(labels: &[String], filed: bool) -> Option<(&'static str, SharedString)> {
    if labels.is_empty() {
        return None;
    }
    let has = |label: &str| labels.iter().any(|l| l == label);
    Some(if has(SCHEDULED_LABEL) {
        ("clock-arrow-up", t!("list-mailbox-scheduled"))
    } else if has("TRASH") {
        ("trash", t!("list-mailbox-trash"))
    } else if has("SPAM") {
        ("ban", t!("list-mailbox-spam"))
    } else if has("INBOX") {
        ("inbox", t!("list-mailbox-inbox"))
    } else if has("DRAFT") {
        ("draft", t!("list-mailbox-drafts"))
    } else if has("SENT") {
        ("send", t!("list-mailbox-sent"))
    } else if filed {
        return None;
    } else {
        ("done", t!("list-mailbox-done"))
    })
}

/// A search result's mailbox: shaped as a label's pill, with the mailbox's icon for its dot.
pub(super) fn place_chip(t: &Theme, icon_name: &str, name: &str) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(dp(5.))
        .pl(dp(6.))
        .pr(dp(9.))
        .py(dp(2.))
        .rounded_full()
        .bg(t.hover)
        .border_1()
        .border_color(t.border)
        .child(icon(icon_name, 11., t.text3))
        .child(meta(name.to_string(), t.text2))
}

/// The list's fixed heights, so the rows out of view can be left out and stood in for
/// exactly: a thread's row (its padding, its two lines and the gap between them), a day's
/// heading, a placeholder row while the next page loads, and the space between any two.
#[cfg(test)]
const ROW_H: f32 = 12. + 22. + LINE_GAP + 18. + 12.;

/// Between a row's two lines: with the room above the subject's letters, as much as a
/// label on the first line has beside it (8).
pub(super) const LINE_GAP: f32 = 5.;
/// The sender's column on one-line rows, in a list `width` wide, so subjects line up.
pub(super) fn sender_column(width: f32) -> f32 {
    ((width - 120.) * 0.3).clamp(90., 220.)
}

/// The fewest characters of a subject kept beside the paperclip: a narrower list drops the
/// paperclip instead.
const MIN_SUBJECT: usize = 10;

/// A row's paperclip, right after its subject: the characters of the line (`line` of them,
/// `char_w` wide) it takes with the gap before it, which the subject gives up. `None` without
/// files (or not known), or when the subject would keep under `MIN_SUBJECT`.
fn files_beside_subject(has: Option<bool>, line: usize, char_w: f32) -> Option<usize> {
    let chars = clip_chars(char_w);
    (has == Some(true) && line >= chars + MIN_SUBJECT).then_some(chars)
}

/// The characters of a line (`char_w` wide) the paperclip takes, with the gap before it.
fn clip_chars(char_w: f32) -> usize {
    ((ATTACHMENT_PILL_WIDTH + 6.) / char_w).ceil() as usize
}

/// A thread row's text at the mail text size: its size and line height, and the heights
/// of its two lines (the sender's, and the subject's). Default is the one `ROW_H` is for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct RowText {
    pub(super) size: f32,
    pub(super) line: f32,
    pub(super) first: f32,
    pub(super) second: f32,
    /// The subject and the start of the email on lines of their own (Settings ›
    /// Appearance): a third line, as tall as the second.
    pub(super) own_lines: bool,
    /// Comfortable and Compact density: the subject beside the sender, on one line.
    pub(super) one_line: bool,
    /// The room above and below its lines.
    pub(super) pad: f32,
    pub(super) avatar: f32,
}

impl RowText {
    pub(super) fn of(size: crate::settings::TextSize) -> Self {
        use crate::settings::TextSize::{Default, ExtraLarge, Huge, Large, Largest, Medium, Small};
        let (size, line, first, second) = match size {
            Small => (12., 17., 20., 17.),
            Default | Medium => (13., 18., 22., 18.),
            Large => (14.5, 20., 24., 20.),
            ExtraLarge | Huge | Largest => (16., 22., 26., 22.),
        };
        RowText {
            size,
            line,
            first,
            second,
            own_lines: false,
            one_line: false,
            pad: 12.,
            avatar: 28.,
        }
    }

    /// The same with the subject and the start of the email on lines of their own.
    pub(super) fn with_own_lines(self, own_lines: bool) -> Self {
        RowText { own_lines, ..self }
    }

    /// The same at a density (Settings › Appearance). Across the window (`wide`, no
    /// split) Comfortable and Compact are one line, which ignores own lines; beside the
    /// reading pane their lines stay stacked, closer together, as Gmail's do.
    pub(super) fn with_density(self, density: Density, wide: bool) -> Self {
        let (one_line, pad, avatar) = match density {
            Density::Default => return self,
            Density::Comfortable if wide => (true, 11., self.first - 2.),
            Density::Compact if wide => (true, 5., self.first - 2.),
            Density::Comfortable => (false, 8., self.avatar),
            Density::Compact => (false, 4., 24.),
        };
        RowText {
            one_line,
            own_lines: self.own_lines && !one_line,
            pad,
            avatar,
            ..self
        }
    }

    /// The height the avatar is centred in: the sender's line and the subject's.
    pub(super) fn beside(self) -> f32 {
        if self.one_line {
            self.first
        } else {
            self.first + LINE_GAP + self.second
        }
    }

    /// The row's height: its padding, its lines and the gaps between them.
    pub(super) fn height(self) -> f32 {
        let third = if self.own_lines {
            LINE_GAP + self.second
        } else {
            0.
        };
        2. * self.pad + self.beside() + third
    }

    /// An average character's width, for cutting text to fit by count.
    pub(super) fn char_w(self) -> f32 {
        7.4 * self.size / 13.
    }
}
const HEADER_H: f32 = 14. + 12. + 6.;
const WAITING_H: f32 = 14. + 3. + 9. + 8. + 9. + 14.;
pub(super) const SLOT_GAP: f32 = 2.;
/// How far below a pinned heading the rows fade out.
const PINNED_FADE: f32 = 24.;
/// How far past the visible rows they are built, so a fast scroll never shows a gap.
const OVERDRAW: f32 = 400.;

/// One entry of the list: a section's or a group's heading, a thread by its row, or one
/// of the placeholder rows for the next page.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Slot {
    Section(Section),
    Header(Age),
    Row(usize),
    Waiting(usize),
}

impl Slot {
    /// Its height, with thread rows `row_h` tall (`RowText::height`).
    fn height(self, row_h: f32) -> f32 {
        match self {
            Slot::Section(_) | Slot::Header(_) => HEADER_H,
            Slot::Row(_) => row_h,
            Slot::Waiting(_) => WAITING_H,
        }
    }
}

/// The list's entries for these rows (each with how old it is): each group, newest first,
/// under its heading, and two placeholders when more is coming.
pub(super) fn slots(rows: impl Iterator<Item = (usize, Age)>, more: bool) -> Vec<Slot> {
    let mut rows: Vec<_> = rows.collect();
    rows.sort_by_key(|(_, age)| age.rank());
    let mut slots = Vec::new();
    for (k, &(i, age)) in rows.iter().enumerate() {
        if k == 0 || rows[k - 1].1 != age {
            slots.push(Slot::Header(age));
        }
        slots.push(Slot::Row(i));
    }
    if more {
        slots.extend([Slot::Waiting(0), Slot::Waiting(1)]);
    }
    slots
}

/// An inbox's two sections with Starred first (Settings › Appearance), each under its
/// heading: the starred rows, newest first, then the rest in their groups (`slots`).
/// Nothing under a folded one's heading.
pub(super) fn sectioned(
    rows: impl Iterator<Item = (usize, bool, Age)>,
    folded: impl Fn(Section) -> bool,
    more: bool,
) -> Vec<Slot> {
    let (starred, rest): (Vec<_>, Vec<_>) = rows.partition(|&(_, starred, _)| starred);
    let mut out = vec![Slot::Section(Section::Starred)];
    if !folded(Section::Starred) {
        out.extend(starred.iter().map(|&(i, _, _)| Slot::Row(i)));
    }
    out.push(Slot::Section(Section::Rest));
    if !folded(Section::Rest) {
        out.extend(slots(rest.into_iter().map(|(i, _, age)| (i, age)), more));
    }
    out
}

/// The inbox's sections with Starred first: its starred threads, and everything else.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Section {
    Starred,
    Rest,
}

impl Section {
    pub(super) fn of(starred: bool) -> Self {
        if starred {
            Section::Starred
        } else {
            Section::Rest
        }
    }

    /// Its key among the folded (`Settings::collapsed`), as the sidebar's sections have.
    pub(super) fn fold_key(self) -> &'static str {
        match self {
            Section::Starred => "list:starred",
            Section::Rest => "list:rest",
        }
    }

    fn title(self) -> SharedString {
        match self {
            Section::Starred => t!("list-section-starred"),
            Section::Rest => t!("list-section-rest"),
        }
    }
}

/// The heading to pin at the top of the list scrolled `scroll` down, where it goes (above 0
/// once the next heading pushes it up), and how far the list has scrolled past its own
/// heading. None while its own heading is in place.
fn pinned_header(slots: &[Slot], scroll: f32, row_h: f32) -> Option<(Age, f32, f32)> {
    let mut top = 0.;
    let mut pinned = None;
    for slot in slots {
        // A section's heading pushes it up as the next group's does, and starts anew.
        let heading = match *slot {
            Slot::Header(age) => Some(Some(age)),
            Slot::Section(_) => Some(None),
            _ => None,
        };
        if let Some(age) = heading {
            if top > scroll {
                return pinned
                    .map(|(age, at)| (age, (top - scroll - HEADER_H).min(0.), scroll - at));
            }
            pinned = age.filter(|_| top < scroll).map(|age| (age, top));
        }
        top += slot.height(row_h) + SLOT_GAP;
    }
    pinned.map(|(age, at)| (age, 0., scroll - at))
}

/// Where entry `k` starts, from the top of the first.
pub(super) fn slot_top(slots: &[Slot], k: usize, row_h: f32) -> f32 {
    slots[..k].iter().map(|s| s.height(row_h) + SLOT_GAP).sum()
}

/// The entries that reach into `from..to` (from the top of the first), and the space above
/// and below them that stands in for the rest.
pub(super) fn window_of(
    slots: &[Slot],
    from: f32,
    to: f32,
    row_h: f32,
) -> (std::ops::Range<usize>, f32, f32) {
    let mut top = 0.;
    let mut start = slots.len();
    let mut end = slots.len();
    let mut above = 0.;
    for (k, slot) in slots.iter().enumerate() {
        let gap = if k == 0 { 0. } else { SLOT_GAP };
        let bottom = top + gap + slot.height(row_h);
        if start == slots.len() && bottom > from {
            start = k;
            above = top;
        }
        if top + gap >= to {
            end = k;
            break;
        }
        top = bottom;
    }
    let total = slot_top(slots, slots.len(), row_h) - if slots.is_empty() { 0. } else { SLOT_GAP };
    if start == slots.len() {
        return (start..start, total, 0.);
    }
    let end = end.max(start);
    let rendered_end = if end == 0 {
        0.
    } else {
        slot_top(slots, end, row_h) - SLOT_GAP
    };
    (start..end, above, (total - rendered_end).max(0.))
}

/// Whether a list scrolled `scroll` points down from its top is away from it (more than
/// within a pixel). At the top, rows that come in above simply show there.
pub(super) fn scrolled_down(scroll: f32) -> bool {
    scroll > 0.5
}

/// The entry to hold in place on screen while rows are put in above it: thread row
/// `selected`'s when it is in a view `height` tall scrolled to `scroll` (from the top of the
/// first entry), otherwise the first thread row in view. None at the top of the list: rows
/// that come in above show there.
pub(super) fn anchor_slot(
    slots: &[Slot],
    selected: usize,
    scroll: f32,
    height: f32,
    row_h: f32,
) -> Option<usize> {
    if !scrolled_down(scroll) {
        return None;
    }
    let mut first = None;
    let mut top = 0.;
    for (k, slot) in slots.iter().enumerate() {
        if top >= scroll + height {
            break;
        }
        let bottom = top + slot.height(row_h);
        if let Slot::Row(row) = *slot
            && bottom > scroll
        {
            if row == selected {
                return Some(k);
            }
            first.get_or_insert(k);
        }
        top = bottom + SLOT_GAP;
    }
    first
}

/// The scroll position that brings `top..bottom` into a view `height` tall, scrolled to
/// `scroll`: the least move, or none when it is in view already.
pub(super) fn reveal_scroll(top: f32, bottom: f32, scroll: f32, height: f32) -> Option<f32> {
    if top < scroll {
        Some(top)
    } else if bottom > scroll + height {
        Some(bottom - height)
    } else {
        None
    }
}

/// An id for a thread's row that stays with the thread when rows move, made without
/// building a string each frame.
pub(super) fn row_id(mail: &Mail, account: &str) -> usize {
    use std::hash::{Hash, Hasher};
    let mut hash = std::collections::hash_map::DefaultHasher::new();
    match &mail.id {
        Some(id) => id.hash(&mut hash),
        None => mail.subject.hash(&mut hash),
    }
    account.hash(&mut hash);
    hash.finish() as usize
}

/// A placeholder row while the next page loads.
fn waiting_row(t: &Theme, n: usize) -> AnyElement {
    let bar = |w: f32| div().h(dp(9.)).w(dp(w)).rounded_full().bg(t.hover);
    div()
        .flex()
        .flex_none()
        .h(dp(WAITING_H))
        .gap(dp(ROW_PAD))
        .px(dp(ROW_PAD))
        .py(dp(14.))
        .child(div().size(dp(28.)).flex_none().rounded_full().bg(t.hover))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(dp(8.))
                .pt(dp(3.))
                .child(bar(if n == 0 { 120. } else { 96. }))
                .child(bar(if n == 0 { 220. } else { 180. })),
        )
        .with_animation(
            ("more-loading", n),
            // A slow wave: 30 frames a second are enough (each draws the whole window).
            Animation::new(Duration::from_millis(1400))
                .repeat()
                .with_max_fps(30.),
            move |row, delta| {
                let wave = (std::f32::consts::TAU * (delta - n as f32 * 0.15)).cos();
                row.opacity(0.55 + 0.35 * wave)
            },
        )
        .into_any_element()
}

/// How far down Inbox Zero's horizon is.
pub(super) const HORIZON: f32 = 0.72;

/// The id of a row button's element (each row's own with its index).
fn row_button_id(button: RowButton) -> &'static str {
    match button {
        RowButton::Done => "quick-done",
        RowButton::Snooze => "quick-snooze",
        RowButton::Remind => "quick-remind",
        RowButton::Read => "quick-read",
        RowButton::Star => "quick-star",
        RowButton::Trash => "quick-trash",
        RowButton::Spam => "quick-spam",
    }
}

impl Nimbra {
    /// The buttons the row of `mail` (at `i`) shows under the pointer, as Settings ›
    /// Appearance chose them, each with its icon, tooltip and key: only those that apply
    /// to it where it is.
    fn row_buttons(
        &self,
        i: usize,
        mail: &Mail,
    ) -> Vec<(RowButton, &'static str, SharedString, SharedString)> {
        let base = self.mailbox.base();
        let key = crate::shortcuts::label;
        self.settings
            .row_buttons
            .iter()
            .filter_map(|&button| {
                let (icon, label, key) = match button {
                    RowButton::Done => {
                        if !self.can_mark_done(i) {
                            return None;
                        }
                        let label = if matches!(
                            base,
                            View::Done | View::Spam | View::Trash | View::Snoozed | View::Reminders
                        ) {
                            t!("list-move-to-inbox")
                        } else {
                            t!("list-mark-done")
                        };
                        ("done", label, key("mark-done"))
                    }
                    RowButton::Snooze => ("clock", t!("list-snooze"), key("snooze")),
                    RowButton::Remind => (
                        "bell",
                        t!("list-remind-if-no-reply"),
                        SharedString::default(),
                    ),
                    RowButton::Read if mail.unread => (
                        "mail-open",
                        t!("actions-menu-mark-read"),
                        key("mark-unread"),
                    ),
                    RowButton::Read => (
                        "mail-dot",
                        t!("actions-menu-mark-unread"),
                        key("mark-unread"),
                    ),
                    RowButton::Star if mail.starred => {
                        ("star-minus", t!("actions-menu-unstar"), key("toggle-star"))
                    }
                    RowButton::Star => ("star", t!("actions-menu-star"), key("toggle-star")),
                    RowButton::Trash if base == View::Trash => {
                        ("trash", t!("actions-menu-delete-forever"), key("trash"))
                    }
                    RowButton::Trash => ("trash", t!("actions-menu-move-to-trash"), key("trash")),
                    RowButton::Spam => {
                        if self.is_demo() || matches!(base, View::Spam | View::Trash) {
                            return None;
                        }
                        ("ban", t!("actions-menu-report-spam"), key("report-spam"))
                    }
                };
                Some((button, icon, label, key))
            })
            .collect()
    }

    /// A row button pressed: acts on that row alone, as its right-click menu does, without
    /// opening it. Snooze opens it, for its menu to say when.
    fn press_row_button(
        &mut self,
        i: usize,
        button: RowButton,
        at: gpui::Point<gpui::Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(mail) = self.mails.get(i) else {
            return;
        };
        let (unread, starred) = (mail.unread, mail.starred);
        let action = match button {
            RowButton::Done => RowAction::Done,
            RowButton::Read if unread => RowAction::MarkRead,
            RowButton::Read => RowAction::MarkUnread,
            RowButton::Star if starred => RowAction::Unstar,
            RowButton::Star => RowAction::Star,
            RowButton::Trash if self.mailbox.base() == View::Trash => RowAction::DeleteForever,
            RowButton::Trash => RowAction::Trash,
            RowButton::Spam => RowAction::ReportSpam,
            RowButton::Snooze => {
                self.selected = i;
                self.picked.clear();
                self.open_selected(cx);
                self.open_snooze(Some(at), window, cx);
                return;
            }
            RowButton::Remind => {
                self.selected = i;
                self.picked.clear();
                if let Some(choice) = Self::snooze_choices().into_iter().find(|c| c.no_reply) {
                    self.snooze(choice, cx);
                }
                return;
            }
        };
        self.row_action(i, action, cx);
    }
}

#[cfg(test)]
mod tests {

    #[test]
    fn a_narrow_window_drops_the_sidebar_then_the_split() {
        use super::Narrow;
        let all = Narrow::default();
        // As small as macOS and Windows let the window be: every pane stays.
        assert_eq!(Narrow::at(crate::ui::MIN_WINDOW.0, 0.), all);
        assert_eq!(Narrow::at(1480., 0.), all);
        let no_sidebar = Narrow {
            no_sidebar: true,
            no_split: false,
        };
        assert_eq!(Narrow::at(crate::ui::MIN_WINDOW.0 - 1., 0.), no_sidebar);
        // Just room for the list and a readable email.
        assert_eq!(
            Narrow::at(super::LIST_MIN + super::READER_MIN, 0.),
            no_sidebar
        );
        let neither = Narrow {
            no_sidebar: true,
            no_split: true,
        };
        assert_eq!(
            Narrow::at(super::LIST_MIN + super::READER_MIN - 1., 0.),
            neither
        );
        // The window in the report: a tile 560 points wide.
        assert_eq!(Narrow::at(560., 0.), neither);
    }

    #[test]
    fn a_sidebar_docked_in_a_narrow_window_takes_the_reading_panes_room() {
        use super::Narrow;
        // The window in the report: 766 points, the sidebar brought in with ←. The email
        // was left 230 points, a word to a line.
        let docked = Narrow::at(766., 240.);
        assert!(docked.no_sidebar && docked.no_split);
        // It goes again: the list and the email side by side.
        assert!(!Narrow::at(766., 0.).no_split);
        // At the smallest window macOS and Windows allow, the panes stay as they were.
        assert!(!Narrow::at(crate::ui::MIN_WINDOW.0, 240.).no_split);
    }

    #[test]
    fn the_paperclip_fits_the_narrowest_list_and_gives_way_below_it() {
        use crate::settings::TextSize::{Default, ExtraLarge, Large, Small};
        for size in [Small, Default, Large, ExtraLarge] {
            let char_w = super::RowText::of(size).char_w();
            // As `row` counts the line at the list's narrowest width.
            let line = ((super::LIST_MIN - 120.) / char_w).max(8.) as usize;
            let chars = super::files_beside_subject(Some(true), line, char_w)
                .unwrap_or_else(|| panic!("the paperclip at {size:?} on the narrowest list"));
            assert!(line - chars >= super::MIN_SUBJECT);
        }
        // No files, or not known: nothing.
        assert_eq!(super::files_beside_subject(None, 40, 7.4), None);
        assert_eq!(super::files_beside_subject(Some(false), 40, 7.4), None);
        // Too little line for the subject beside it: the paperclip goes.
        assert_eq!(super::files_beside_subject(Some(true), 12, 7.4), None);
        assert!(super::files_beside_subject(Some(true), 16, 7.4).is_some());
    }

    #[test]
    fn a_search_result_says_which_mailbox_it_is_in() {
        let of_filed = |labels: &[&str], filed| {
            mailbox_of(
                &labels.iter().map(|l| l.to_string()).collect::<Vec<_>>(),
                filed,
            )
            .map(|(_, name)| name.to_string())
        };
        let of = |labels: &[&str]| of_filed(labels, false);
        assert_eq!(
            of(&["INBOX", "SENT", "CATEGORY_PERSONAL"]).as_deref(),
            Some("Inbox")
        );
        assert_eq!(of(&["SENT"]).as_deref(), Some("Sent"));
        assert_eq!(of(&["DRAFT"]).as_deref(), Some("Drafts"));
        assert_eq!(of(&["TRASH", "INBOX"]).as_deref(), Some("Trash"));
        assert_eq!(of(&["SPAM"]).as_deref(), Some("Spam"));
        // Waiting in this app to be sent (the quick search finds those too).
        assert_eq!(of(&[SCHEDULED_LABEL]).as_deref(), Some("Scheduled"));
        // Archived: none of the mailboxes, only a label or a category.
        assert_eq!(
            of(&["Label_7", "CATEGORY_UPDATES"]).as_deref(),
            Some("Done")
        );
        assert_eq!(of(&[]).as_deref(), None);
        // Filed under a label or folder: that says where, not Done. Inbox still shows.
        assert_eq!(of_filed(&["Label_7"], true), None);
        assert_eq!(
            of_filed(&["INBOX", "Label_7"], true).as_deref(),
            Some("Inbox")
        );
    }
    use super::*;
    use chrono::{FixedOffset, TimeZone, Utc};

    fn sample() -> Vec<Slot> {
        // Rows 0..3 today, 3..50 last week, more to come.
        slots(
            (0..50).map(|i| (i, if i < 3 { Age::Today } else { Age::LastWeek })),
            true,
        )
    }

    #[test]
    fn slots_put_each_group_newest_first_under_its_heading_and_placeholders_last() {
        let s = sample();
        assert_eq!(s[0], Slot::Header(Age::Today));
        assert_eq!(s[1..4], [Slot::Row(0), Slot::Row(1), Slot::Row(2)]);
        assert_eq!(s[4], Slot::Header(Age::LastWeek));
        assert_eq!(s[s.len() - 2..], [Slot::Waiting(0), Slot::Waiting(1)]);
        // Only groups with rows get a heading, in order whatever order the rows came in.
        let ages = [Age::Year(2025), Age::Month(10), Age::Year(2025), Age::Today];
        assert_eq!(
            slots(ages.into_iter().enumerate(), false),
            [
                Slot::Header(Age::Today),
                Slot::Row(3),
                Slot::Header(Age::Month(10)),
                Slot::Row(1),
                Slot::Header(Age::Year(2025)),
                Slot::Row(0),
                Slot::Row(2),
            ]
        );
        assert!(slots(std::iter::empty(), false).is_empty());
    }

    #[test]
    fn the_group_scrolled_past_is_pinned_until_the_next_heading_pushes_it_up() {
        let s = sample();
        let step = |slot: Slot| slot.height(ROW_H) + SLOT_GAP;
        // At the top, the first heading is in its own place.
        assert_eq!(pinned_header(&s, 0., ROW_H), None);
        assert_eq!(pinned_header(&s, 10., ROW_H), Some((Age::Today, 0., 10.)));
        // The next heading comes up under it and pushes it out.
        let next = slot_top(&s, 4, ROW_H);
        assert_eq!(
            pinned_header(&s, next - HEADER_H / 2., ROW_H),
            Some((Age::Today, -HEADER_H / 2., next - HEADER_H / 2.))
        );
        assert_eq!(pinned_header(&s, next, ROW_H), None);
        assert_eq!(
            pinned_header(&s, next + step(s[4]), ROW_H),
            Some((Age::LastWeek, 0., step(s[4])))
        );
    }

    #[test]
    fn starred_first_puts_the_starred_above_the_rest_and_folds_either_away() {
        let rows = [
            (0, false, Age::Today),
            (1, true, Age::Today),
            (2, false, Age::LastWeek),
            (3, true, Age::Year(2025)),
        ];
        // Starred rows without groups, newest first; the rest in theirs, then what is coming.
        assert_eq!(
            sectioned(rows.into_iter(), |_| false, true),
            vec![
                Slot::Section(Section::Starred),
                Slot::Row(1),
                Slot::Row(3),
                Slot::Section(Section::Rest),
                Slot::Header(Age::Today),
                Slot::Row(0),
                Slot::Header(Age::LastWeek),
                Slot::Row(2),
                Slot::Waiting(0),
                Slot::Waiting(1),
            ]
        );
        // Folded, a section keeps its heading only.
        assert_eq!(
            sectioned(rows.into_iter(), |s| s == Section::Rest, true),
            vec![
                Slot::Section(Section::Starred),
                Slot::Row(1),
                Slot::Row(3),
                Slot::Section(Section::Rest),
            ]
        );
        assert_eq!(
            sectioned(rows.into_iter(), |s| s == Section::Starred, false)[..2],
            [
                Slot::Section(Section::Starred),
                Slot::Section(Section::Rest)
            ]
        );
    }

    #[test]
    fn a_sections_heading_pushes_the_pinned_group_up_and_none_is_pinned_over_starred() {
        let s = sectioned(
            (0..20).map(|i| (i, i < 10, if i < 15 { Age::Today } else { Age::LastWeek })),
            |_| false,
            false,
        );
        let step = |slot: Slot| slot.height(ROW_H) + SLOT_GAP;
        // Over the starred rows nothing is pinned.
        assert_eq!(pinned_header(&s, 5. * ROW_H, ROW_H), None);
        // Past Everything else's first group heading, it is pinned.
        let today = slot_top(&s, 12, ROW_H);
        let past = today + step(s[12]) + 10.;
        assert_eq!(
            pinned_header(&s, past, ROW_H).map(|(age, top, _)| (age, top)),
            Some((Age::Today, 0.))
        );
    }

    #[test]
    fn the_anchor_is_the_open_thread_in_view_or_else_the_first_thread_in_view() {
        let s = sample();
        let view = 3. * ROW_H;
        // Scrolled a little: Today's heading, then rows 0, 1, 2 in view.
        assert_eq!(anchor_slot(&s, 1, 2., view, ROW_H), Some(2));
        // The open thread scrolled out of view: the first thread in view.
        let below = slot_top(&s, 10, ROW_H) + 1.;
        assert_eq!(anchor_slot(&s, 1, below, view, ROW_H), Some(10));
        // Half a row of the first in view still counts as in view.
        assert_eq!(
            anchor_slot(&s, 0, slot_top(&s, 1, ROW_H) + ROW_H / 2., view, ROW_H),
            Some(1)
        );
        assert_eq!(anchor_slot(&[], 0, 0., view, ROW_H), None);
    }

    #[test]
    fn at_the_top_nothing_is_held_so_rows_that_come_in_above_show_there() {
        let s = sample();
        let view = 3. * ROW_H;
        for top in [0., 0.4, -20.] {
            assert!(!scrolled_down(top));
            assert_eq!(anchor_slot(&s, 1, top, view, ROW_H), None);
        }
        assert!(scrolled_down(1.));
        assert_eq!(anchor_slot(&s, 1, 1., view, ROW_H), Some(2));
    }

    #[test]
    fn holding_the_anchor_keeps_it_where_it_was_on_screen_when_rows_come_in_above() {
        // Rows 0..5, all earlier; row 3 is open and in view.
        let before = slots((0..5).map(|i| (i, Age::LastWeek)), false);
        let at = before.iter().position(|s| *s == Slot::Row(3)).unwrap();
        let scroll = slot_top(&before, at, ROW_H) - 50.;
        let k = anchor_slot(&before, 3, scroll, 400., ROW_H).unwrap();
        assert_eq!(before[k], Slot::Row(3));
        // Two late rows come in above it, one today: it is row 5 now, under a new heading.
        let after = slots(
            (0..7).map(|i| (i, if i == 0 { Age::Today } else { Age::LastWeek })),
            false,
        );
        let now = after.iter().position(|s| *s == Slot::Row(5)).unwrap();
        let held = scroll + slot_top(&after, now, ROW_H) - slot_top(&before, k, ROW_H);
        assert!((slot_top(&after, now, ROW_H) - held - 50.).abs() < 0.01);
    }

    #[test]
    fn the_window_and_its_spacers_add_up_to_the_whole_list_wherever_it_is_scrolled() {
        let s = sample();
        let total = slot_top(&s, s.len(), ROW_H) - SLOT_GAP;
        for from in [-500., 0., 33., 700., 2000., total - 100., total + 300.] {
            let to = from + 900.;
            let (range, above, below) = window_of(&s, from, to, ROW_H);
            let drawn: f32 = s[range.clone()]
                .iter()
                .map(|x| x.height(ROW_H))
                .sum::<f32>()
                + SLOT_GAP * range.len().saturating_sub(1) as f32
                + if range.start > 0 && !range.is_empty() {
                    SLOT_GAP
                } else {
                    0.
                };
            assert!(
                (above + drawn + below - total).abs() < 0.01,
                "{from}: {range:?}"
            );
            // Every entry that reaches into the band is drawn.
            for k in 0..s.len() {
                let top = slot_top(&s, k, ROW_H);
                let bottom = top + s[k].height(ROW_H);
                if bottom > from && top < to {
                    assert!(range.contains(&k), "{from}: {k} missing from {range:?}");
                }
            }
        }
    }

    #[test]
    fn rows_grow_with_the_mail_text_size_and_default_is_row_h() {
        use crate::settings::TextSize;
        assert_eq!(RowText::of(TextSize::Default).height(), ROW_H);
        // The subject and the start of the email on lines of their own: one line more.
        let own = RowText::of(TextSize::Default).with_own_lines(true);
        assert_eq!(own.height(), ROW_H + LINE_GAP + own.second);
        let sizes = [
            TextSize::Small,
            TextSize::Default,
            TextSize::Large,
            TextSize::ExtraLarge,
        ]
        .map(RowText::of);
        for pair in sizes.windows(2) {
            assert!(pair[0].height() < pair[1].height());
            assert!(pair[0].char_w() < pair[1].char_w());
            // Each line is tall enough for its text.
            assert!(pair[1].first >= pair[1].line && pair[1].second >= pair[1].line);
        }
    }

    #[test]
    fn rows_stay_stacked_beside_the_reading_pane_and_take_one_line_across_the_window() {
        let text = RowText::of(crate::settings::TextSize::Default).with_own_lines(true);
        for density in [Density::Comfortable, Density::Compact] {
            let beside = text.with_density(density, false);
            assert!(!beside.one_line && beside.own_lines);
            assert!(beside.height() < text.height());
            let wide = text.with_density(density, true);
            assert!(wide.one_line && !wide.own_lines);
            assert!(wide.height() < beside.height());
        }
        assert_eq!(text.with_density(Density::Default, true), text);
    }

    #[test]
    fn the_window_holds_with_taller_rows() {
        let s = sample();
        let row_h = RowText::of(crate::settings::TextSize::ExtraLarge).height();
        let total = slot_top(&s, s.len(), row_h) - SLOT_GAP;
        let (range, above, below) = window_of(&s, 500., 1400., row_h);
        let drawn: f32 = s[range.clone()]
            .iter()
            .map(|x| x.height(row_h))
            .sum::<f32>()
            + SLOT_GAP * range.len().saturating_sub(1) as f32
            + if range.start > 0 { SLOT_GAP } else { 0. };
        assert!((above + drawn + below - total).abs() < 0.01);
    }

    #[test]
    fn revealing_moves_the_least_or_not_at_all() {
        assert_eq!(reveal_scroll(100., 167., 0., 800.), None);
        assert_eq!(reveal_scroll(900., 967., 0., 800.), Some(167.));
        assert_eq!(reveal_scroll(50., 117., 400., 800.), Some(50.));
    }

    #[test]
    fn the_day_ends_at_the_next_midnight_in_its_own_zone() {
        let late = Utc.with_ymd_and_hms(2026, 11, 26, 23, 59, 30).unwrap();
        assert_eq!((next_day_start(&late) - late).num_seconds(), 30);
        let midnight = Utc.with_ymd_and_hms(2026, 11, 27, 0, 0, 0).unwrap();
        assert_eq!((next_day_start(&midnight) - midnight).num_hours(), 24);
        let zone = FixedOffset::east_opt(9 * 3600).unwrap();
        let tokyo = zone.with_ymd_and_hms(2026, 12, 31, 18, 0, 0).unwrap();
        assert_eq!(
            next_day_start(&tokyo),
            zone.with_ymd_and_hms(2027, 1, 1, 0, 0, 0).unwrap()
        );
    }

    #[test]
    fn inbox_and_split_tabs_empty_to_inbox_zero() {
        let tabs = [
            View::Inbox,
            View::Primary,
            View::Updates,
            View::Promotions,
            View::Social,
        ];
        for view in tabs {
            assert!(shows_zero(view, false, true, false, false), "{view:?}");
            // Read mail filtered away by Unread is still there.
            assert!(!shows_zero(view, false, false, false, false), "{view:?}");
            // A page of it not checked yet.
            assert!(!shows_zero(view, false, true, true, false), "{view:?}");
        }
    }

    #[test]
    fn other_mailboxes_say_nothing_in() {
        let others = [
            View::Drafts,
            View::Sent,
            View::Snoozed,
            View::Reminders,
            View::Starred,
            View::Done,
            View::Label(0),
            View::Search,
            View::Trash,
            View::every(View::Drafts),
            View::every(View::Primary),
        ];
        for view in others {
            assert!(!shows_zero(view, false, true, false, true), "{view:?}");
            assert!(!shows_zero(view, true, true, false, true), "{view:?}");
        }
    }

    #[test]
    fn all_inboxes_is_zero_only_when_listed_whole() {
        assert!(shows_zero(View::ALL_INBOXES, false, true, false, true));
        assert!(!shows_zero(View::ALL_INBOXES, false, true, false, false));
        assert!(!shows_zero(View::ALL_INBOXES, false, false, false, true));
    }
}
