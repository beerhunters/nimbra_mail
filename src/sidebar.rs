//! The sidebar: accounts, mailboxes and labels, the window controls above it, folding its
//! sections, and showing, hiding and floating it.

use super::drag_threads::{self, DraggedThreads};
use super::*;

impl Nimbra {
    /// The sidebar's width now (dragged, kept in the settings).
    pub(super) fn side_w(&self) -> f32 {
        self.settings.sidebar_width.clamp(SIDEBAR_MIN, SIDEBAR_MAX)
    }

    fn section_open(&self, key: &str) -> bool {
        !self.settings.collapsed.iter().any(|k| k == key)
    }

    /// A sidebar row inside a section that can fold: shown, hidden, or (while the section
    /// folds or unfolds) growing or shrinking to and from nothing as it fades. The open
    /// mailbox always stays.
    fn fold_row(
        &self,
        key: &'static str,
        keep: bool,
        id: usize,
        row: AnyElement,
    ) -> Option<AnyElement> {
        let open = self.section_open(key);
        let moving = self.fold_moving(key);
        if keep || (open && moving.is_none()) {
            return Some(row);
        }
        Some(folding_row(
            row,
            ("fold-row", moving? * 1000 + id),
            open,
            NAV_ROW,
        ))
    }

    /// The fold's number while the section `key` folds or unfolds right now.
    pub(super) fn fold_moving(&self, key: &str) -> Option<usize> {
        self.folding
            .get(key)
            .filter(|(at, _)| at.elapsed() < FOLD)
            .map(|(_, n)| *n)
    }

    /// Folds the section `key` away, or back (remembered in the settings), its rows
    /// shrinking or growing as they fade (`folding_row`).
    pub(super) fn toggle_fold(&mut self, key: &'static str, cx: &mut Context<Self>) {
        if self.section_open(key) {
            self.settings.collapsed.push(key.to_string());
        } else {
            self.settings.collapsed.retain(|k| k != key);
        }
        self.fold_gen += 1;
        self.save_settings(cx);
        if crate::system::reduces_motion() {
            cx.notify();
            return;
        }
        self.folding
            .insert(key, (std::time::Instant::now(), self.fold_gen));
        // Once folded, the rows leave the layout.
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(FOLD + Duration::from_millis(20))
                .await;
            this.update(cx, |this, cx| {
                this.folding.retain(|_, (at, _)| at.elapsed() < FOLD);
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// Folds the labels under a label away, or back (remembered in the settings), as a
    /// section folds.
    fn toggle_label_fold(&mut self, key: &str, cx: &mut Context<Self>) {
        if self.settings.collapsed.iter().any(|k| k == key) {
            self.settings.collapsed.retain(|k| k != key);
        } else {
            self.settings.collapsed.push(key.to_string());
        }
        self.fold_gen += 1;
        self.save_settings(cx);
        if !crate::system::reduces_motion() {
            self.label_folding
                .insert(key.to_string(), (std::time::Instant::now(), self.fold_gen));
            // Once folded, the rows leave the layout.
            cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(FOLD + Duration::from_millis(20))
                    .await;
                this.update(cx, |this, cx| {
                    this.label_folding.retain(|_, (at, _)| at.elapsed() < FOLD);
                    cx.notify();
                })
                .ok();
            })
            .detach();
        }
        cx.notify();
    }

    /// A label's row under a label folding or unfolding right now: growing (`true`) or
    /// shrinking, and the fold's number. Shrinking only when that fold alone hides it, as
    /// one under another folded label was hidden already.
    fn label_moving(&self, row: &keyboard::LabelRow) -> Option<(bool, usize)> {
        let moving = |key: &str| {
            self.label_folding
                .get(key)
                .filter(|(at, _)| at.elapsed() < FOLD)
                .map(|(_, n)| *n)
        };
        if row.kept {
            return None;
        }
        match row.hidden_by.as_slice() {
            [] => row
                .label
                .above
                .iter()
                .find_map(|key| moving(key))
                .map(|n| (true, n)),
            [key] => moving(key).map(|n| (false, n)),
            _ => None,
        }
    }

    /// A sidebar section title that folds its section away and back (remembered).
    fn section_toggle(
        &self,
        t: &Theme,
        key: &'static str,
        label: SharedString,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let open = self.section_open(key);
        let bright = t.text2;
        div()
            .id(("section", view_key_for_section(key)))
            .group("section")
            .flex()
            .items_center()
            .gap(dp(4.))
            .pl(dp(10.))
            .pt(dp(18.))
            .pb(dp(8.))
            .cursor_pointer()
            .child(overline(label, t.text3).group_hover("section", move |s| s.text_color(bright)))
            .child(fold_chevron(
                icon("down", 11., t.text3).group_hover("section", move |s| s.text_color(bright)),
                open,
                self.fold_moving(key).map(|n| ("section-arrow", n)),
            ))
            .on_click(cx.listener(move |this, _, _, cx| this.toggle_fold(key, cx)))
    }

    /// The sidebar's count of every account's `view`: each account's count of it summed,
    /// the one shown's from `counts` and the others' from the last listing of every
    /// account's mailboxes (their inboxes from `account_unread`, kept up all the time).
    pub(super) fn every_count(&self, view: View) -> Option<String> {
        self.every_sum(view)
            .map(|(sum, _)| sum)
            .filter(|sum| *sum > 0)
            .map(|sum| sum.to_string())
    }

    /// `every_count` as a number, with whether it counts every thread (Drafts) rather than
    /// the unread. None for a mailbox with no count.
    pub(super) fn every_sum(&self, view: View) -> Option<(u32, bool)> {
        let (id, total) = nimbra_core::listing::count_of(view, None)?;
        let of = |counts: Option<&HashMap<String, (u32, u32)>>| {
            counts
                .and_then(|counts| counts.get(&id))
                .map_or(0, |(unread, all)| if total { *all } else { *unread })
        };
        let sum: u32 = self
            .settings
            .accounts
            .iter()
            .filter(|a| nimbra_core::listing::takes_part(view, a.kind() != AccountKind::Gmail))
            .map(|a| match (a.id == self.account_id, id == "INBOX") {
                (true, true) => self.inbox_unread(),
                (true, false) => of(Some(&self.counts)),
                (false, true) => self.account_unread.get(&a.id).copied().unwrap_or(0),
                (false, false) => of(self.account_counts.get(&a.id)),
            })
            .sum();
        Some((sum, total))
    }

    /// Under All inboxes, or another of every account's mailboxes: the sidebar lists every
    /// account's mailboxes.
    pub(super) fn every_mode(&self) -> bool {
        !self.is_demo() && self.settings.accounts.len() >= 2 && self.mailbox.is_every()
    }

    /// The sidebar's labels are folders: the shown account's, or under All inboxes every
    /// account's (not when any has labels). Sample data has labels.
    pub(super) fn shows_folders(&self) -> bool {
        if self.every_mode() {
            self.settings
                .accounts
                .iter()
                .all(|a| self.has_folders(&a.id))
        } else {
            !self.is_demo() && self.has_folders(&self.account_id)
        }
    }

    /// What the sidebar shows now, for the keyboard.
    pub(super) fn sidebar_now(&self) -> keyboard::Sidebar<'_> {
        let every = self.every_mode();
        keyboard::Sidebar {
            accounts: self
                .settings
                .accounts
                .iter()
                .map(|a| a.id.clone())
                .collect(),
            shown: &self.account_id,
            mailbox: self.mailbox,
            every,
            folders: if every {
                self.settings
                    .accounts
                    .iter()
                    .all(|a| a.kind() != AccountKind::Gmail)
            } else {
                self.own_servers()
            },
            demo: self.is_demo(),
            labels: if every {
                self.every_labels.len()
            } else {
                self.labels.len()
            },
            label_ids: if every {
                self.every_labels
                    .iter()
                    .map(|l| l.name.to_lowercase())
                    .collect()
            } else {
                self.labels.iter().map(|l| l.id.clone()).collect()
            },
            label_names: if every {
                self.every_labels.iter().map(|l| l.name.clone()).collect()
            } else {
                self.labels.iter().map(|l| l.name.clone()).collect()
            },
            collapsed: &self.settings.collapsed,
            order: &self.settings.sidebar_order,
            hidden: &self.settings.sidebar_hidden,
            revealing: &self.revealing,
            scheduled: self.waiting_count() > 0,
        }
    }

    /// A mailbox dragged onto another in the same section takes its place; the section's
    /// whole order is kept, so it stays put when mailboxes come and go.
    pub(super) fn move_in_sidebar(
        &mut self,
        section: &'static str,
        dragged: View,
        onto: View,
        cx: &mut Context<Self>,
    ) {
        if dragged == onto {
            return;
        }
        let bar = self.sidebar_now();
        let key = bar.order_key(section);
        // Every mailbox of the section, hidden ones too, so their places are kept.
        let revealing: Vec<&'static str> = vec![section];
        let mut views = keyboard::Sidebar {
            revealing: &revealing,
            ..bar
        }
        .section(section);
        let name = |view: View| match (view.is_every(), view.base()) {
            (true, View::Label(index)) => {
                self.every_labels.get(index).map(|l| l.name.to_lowercase())
            }
            (false, View::Label(index)) => self.labels.get(index).map(|l| l.id.clone()),
            (_, view) => keyboard::view_name(view).map(str::to_string),
        };
        let (Some(from), Some(to)) = (
            views.iter().position(|v| *v == dragged),
            views.iter().position(|v| *v == onto),
        ) else {
            return;
        };
        let view = views.remove(from);
        views.insert(to, view);
        let order: Vec<String> = views.into_iter().filter_map(name).collect();
        self.settings.sidebar_order.insert(key, order);
        self.save_settings(cx);
        cx.notify();
    }

    /// Hides a mailbox from the sidebar, or shows it again.
    pub(super) fn set_hidden(&mut self, view: View, hidden: bool, cx: &mut Context<Self>) {
        self.mark_hidden(view, hidden);
        self.save_settings(cx);
        cx.notify();
    }

    /// `set_hidden` without saving (Settings saves once it is done). The inbox only while
    /// it can be (`keyboard::Sidebar::can_hide`).
    pub(super) fn mark_hidden(&mut self, view: View, hidden: bool) {
        // Every account's is hidden with each account's own.
        let view = view.base();
        if !self.sidebar_now().can_hide(view) {
            return;
        }
        let Some(name) = keyboard::view_name(view) else {
            return;
        };
        self.settings.sidebar_hidden.retain(|h| h != name);
        if hidden {
            self.settings.sidebar_hidden.push(name.to_string());
        }
    }

    /// Shows every hidden mailbox of a section again (a right-click on its "4 hidden").
    pub(super) fn show_hidden_in(&mut self, section: &'static str, cx: &mut Context<Self>) {
        for view in self.sidebar_now().hidden_views(section) {
            self.mark_hidden(view, false);
        }
        self.revealing.retain(|s| *s != section);
        self.save_settings(cx);
        cx.notify();
    }

    /// The desktop's own sidebar preferences, changed: saved, and drawn.
    pub(super) fn set_sidebar_prefs(
        &mut self,
        prefs: crate::sidebar_prefs::SidebarPrefs,
        cx: &mut Context<Self>,
    ) {
        self.sidebar_prefs = prefs;
        crate::sidebar_prefs::save(prefs);
        cx.notify();
    }

    /// Puts a section back in its default order (and shows what it hid).
    pub(super) fn reset_sidebar_section(&mut self, section: &'static str, cx: &mut Context<Self>) {
        let bar = self.sidebar_now();
        let key = bar.order_key(section);
        let all: Vec<&'static str> = {
            let revealing = vec![section];
            keyboard::Sidebar {
                revealing: &revealing,
                ..bar
            }
            .section(section)
            .into_iter()
            .filter_map(keyboard::view_name)
            .collect()
        };
        self.settings.sidebar_order.remove(&key);
        self.settings
            .sidebar_hidden
            .retain(|h| !all.contains(&h.as_str()));
        self.revealing.retain(|s| *s != section);
        self.save_settings(cx);
        cx.notify();
    }

    /// ←: the keys go to the sidebar, its cursor on what is open. A hidden sidebar (or
    /// full view) comes in for as long as the keys are there.
    pub(super) fn focus_sidebar(&mut self, cx: &mut Context<Self>) {
        if self.pane == Pane::Sidebar
            || self.window_covered()
            || matches!(self.status, Status::SignedOut | Status::SigningIn)
        {
            return;
        }
        if self.focus_restore.is_some() {
            self.toggle_full_view(cx);
        }
        if !self.sidebar_open {
            self.slide_sidebar(cx);
            self.sidebar_for_keys = true;
        }
        let sidebar = self.sidebar_now();
        let here = sidebar.here();
        self.sidebar_cursor = sidebar.rows().iter().position(|r| *r == here).unwrap_or(0);
        self.pane = Pane::Sidebar;
        self.reveal_cursor.set(true);
        cx.notify();
    }

    /// The keys back on the list; a sidebar that came in for them goes again.
    pub(super) fn leave_sidebar(&mut self, cx: &mut Context<Self>) {
        if self.pane != Pane::Sidebar {
            return;
        }
        self.pane = Pane::List;
        if std::mem::take(&mut self.sidebar_for_keys) && self.sidebar_open {
            self.slide_sidebar(cx);
        }
        cx.notify();
    }

    /// → or Return in the sidebar: what the row under the cursor stands for, as a click.
    pub(super) fn open_sidebar_row(&mut self, cx: &mut Context<Self>) {
        let rows = self.sidebar_now().rows();
        let Some(row) = rows.get(self.sidebar_cursor.min(rows.len().saturating_sub(1))) else {
            return;
        };
        let row = row.clone();
        self.leave_sidebar(cx);
        self.go_to_row(row, cx);
    }

    pub(super) fn go_to_row(&mut self, row: SidebarRow, cx: &mut Context<Self>) {
        match row {
            SidebarRow::Search => self.focus_search(cx),
            SidebarRow::AllInboxes => self.select_mailbox(View::ALL_INBOXES, cx),
            SidebarRow::Mailbox(view) => self.select_mailbox(view, cx),
            SidebarRow::Account(id) if id == self.account_id => {
                self.select_mailbox(View::Inbox, cx)
            }
            SidebarRow::Account(id) => self.switch_account(id, cx),
            SidebarRow::Settings => self.open_shown_account_settings(cx),
        }
    }

    /// ⌘B, the toggle and the menu: the choice is kept for the next launch. Full view hides
    /// the sidebar only for as long as it lasts, so it calls `slide_sidebar` instead.
    pub(super) fn toggle_sidebar(&mut self, cx: &mut Context<Self>) {
        self.slide_sidebar(cx);
        self.sidebar_for_keys = false;
        self.sidebar_narrowed = false;
        if !self.sidebar_open {
            self.pane = Pane::List;
        }
        self.settings.sidebar_auto_hide = !self.sidebar_open;
        self.save_settings(cx);
    }

    pub(super) fn slide_sidebar(&mut self, cx: &mut Context<Self>) {
        // Opened while it floats: it docks from where it is. Shut: away until the edge is
        // reached again, though the pointer is still on it.
        self.docked_from = self
            .sidebar_place(0.)
            .filter(|place| !self.sidebar_open && place.inset > 0.)
            .map(|place| place.x);
        self.peek.reset();
        self.sidebar_open = !self.sidebar_open;
        self.sidebar_toggled = (!crate::system::reduces_motion()).then(std::time::Instant::now);
        if self.sidebar_open {
            self.focus_restore = None;
        }
        cx.notify();
    }

    pub(super) fn sidebar_sliding(&self) -> bool {
        self.sidebar_toggled
            .is_some_and(|at| at.elapsed().as_secs_f32() < PANEL_SLIDE_SECONDS)
    }

    /// Where the sidebar is drawn `ahead` seconds from now: docked, sliding, floating over
    /// the content, or (`None`) nowhere.
    pub(super) fn sidebar_place(&self, ahead: f32) -> Option<SidebarPlace> {
        let sliding = self.sidebar_sliding();
        if self.sidebar_open || sliding {
            if sliding
                && self.sidebar_open
                && let (Some(from), Some(at)) = (self.docked_from, self.sidebar_toggled)
            {
                let left =
                    1. - panel_ease((at.elapsed().as_secs_f32() + ahead) / PANEL_SLIDE_SECONDS);
                return Some(SidebarPlace {
                    x: from * left,
                    inset: FLOAT_INSET * left,
                });
            }
            let width = self.sidebar_width(ahead);
            return (width > 0.).then_some(SidebarPlace {
                x: width - self.side_w(),
                inset: 0.,
            });
        }
        let shown = self.peek.progress(ahead);
        (shown > 0.).then_some(SidebarPlace {
            x: FLOAT_INSET - (self.side_w() + 2. * FLOAT_INSET) * (1. - shown),
            inset: FLOAT_INSET,
        })
    }

    /// The room the panes leave for the sidebar, following its slide.
    pub(super) fn sidebar_width(&self, ahead: f32) -> f32 {
        let to = if self.sidebar_open { 1. } else { 0. };
        match self
            .sidebar_toggled
            .map(|at| at.elapsed().as_secs_f32() + ahead)
        {
            Some(elapsed) if elapsed < PANEL_SLIDE_SECONDS => {
                let from = 1. - to;
                self.side_w() * (from + (to - from) * panel_ease(elapsed / PANEL_SLIDE_SECONDS))
            }
            _ => self.side_w() * to,
        }
    }

    /// Something is drawn over the whole window, so the hidden sidebar stays away.
    pub(super) fn window_covered(&self) -> bool {
        self.palette
            || self.finder_open
            || self.new_label.is_some()
            || self.account_sheet_over_main()
            || self.confirm.is_some()
            || (self.compose.is_some() && self.compose_host.is_none())
    }

    /// While the sidebar is hidden, follows the pointer to bring it in and send it away.
    pub(super) fn watch_edge(&mut self, window: &Window, cx: &mut Context<Self>) {
        if self.sidebar_open || self.watching_edge {
            return;
        }
        self.watching_edge = true;
        cx.spawn_in(window, async move |this, cx| {
            let mut wait = Duration::from_millis(16);
            loop {
                cx.background_executor().timer(wait).await;
                // Through this window, never `this.update_in`: that hands over the window that
                // last drew with this view, which is Settings while it is open (it reads the
                // app as it draws), and the pointer would be followed there instead.
                let Ok(Ok(next)) = cx
                    .update(|window, cx| this.update(cx, |this, cx| this.look_at_edge(window, cx)))
                else {
                    break;
                };
                match next {
                    Some(next) => wait = next,
                    None => break,
                }
            }
        })
        .detach();
    }

    /// One look at the pointer. Returns when to take the next, or `None` when done.
    fn look_at_edge(&mut self, window: &Window, cx: &mut Context<Self>) -> Option<Duration> {
        if self.sidebar_open {
            self.watching_edge = false;
            return None;
        }
        // An open menu is a window of its own, which takes the focus from this one.
        // So does dragging its edge: the pointer is past it while it widens.
        let hold = self.menu_open() || self.sidebar_grab.is_some();
        let right = FLOAT_INSET + self.side_w();
        let pointer = if self.sidebar_sliding() || self.window_covered() {
            None
        } else {
            crate::autohide::pointer(window, right)
        };
        if self
            .peek
            .look(pointer, right, hold && !self.window_covered())
        {
            if crate::system::reduces_motion() {
                self.peek.settle();
            }
            cx.notify();
        }
        // Nothing can happen while inactive except becoming active: look less often.
        Some(if window.is_window_active() {
            Duration::from_secs_f32(self.peek.next_look(pointer) / 1000.)
        } else {
            Duration::from_millis(250)
        })
    }

    /// Sidebar toggle, back and forward, sitting beside the traffic lights on a Mac and at
    /// the sidebar's left elsewhere (reload is at the sidebar's other end,
    /// `reload_control`). Drawn above the panes.
    pub(super) fn window_controls(
        &self,
        t: &Theme,
        x: f32,
        inset: f32,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let hover = t.hover;
        let control = |name: &str, enabled: bool| {
            div()
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(dp(28.))
                .rounded(dp(7.))
                .when(enabled, |d| d.cursor_pointer().hover(move |s| s.bg(hover)))
                .child(icon(name, 17., if enabled { t.text2 } else { t.faint }))
        };
        div()
            .absolute()
            // On a Mac, beside the traffic lights, which keep their size and place whatever
            // the zoom: centred on their line (y = 25) and clear of them (84 from the
            // sidebar's edge). Elsewhere the window has no traffic lights: they start where
            // the sidebar's content does, 12 in, as reload ends 12 in on the other side.
            .top(dp(controls_top(inset)))
            .left(dp(x + if cfg!(target_os = "macos") {
                84. / crate::ui::zoom()
            } else {
                12.
            }))
            .flex()
            .items_center()
            .gap(dp(4.))
            .child(
                control("sidebar", true)
                    .id("toggle-sidebar")
                    .press(t)
                    // Highlighted while the sidebar is hidden, like the list button.
                    .when(!self.sidebar_open, |d| d.bg(t.selected))
                    .tooltip(tip(
                        t.dark,
                        t!("sidebar-toggle"),
                        crate::shortcuts::label("toggle-sidebar"),
                    ))
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_sidebar(cx))),
            )
            .child(div().w(dp(6.)))
            .child(
                control("back", self.can_go_back())
                    .id("go-back")
                    .press(t)
                    .tooltip(tip(
                        t.dark,
                        t!("sidebar-back"),
                        crate::shortcuts::label("back"),
                    ))
                    .on_click(cx.listener(|this, _, _, cx| this.go_back(cx))),
            )
            .child(
                control("next", self.can_go_forward())
                    .id("go-forward")
                    .press(t)
                    .tooltip(tip(
                        t.dark,
                        t!("sidebar-forward"),
                        crate::shortcuts::label("forward"),
                    ))
                    .on_click(cx.listener(|this, _, _, cx| this.go_forward(cx))),
            )
    }

    /// Check for mail, in the top bar's row but on its own: its right edge is the search
    /// field's, so it moves with the sidebar (`x` is the sidebar's left edge).
    pub(super) fn reload_control(
        &self,
        t: &Theme,
        x: f32,
        inset: f32,
        list_shown: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let hover = t.hover;
        div()
            .absolute()
            .top(dp(controls_top(inset)))
            // The sidebar's content is 12 in from its right border (1).
            .left(dp(x + self.side_w() - 1. - 12. - 28.))
            .child(
                div()
                    .id("reload")
                    .tooltip(tip(
                        t.dark,
                        if self.offline {
                            self.offline_label().into()
                        } else {
                            t!("sidebar-check-mail")
                        },
                        crate::shortcuts::label("reload"),
                    ))
                    .relative()
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .size(dp(28.))
                    .rounded(dp(7.))
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover))
                    .on_click(cx.listener(|this, _, _, cx| this.reload(cx)))
                    .child(if self.shows_checking() {
                        // Keeps turning for as long as a mailbox request is in flight.
                        crate::ui::spinning(
                            icon("reload", 17., t.violet),
                            Duration::from_millis(900),
                        )
                        .into_any_element()
                    } else if self.reload_gen == 0 {
                        icon("reload", 17., t.text2).into_any_element()
                    } else {
                        // One full turn each time mail is checked.
                        icon("reload", 17., t.text2)
                            .with_animation(
                                ("reload-spin", self.reload_gen),
                                Animation::new(Duration::from_millis(700))
                                    .with_easing(ease_out_quint()),
                                |svg, delta| {
                                    svg.with_transformation(Transformation::rotate(percentage(
                                        delta,
                                    )))
                                },
                            )
                            .into_any_element()
                    })
                    // The list's header has the Offline pill; without a list, a dot here.
                    .when(self.offline && !list_shown, |d| {
                        d.child(
                            div()
                                .absolute()
                                .top(dp(3.))
                                .right(dp(3.))
                                .size(dp(6.))
                                .rounded_full()
                                .bg(t.amber),
                        )
                    }),
            )
    }

    /// "Offline", and how much is waiting to go out.
    pub(super) fn offline_label(&self) -> String {
        match self.outbox.changes.len() + self.waiting_mail().count() {
            0 => t!("sidebar-offline").to_string(),
            waiting => t!("sidebar-offline-waiting", n = waiting).to_string(),
        }
    }

    /// Without room for the words it is only the dot, and the tooltip says the rest.
    pub(super) fn offline_pill(&self, t: &Theme, words: bool) -> impl IntoElement {
        div()
            .id("offline")
            .flex()
            .flex_none()
            .items_center()
            .gap(dp(6.))
            .px(dp(8.))
            .py(dp(2.))
            .rounded_full()
            .bg(t.amber.opacity(0.14))
            .border_1()
            .border_color(t.amber.opacity(0.4))
            .h(dp(22.))
            .when(!words, |d| d.w(dp(22.)).justify_center())
            .tooltip(tip(
                t.dark,
                if words {
                    t!("sidebar-offline-detail")
                } else {
                    self.offline_label().into()
                },
                "",
            ))
            .child(div().size(dp(6.)).flex_none().rounded_full().bg(t.amber))
            .when(words, |d| d.child(meta(self.offline_label(), t.text2)))
    }

    pub(super) fn sidebar(
        &self,
        t: &Theme,
        floating: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        // One account shown: what is selected takes its colour, if it has one. All inboxes
        // keeps the app's own.
        let tinted = if self.mailbox.is_every() {
            *t
        } else {
            t.with_account_color(
                self.settings
                    .accounts
                    .iter()
                    .find(|a| a.id == self.account_id)
                    .and_then(|a| a.color.as_deref()),
            )
        };
        let tinted = tinted.in_sidebar();
        let t = &tinted;
        let cursor = (self.pane == Pane::Sidebar)
            .then(|| {
                let rows = self.sidebar_now().rows();
                rows.get(self.sidebar_cursor.min(rows.len().saturating_sub(1)))
                    .cloned()
            })
            .flatten();
        let unread = self.unread_listed();
        // The other mailboxes are not connected yet, so their counts only show in the demo.
        let demo = self.is_demo();
        let fake = |n: &str| demo.then(|| n.to_string());
        // The server's counts: unread in the inbox for the inbox and its tabs, unread
        // wherever they are for labels and folders, total for Drafts.
        let unread_in = |id: &str| {
            // The inbox as the Dock counts it (see `inbox_unread`).
            let unread = if id == "INBOX" {
                Some(self.inbox_unread())
            } else {
                self.counts.get(id).map(|(unread, _)| *unread)
            };
            unread.filter(|n| *n > 0).map(|n| n.to_string())
        };
        let drafts = self
            .counts
            .get("DRAFT")
            .map(|(_, total)| *total)
            .filter(|n| *n > 0)
            .map(|n| n.to_string());
        let split_toggle = self.section_toggle(t, "split", t!("sidebar-section-split"), cx);
        // An IMAP account: its inbox heads MAILBOX, and its labels are folders. Under All
        // inboxes, only when every account is.
        let folders = !demo && self.sidebar_now().folders;
        // Several accounts: All inboxes, and each account on its own.
        let many = !demo && self.settings.accounts.len() >= 2;
        let unread_of = |id: &str| -> u32 {
            if id == self.account_id {
                self.inbox_unread()
            } else {
                self.account_unread.get(id).copied().unwrap_or(0)
            }
        };
        let all_unread: u32 = self
            .settings
            .accounts
            .iter()
            .map(|a| unread_of(&a.id))
            .sum();
        // An account's row: its inbox, and with Badge counts: All folders its own folders
        // too, as the Dock counts them, so mail filed away in another account shows.
        let row_unread = |id: &str| -> u32 {
            let elsewhere = if self.wants_elsewhere() {
                self.unread_elsewhere.get(id).copied().unwrap_or(0)
            } else {
                0
            };
            unread_of(id).saturating_add(elsewhere)
        };
        let accounts_toggle =
            many.then(|| self.section_toggle(t, "accounts", t!("sidebar-section-accounts"), cx));
        let account_rows: Vec<AnyElement> = if many {
            self.settings
                .accounts
                .iter()
                .enumerate()
                .filter_map(|(i, account)| {
                    // Not under every account's mailboxes: All inboxes is the one highlighted then.
                    let shown = account.id == self.account_id && !self.mailbox.is_every();
                    let id = account.id.clone();
                    // Its nickname, if it has one, else its address.
                    let shown_name = account.shown_name().to_string();
                    let initial = shown_name
                        .chars()
                        .next()
                        .map(|c| c.to_uppercase().to_string())
                        .unwrap_or_default();
                    let count = Some(row_unread(&account.id))
                        .filter(|n| *n > 0)
                        .map(|n| n.to_string());
                    let hover = t.hover;
                    let row = div()
                        .id(("account-row", i))
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(dp(10.))
                        .px(dp(10.))
                        .h(dp(30.))
                        .rounded(dp(NAV_RADIUS))
                        .cursor_pointer()
                        .when(shown, |d| d.relative().child(active_pill(t)))
                        .when(!shown, |d| d.hover(move |s| s.bg(hover)))
                        .press(t)
                        .child(match self.photos.get(&account.id) {
                            Some(photo) => me_avatar(Some(photo), &initial, 18.),
                            None => avatar(crate::data::tone_for(&account.email), &initial, 18.)
                                .into_any_element(),
                        })
                        // Cut to fit with "…": GPUI's own truncation measures the text
                        // before the row has its width, and crops it instead.
                        .child(
                            div()
                                .flex_1()
                                .min_w(dp(0.))
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_color(if shown { t.text } else { t.text2 })
                                .child(fit(
                                    &shown_name,
                                    label_room(self.side_w(), count.as_deref(), cx),
                                    cx,
                                )),
                        )
                        // As every other row's count (All inboxes, the mailboxes): the
                        // number alone, ending where theirs do.
                        .children(
                            count
                                .clone()
                                .map(|n| mono(n, if shown { t.violet } else { t.text3 })),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if id == this.account_id {
                                this.select_mailbox(View::Inbox, cx);
                            } else {
                                this.switch_account(id.clone(), cx);
                            }
                        }));
                    // Dragged onto another account, it takes that one's place (as in
                    // Settings › Accounts: the same order).
                    let look: crate::glide::Look = {
                        let (dark, email, photo) = (
                            t.dark,
                            account.email.clone(),
                            self.photos.get(&account.id).cloned(),
                        );
                        let (initial, count, name) =
                            (initial.clone(), count.clone(), shown_name.clone());
                        let color = account.color.clone();
                        std::rc::Rc::new(move || {
                            let t = Theme::of(dark).with_account_color(color.as_deref());
                            div()
                                .flex()
                                .flex_none()
                                .items_center()
                                .gap(dp(10.))
                                .px(dp(10.))
                                .h(dp(30.))
                                .rounded(dp(NAV_RADIUS))
                                .when(shown, |d| d.relative().child(active_pill(&t)))
                                .child(match &photo {
                                    Some(photo) => me_avatar(Some(photo), &initial, 18.),
                                    None => avatar(crate::data::tone_for(&email), &initial, 18.)
                                        .into_any_element(),
                                })
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w(dp(0.))
                                        .truncate()
                                        .text_color(if shown { t.text } else { t.text2 })
                                        .child(name.clone()),
                                )
                                .children(
                                    count
                                        .clone()
                                        .map(|n| mono(n, if shown { t.violet } else { t.text3 })),
                                )
                                .into_any_element()
                        })
                    };
                    let dragged = DraggedAccountRow {
                        id: account.id.clone(),
                        look,
                        dark: t.dark,
                    };
                    // The other accounts make room for it as it is dragged past them.
                    let key = crate::glide::key_of(&account.id);
                    let row = crate::glide::slot::<DraggedAccountRow>("sidebar-accounts", key, row)
                        .rounded(dp(NAV_RADIUS))
                        .on_drag(dragged, move |dragged, grab, window, cx| {
                            crate::glide::start_in(
                                "sidebar-accounts",
                                key,
                                true,
                                dragged,
                                grab,
                                window,
                                cx,
                            )
                        })
                        .on_drop(
                            cx.listener(move |this, dragged: &DraggedAccountRow, _, cx| {
                                crate::glide::landed();
                                let id = dragged.id.clone();
                                this.move_account(&id, i, cx);
                            }),
                        )
                        // Its own conversations dropped here go back to its inbox.
                        .drag_over::<DraggedThreads>(move |style, _, _, _| style.bg(hover))
                        .on_drop(cx.listener({
                            let account = account.id.clone();
                            move |this, dragged: &DraggedThreads, window, cx| {
                                crate::glide::landed();
                                this.drop_threads(dragged, View::Inbox, Some(&account), window, cx);
                            }
                        }));
                    let row = self
                        .cursor_on(
                            row,
                            t,
                            &cursor,
                            SidebarRow::Account(account.id.clone()),
                            shown,
                            NAV_RADIUS,
                        )
                        .into_any_element();
                    self.fold_row("accounts", shown, 950 + i, row)
                })
                .collect()
        } else {
            Vec::new()
        };
        let mailbox_toggle = self.section_toggle(t, "mailbox", t!("sidebar-section-mailbox"), cx);
        let say_folder = self.shows_folders();
        let labels_toggle = self.section_toggle(
            t,
            "labels",
            if say_folder {
                t!("sidebar-section-folders")
            } else {
                t!("sidebar-section-labels")
            },
            cx,
        );
        let bar = self.sidebar_now();
        let mailbox = |view: View, icon_name: &'static str, count: Option<String>| {
            // A folded section still shows the mailbox that is open.
            let section: &'static str = match view.base() {
                View::Inbox if !demo && self.own_servers() => "mailbox",
                View::Inbox | View::Primary | View::Updates | View::Promotions | View::Social => {
                    "split"
                }
                View::Label(_) => "labels",
                _ => "mailbox",
            };
            let hidden = bar.is_hidden(view);
            let hover = t.hover;
            let title = self.title(view);
            let selected = self.mailbox == view;
            let look: crate::glide::Look = {
                let (dark, title, count) = (t.dark, title.to_string(), count.clone());
                std::rc::Rc::new(move || {
                    nav(
                        &Theme::of(dark),
                        icon_name,
                        &title,
                        count.clone(),
                        selected,
                        None,
                    )
                    .into_any_element()
                })
            };
            let row = nav(t, icon_name, &title, count, selected, None)
                .id(("mailbox", view_key(view)))
                .press(t)
                // Shown only while its section shows what it hides.
                .when(hidden, |d| d.opacity(0.5))
                .on_click(cx.listener(move |this, _, _, cx| this.select_mailbox(view, cx)))
                // Right-click: hide it, or put the section back as it was.
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, event: &gpui::MouseDownEvent, window, cx| {
                        this.menu_at =
                            (from_screen(event.position.x), from_screen(event.position.y));
                        this.menu_dismissed = None;
                        this.toggle_menu(Menu::Mailbox(view), window, cx);
                    }),
                );
            let row = draggable(
                row,
                DraggedView {
                    section,
                    view,
                    look,
                    dark: t.dark,
                },
                true,
                hover,
                cx,
            );
            let row = self
                .cursor_on(
                    row,
                    t,
                    &cursor,
                    SidebarRow::Mailbox(view),
                    self.mailbox == view,
                    NAV_RADIUS,
                )
                .into_any_element();
            self.fold_row(section, self.mailbox == view, view_key(view), row)
        };
        // What each mailbox shows beside its name.
        let look_own = |view: View| -> (&'static str, Option<String>) {
            match view {
                View::Inbox if demo => (
                    "inbox",
                    (unread > 0 && self.mailbox == View::Inbox).then(|| unread.to_string()),
                ),
                View::Inbox => ("inbox", unread_in("INBOX")),
                View::Primary => ("users", unread_in("CATEGORY_PERSONAL")),
                View::Updates => ("bell", unread_in("CATEGORY_UPDATES")),
                View::Promotions => ("tag", unread_in("CATEGORY_PROMOTIONS")),
                View::Social => ("news", unread_in("CATEGORY_SOCIAL")),
                View::Starred => ("star", None),
                View::Important => ("pulse", None),
                View::Snoozed => ("clock", fake("3")),
                View::Reminders => ("bell", fake("2")),
                View::Scheduled => (
                    "clock-arrow-up",
                    crate::scheduled_box::count(self.waiting(false).len()),
                ),
                View::Drafts => ("draft", if demo { fake("1") } else { drafts.clone() }),
                View::Sent => ("send", None),
                // Done is done: nothing there waits for you, so no count.
                View::Done => ("done", None),
                View::AllMail => ("archive", None),
                // Its unread: a real message caught there is seen.
                View::Spam => ("ban", unread_in("SPAM")),
                View::Trash => ("trash", None),
                _ => ("inbox", None),
            }
        };
        let look = |view: View| -> (&'static str, Option<String>) {
            // Every account's: summed over the accounts (Done has none).
            if view.base() == View::Scheduled {
                return (
                    "clock-arrow-up",
                    crate::scheduled_box::count(self.waiting(view.is_every()).len()),
                );
            }
            if view.is_every() && view.base() != View::Done {
                let (icon_name, _) = look_own(view.base());
                return (icon_name, self.every_count(view));
            }
            look_own(view.base())
        };
        let section_rows = |key: &'static str| -> Vec<AnyElement> {
            bar.section(key)
                .into_iter()
                .filter_map(|view| {
                    let (icon_name, count) = look(view);
                    mailbox(view, icon_name, count)
                })
                .collect()
        };
        // "2 hidden": shows the section's hidden mailboxes for now, or hides them again.
        let hidden_row = |key: &'static str, cx: &Context<Self>| -> Option<AnyElement> {
            let count = bar.hidden_in(key);
            // Settings › Appearance › Sidebar can leave it out.
            if count == 0 || !self.section_open(key) || !self.sidebar_prefs.hidden_row {
                return None;
            }
            let showing = self.revealing.contains(&key);
            Some(
                // Drawn as a mailbox row is, so it is the same size as those around it.
                nav(
                    t,
                    "eye",
                    &if showing {
                        t!("sidebar-hide-again").to_string()
                    } else {
                        t!("sidebar-hidden", n = count).to_string()
                    },
                    None,
                    false,
                    Some(if showing { t.text3 } else { t.text2 }),
                )
                .id(("sidebar-hidden", view_key_for_section(key)))
                // Right-click: show one of them again, or them all, or Settings.
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, event: &gpui::MouseDownEvent, window, cx| {
                        this.menu_at =
                            (from_screen(event.position.x), from_screen(event.position.y));
                        this.menu_dismissed = None;
                        this.toggle_menu(Menu::Hidden(key), window, cx);
                    }),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    if this.revealing.contains(&key) {
                        this.revealing.retain(|s| *s != key);
                    } else {
                        this.revealing.push(key);
                    }
                    cx.notify();
                }))
                .into_any_element(),
            )
        };
        let split_rows = section_rows("split");
        let mailbox_rows = section_rows("mailbox");
        let split_hidden = hidden_row("split", cx);
        let mailbox_hidden = hidden_row("mailbox", cx);

        let scrolled = div()
            .id("sidebar")
            .track_scroll(&self.sidebar_scroll)
            .flex()
            .flex_col()
            .flex_1()
            .min_h(dp(0.))
            // With several accounts it can be taller than the window: it scrolls.
            .overflow_y_scroll()
            .px(dp(12.))
            .pb(dp(10.))
            .child(
                div()
                    .h(dp(search_clear()))
                    .flex_none()
                    .on_mouse_down(MouseButton::Left, drag_or_zoom),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(dp(8.))
                    .pl(dp(10.))
                    .pr(dp(6.))
                    .py(dp(6.))
                    .rounded(dp(9.))
                    .bg(t.hover)
                    .border_1()
                    .border_color(t.border)
                    .cursor_pointer()
                    .id("jump")
                    .cursor(gpui::CursorStyle::IBeam)
                    .on_click(cx.listener(|this, _, _, cx| this.focus_search(cx)))
                    .when(self.mailbox.base() == View::Search, |d| {
                        d.border_color(t.mint)
                    })
                    .when(cursor == Some(SidebarRow::Search), |d| {
                        d.border_color(t.mint).relative().child(reveal(
                            self.sidebar_scroll.clone(),
                            self.reveal_cursor.clone(),
                            SIDEBAR_CLEAR,
                        ))
                    })
                    .child(icon("search", 16., t.text3))
                    .child(
                        div()
                            .flex_1()
                            .min_w(dp(0.))
                            .whitespace_nowrap()
                            .overflow_hidden()
                            .text_color(if self.query.is_empty() {
                                t.text3
                            } else {
                                t.text
                            })
                            .child(if self.query.is_empty() {
                                t!("sidebar-search")
                            } else {
                                short(&self.typed_query(), 24)
                            }),
                    )
                    // A search is on: ✕ ends it (back to where it started), in place of /.
                    .child(if self.query.is_empty() {
                        let key = crate::shortcuts::label("focus-search");
                        div()
                            .when(!key.is_empty(), |d| d.child(kbd(t, &key)))
                            .into_any_element()
                    } else {
                        let hover = t.hover;
                        div()
                            .id("search-clear")
                            .flex()
                            .flex_none()
                            .items_center()
                            .justify_center()
                            .size(dp(20.))
                            .rounded(dp(5.))
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover))
                            .tooltip(tip(t.dark, t!("sidebar-clear-search"), "Esc"))
                            .child(icon("x", 13., t.text3))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                this.clear_search(cx);
                            }))
                            .into_any_element()
                    }),
            )
            .when(many, |d| {
                d.child(
                    nav(
                        t,
                        "inbox",
                        &t!("sidebar-all-inboxes"),
                        Some(all_unread).filter(|n| *n > 0).map(|n| n.to_string()),
                        self.mailbox.is_every(),
                        None,
                    )
                    .mt(dp(SEARCH_GAP))
                    .id("all-inboxes")
                    .press(t)
                    // Conversations dropped here go back to their inboxes.
                    .drag_over::<DraggedThreads>({
                        let hover = t.hover;
                        move |style, _, _, _| style.bg(hover)
                    })
                    .on_drop(cx.listener(|this, dragged: &DraggedThreads, window, cx| {
                        crate::glide::landed();
                        this.drop_threads(dragged, View::ALL_INBOXES, None, window, cx);
                    }))
                    .on_click(
                        cx.listener(|this, _, _, cx| this.select_mailbox(View::ALL_INBOXES, cx)),
                    )
                    .map(|row| {
                        self.cursor_on(
                            row,
                            t,
                            &cursor,
                            SidebarRow::AllInboxes,
                            self.mailbox.is_every(),
                            NAV_RADIUS,
                        )
                    }),
                )
                .children(accounts_toggle)
                .children(account_rows)
            })
            // Not under All inboxes: that is every account's inbox already.
            .when(!folders && !self.every_mode(), |d| d.child(split_toggle))
            .children(split_rows)
            .when(demo, |d| {
                d.children(
                    self.fold_row(
                        "split",
                        false,
                        910,
                        nav(t, "users", &t!("sidebar-demo-team"), fake("4"), false, None)
                            .into_any_element(),
                    ),
                )
                .children(
                    self.fold_row(
                        "split",
                        false,
                        911,
                        nav(
                            t,
                            "calendar",
                            &t!("sidebar-demo-calendar"),
                            fake("2"),
                            false,
                            None,
                        )
                        .into_any_element(),
                    ),
                )
                .children(
                    self.fold_row(
                        "split",
                        false,
                        912,
                        nav(
                            t,
                            "news",
                            &t!("sidebar-demo-newsletters"),
                            fake("31"),
                            false,
                            None,
                        )
                        .into_any_element(),
                    ),
                )
                .children(
                    self.fold_row(
                        "split",
                        false,
                        913,
                        nav(t, "zap", &t!("sidebar-demo-other"), fake("23"), false, None)
                            .into_any_element(),
                    ),
                )
            })
            .children(split_hidden)
            .child(mailbox_toggle)
            .children(mailbox_rows)
            .children(mailbox_hidden)
            .child(
                div()
                    .flex()
                    .items_center()
                    .child(labels_toggle.flex_1())
                    .when(!demo && self.connection.is_some(), |d| {
                        let hover = t.hover;
                        d.child(
                            div()
                                .id("new-label-sidebar")
                                .mt(dp(10.))
                                .mr(dp(4.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .size(dp(22.))
                                .rounded(dp(6.))
                                .cursor_pointer()
                                .text_color(t.text3)
                                .hover(move |s| s.bg(hover))
                                .tooltip(tip(
                                    t.dark,
                                    if say_folder {
                                        t!("sidebar-new-folder")
                                    } else {
                                        t!("sidebar-new-label")
                                    },
                                    "",
                                ))
                                .child("+")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.open_label_sheet(LabelSheet::New { apply: false }, cx)
                                })),
                        )
                    }),
            )
            .when(demo, |d| {
                d.children(
                    self.fold_row(
                        "labels",
                        false,
                        920,
                        nav(
                            t,
                            "tag",
                            &t!("sidebar-demo-product"),
                            None,
                            false,
                            Some(t.tints[0]),
                        )
                        .into_any_element(),
                    ),
                )
                .children(
                    self.fold_row(
                        "labels",
                        false,
                        921,
                        nav(
                            t,
                            "tag",
                            &t!("sidebar-demo-design"),
                            None,
                            false,
                            Some(t.tints[1]),
                        )
                        .into_any_element(),
                    ),
                )
                .children(
                    self.fold_row(
                        "labels",
                        false,
                        922,
                        nav(
                            t,
                            "tag",
                            &t!("sidebar-demo-finance"),
                            None,
                            false,
                            Some(t.tints[2]),
                        )
                        .into_any_element(),
                    ),
                )
                .children(
                    self.fold_row(
                        "labels",
                        false,
                        923,
                        nav(
                            t,
                            "tag",
                            &t!("sidebar-demo-travel"),
                            None,
                            false,
                            Some(t.tints[3]),
                        )
                        .into_any_element(),
                    ),
                )
            })
            .when(!demo, |d| {
                // In the order dragged (each account its own). Under All inboxes, every
                // account's labels by name, with no count and nothing to rename.
                // As a tree: nested labels under theirs, in their colour, folding away.
                // Those folded away are left out, but while they fold or unfold.
                // The row, folding or unfolding, its index and its id.
                type Line = (LabelRow, Option<(bool, usize)>, usize, Option<String>);
                let labels: Vec<Line> = bar
                    .label_rows()
                    .into_iter()
                    .filter_map(|row| {
                        let moving = self.label_moving(&row);
                        if !row.hidden_by.is_empty() && moving.is_none() {
                            return None;
                        }
                        let view = row.label.view;
                        match view.base() {
                            View::Label(index) if view.is_every() => self
                                .every_labels
                                .get(index)
                                .map(|_| (row, moving, index, None)),
                            View::Label(index) => self
                                .labels
                                .get(index)
                                .map(|l| (row, moving, index, Some(l.id.clone()))),
                            _ => None,
                        }
                    })
                    .collect();
                // Labels make room for one dragged past them only as a flat list: in a tree a
                // label moves with those under it, which a gap of one row would not show.
                let flat = labels.iter().all(|(row, ..)| row.label.depth == 0);
                d.children(labels.into_iter().filter_map(|(row, moving, index, id)| {
                    let kept = row.kept;
                    let label = row.label;
                    let view = label.view;
                    let own = id.is_some();
                    let count = id.as_deref().and_then(unread_in);
                    let selected = self.mailbox == view;
                    // Cut with "…" to the room the row has at the sidebar's width now, so a
                    // long name shows more as the sidebar is dragged wider, and less as it
                    // is dragged narrower. The open one is drawn in medium, a little wider.
                    let weight = if selected {
                        FontWeight::MEDIUM
                    } else {
                        FontWeight::NORMAL
                    };
                    let indent = LABEL_INDENT * label.depth as f32;
                    let arrow = if label.parent { FOLD_ARROW + 4. } else { 0. };
                    let shown = fit_by(
                        &label.name,
                        label_room(self.side_w(), count.as_deref(), cx) - indent - arrow,
                        |s| text_width_in(s, 13., crate::theme::SANS, weight, cx),
                    );
                    // A nested label is in the colour of the one at the top of its branch.
                    let top = match label.top.base() {
                        View::Label(top) => top,
                        _ => index,
                    };
                    // After a parent's name, as after a section's title: folds the labels
                    // under it away and back (remembered).
                    let fold = label.parent.then(|| {
                        let key = label.fold_key.clone();
                        let bright = t.text2;
                        div()
                            .id(("label-fold", view_key(view)))
                            .flex()
                            .items_center()
                            .h(dp(NAV_ROW))
                            .cursor_pointer()
                            .child(fold_chevron(
                                icon("down", FOLD_ARROW, t.text3)
                                    .hover(move |s| s.text_color(bright)),
                                !label.folded,
                                self.label_folding
                                    .get(&label.fold_key)
                                    .filter(|(at, _)| at.elapsed() < FOLD)
                                    .map(|(_, n)| ("label-arrow", *n)),
                            ))
                            .tooltip(tip(
                                t.dark,
                                match (label.folded, say_folder) {
                                    (true, true) => t!("sidebar-show-folders-inside"),
                                    (true, false) => t!("sidebar-show-labels-inside"),
                                    (false, true) => t!("sidebar-hide-folders-inside"),
                                    (false, false) => t!("sidebar-hide-labels-inside"),
                                },
                                "",
                            ))
                            // Not a press on the row (which opens the label, or drags it).
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.toggle_label_fold(&key, cx);
                            }))
                            .into_any_element()
                    });
                    let tint = if own {
                        self.label_tint(t, &self.account_id, top)
                    } else {
                        self.every_label_tint(t, top)
                    };
                    let look: crate::glide::Look = {
                        let (dark, shown, count) = (t.dark, shown.clone(), count.clone());
                        let open = label.parent.then_some(!label.folded);
                        std::rc::Rc::new(move || {
                            let t = Theme::of(dark);
                            let arrow = open.map(|open| {
                                div()
                                    .flex()
                                    .items_center()
                                    .h(dp(NAV_ROW))
                                    .child(fold_chevron(
                                        icon("down", FOLD_ARROW, t.text3),
                                        open,
                                        None,
                                    ))
                                    .into_any_element()
                            });
                            nav_in(
                                &t,
                                if say_folder { "folder" } else { "tag" },
                                &shown,
                                count.clone(),
                                selected,
                                Some(tint),
                                indent,
                                arrow,
                            )
                            .into_any_element()
                        })
                    };
                    let row = nav_in(
                        t,
                        if say_folder { "folder" } else { "tag" },
                        &shown,
                        count,
                        selected,
                        Some(tint),
                        indent,
                        fold,
                    )
                    .id(("mailbox", view_key(view)))
                    .on_click(cx.listener(move |this, _, _, cx| this.select_mailbox(view, cx)))
                    // Right-click: rename or delete the label; under All inboxes, delete it
                    // from the accounts picked.
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, event: &gpui::MouseDownEvent, window, cx| {
                            this.menu_at =
                                (from_screen(event.position.x), from_screen(event.position.y));
                            this.menu_dismissed = None;
                            let menu = if own {
                                Menu::Label(index)
                            } else {
                                Menu::EveryLabel(index)
                            };
                            this.toggle_menu(menu, window, cx);
                        }),
                    )
                    .press(t);
                    let row = draggable(
                        row,
                        DraggedView {
                            section: "labels",
                            view,
                            look,
                            dark: t.dark,
                        },
                        flat,
                        t.hover,
                        cx,
                    );
                    let row = self
                        .cursor_on(
                            row,
                            t,
                            &cursor,
                            SidebarRow::Mailbox(view),
                            self.mailbox == view,
                            NAV_RADIUS,
                        )
                        .into_any_element();
                    let row = match moving {
                        Some((open, n)) => folding_row(
                            row,
                            ("label-fold-row", n * 1000 + view_key(view)),
                            open,
                            NAV_ROW,
                        ),
                        None => row,
                    };
                    // A folded section keeps the open label, and those it is under.
                    self.fold_row("labels", kept, view_key(view), row)
                }))
            })
            .child(div().flex_1());

        // A new version, downloaded and checked: one click restarts into it. On Linux, one
        // the system can install: one click installs it.
        let ready = self.update_ready.is_some();
        let update = self
            .update_ready
            .clone()
            .or_else(|| self.update_available.clone())
            .map(|version| {
                let hover = t.selected;
                let action = if ready {
                    t!("sidebar-update-restart")
                } else {
                    t!("sidebar-update-install")
                };
                let message = if ready {
                    t!("sidebar-update-ready", version = &version).to_string()
                } else {
                    t!("sidebar-update-available", version = &version).to_string()
                };
                // The sidebar less the footer's and the card's padding and border, the dot,
                // the gaps and the action.
                let room = self.side_w()
                    - 2. * 12.
                    - 2.
                    - 2. * 10.
                    - 7.
                    - 2. * 8.
                    - text_width_in(&action, 12.5, crate::theme::SANS, FontWeight::SEMIBOLD, cx)
                    - 1.;
                div()
                    .id("update-ready")
                    .flex()
                    .items_center()
                    .gap(dp(8.))
                    .mb(dp(6.))
                    .px(dp(10.))
                    .py(dp(7.))
                    .rounded(dp(10.))
                    .bg(t.hover)
                    .border_1()
                    .border_color(t.border)
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover))
                    .tooltip(tip(
                        t.dark,
                        if ready {
                            t!("sidebar-update-restart-detail")
                        } else {
                            t!("sidebar-update-install-detail")
                        },
                        "",
                    ))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if ready {
                            this.restart_to_update(cx)
                        } else {
                            this.install_update(cx)
                        }
                    }))
                    .child(div().size(dp(7.)).rounded_full().bg(t.mint))
                    .child(
                        div()
                            .flex_1()
                            .min_w(dp(0.))
                            .child(one_line(meta(fit_at(&message, room, 12., cx), t.text2))),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_size(dp(12.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.text)
                            .child(action),
                    )
            });
        // Mail coming down in the background (`downloading`): how far, and one click opens
        // Settings › Privacy & Security, on the account's page when it is one account's. Not
        // beside the card of a new account's first download.
        // Once done it says so a moment, then folds away.
        let downloading = match (self.downloading(), self.downloaded) {
            (Some((fraction, only)), _) => Some((fraction.map(|f| self.bar(None, f)), only, false)),
            // Done since the last tick too, so the note never blinks out before it says so.
            (None, _) if self.downloaded.is_some() || self.fills_just_done() => {
                Some((Some((1., 1.)), None, true))
            }
            (None, _) => None,
        }
        .filter(|_| self.first_sync.is_none())
        .map(|(bar, only, done)| {
            let hover = t.hover;
            let note = div()
                .id("downloading-mail")
                .flex()
                .flex_col()
                .justify_center()
                .gap(dp(5.))
                .h(dp(DOWNLOADING_H))
                .px(dp(10.))
                .rounded(dp(10.))
                .cursor_pointer()
                .hover(move |s| s.bg(hover))
                .tooltip(tip(t.dark, t!("sidebar-downloading-tip"), ""))
                // One account's: its page in Accounts; several: Privacy, for all of them.
                .on_click(cx.listener(move |this, _, _, cx| match only.clone() {
                    Some(account) => this.open_account_page(account, cx),
                    None => this.open_settings_on(Some(settings_window::Tab::Privacy), None, cx),
                }))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(dp(8.))
                        .child(one_line(meta(
                            if done {
                                t!("sidebar-downloaded")
                            } else {
                                t!("sidebar-downloading")
                            },
                            t.text2,
                        )))
                        .child(if done {
                            icon("circle-check", 13., t.violet).into_any_element()
                        } else {
                            div()
                                .children(bar.map(|(_, to)| {
                                    meta(
                                        t!(
                                            "sidebar-downloading-percent",
                                            percent = (to * 100.) as u32
                                        ),
                                        t.text3,
                                    )
                                }))
                                .into_any_element()
                        }),
                )
                .child(match bar {
                    Some(bar) => crate::ui::progress_bar(t, "downloading-bar", bar, 3.),
                    None => div().w_full().h(dp(3.)).rounded_full().bg(t.hover),
                });
            let shown = div().pb(dp(6.)).child(note).into_any_element();
            match self.downloaded {
                Some(true) if done => {
                    folding_row(shown, ("downloaded", 0), false, DOWNLOADING_H + 6.)
                }
                _ => shown,
            }
        });
        // The first run after an update: one click reads what is new, or the X dismisses it.
        let updated = self.just_updated.clone().map(|version| {
            let (hover, close_hover) = (t.selected, t.hover);
            // The sidebar less the footer's and the card's padding and border, the dot, the
            // gaps and the X.
            let room = self.side_w() - 2. * 12. - 2. - 10. - 9. - 7. - 2. * 8. - 22. - 1.;
            let changelog = fit_by(&t!("sidebar-read-changelog"), room, |s| {
                text_width_in(s, 12.5, crate::theme::SANS, FontWeight::SEMIBOLD, cx)
            });
            div()
                .id("just-updated")
                .flex()
                .items_center()
                .gap(dp(8.))
                .mb(dp(6.))
                .pl(dp(10.))
                // The X lines up with the Settings row's gear below (centred 21pt in).
                .pr(dp(9.))
                .py(dp(7.))
                .rounded(dp(10.))
                .bg(t.hover)
                .border_1()
                .border_color(t.border)
                .cursor_pointer()
                .hover(move |s| s.bg(hover))
                .tooltip(tip(t.dark, t!("sidebar-open-release-notes"), ""))
                .on_click(cx.listener(|this, _, _, cx| this.read_release_notes(cx)))
                .child(div().flex_none().size(dp(7.)).rounded_full().bg(t.violet))
                .child(
                    div()
                        .flex_1()
                        .min_w(dp(0.))
                        .child(one_line(meta(
                            fit_at(
                                &t!("sidebar-just-updated", version = &version),
                                room,
                                12.,
                                cx,
                            ),
                            t.text2,
                        )))
                        .child(one_line(
                            div()
                                .text_size(dp(12.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(t.text)
                                .child(changelog),
                        )),
                )
                .child(
                    div()
                        .id("just-updated-dismiss")
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_center()
                        .size(dp(22.))
                        .rounded(dp(6.))
                        .hover(move |s| s.bg(close_hover))
                        .press(t)
                        .child(icon("x", 13., t.text3))
                        .tooltip(tip(t.dark, t!("sidebar-dismiss"), ""))
                        .on_click(cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            this.dismiss_release_notes(cx);
                        })),
                )
        });
        // Settings stays at the bottom, whatever is scrolled above it.
        // Under All inboxes (or another of every account's mailboxes) the row stands for
        // them all: the app's icon, and how many.
        let every = self.every_mode();
        // The shown account's address from the accounts, so the row changes as soon as
        // another account is picked (its saved mail, with the address, comes a moment later).
        let shown_email: String = self
            .settings
            .accounts
            .iter()
            .find(|a| a.id == self.account_id)
            .map(|a| a.email.clone())
            .unwrap_or_else(|| self.account.to_string());
        let shown_initial: String = shown_email
            .chars()
            .next()
            .map(|c| c.to_uppercase().to_string())
            .unwrap_or_else(|| self.me_initials.to_string());
        // Room for the address: the sidebar, less the footer's and the row's padding (12 and
        // 6 a side), the avatar (28), the two gaps (10) and the gear (30).
        let text_w = (self.side_w() - 2. * 12. - 2. * 6. - 28. - 2. * 10. - 30.).max(24.);
        let footer = div()
            .relative()
            .flex_none()
            .px(dp(12.))
            .py(dp(8.))
            .border_t_1()
            .border_color(t.border_strong)
            .children(update)
            .children(updated)
            .children(downloading)
            .children(crate::meeting_alert::next_upcoming_meeting().map(|ev| {
                let hover = t.hover;
                let now = chrono::Local::now().timestamp();
                let diff = ev.start_ts - now;
                let when: SharedString = if diff <= 30 {
                    format!("Сейчас · {}", ev.link.provider.label()).into()
                } else {
                    let mins = (diff + 30) / 60;
                    format!("Через {mins} мин · {}", ev.link.provider.label()).into()
                };
                let title: SharedString = ev.title.clone().into();
                let url = ev.link.url.clone();
                div()
                    .id("sidebar-next-meeting")
                    .mb(dp(6.))
                    .px(dp(9.))
                    .py(dp(7.))
                    .rounded(dp(9.))
                    .bg(t.raised)
                    .border_1()
                    .border_color(t.violet.opacity(0.45))
                    .hover(move |s| s.bg(hover))
                    .cursor_pointer()
                    .flex()
                    .flex_col()
                    .gap(dp(2.))
                    .tooltip(tip(t.dark, format!("Подключиться: {}", ev.title), ""))
                    .on_click(move |_, _, _| {
                        crate::calendar_macos::open_meeting_url(&url);
                    })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(dp(5.))
                            .child(div().size(dp(6.)).rounded_full().bg(t.violet))
                            .child(
                                div()
                                    .text_size(dp(10.5))
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(t.violet)
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .child(when),
                            ),
                    )
                    .child(
                        div()
                            .text_size(dp(12.))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(t.side_text[0])
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(title),
                    )
            }))
            .child({
                let hover = t.hover;
                let active = self.calendar_open;
                div()
                    .id("sidebar-calendar")
                    .mb(dp(4.))
                    .px(dp(8.))
                    .py(dp(7.))
                    .rounded(dp(9.))
                    .when(active, |d| d.bg(t.selected))
                    .flex()
                    .items_center()
                    .gap(dp(10.))
                    .cursor_pointer()
                    .hover(move |s| if active { s } else { s.bg(hover) })
                    .press(t)
                    .tooltip(tip(t.dark, "Календарь", "⇧⌘C"))
                    .on_click(cx.listener(|this, _, _, cx| this.open_calendar(cx)))
                    .child(icon(
                        "calendar",
                        16.,
                        if active { t.violet } else { t.side_text[1] },
                    ))
                    .child(
                        div()
                            .text_size(dp(13.))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(if active { t.violet } else { t.side_text[0] })
                            .child("Календарь"),
                    )
            })
            // The whole row opens Settings: the profile, its name and the gear. Light and
            // dark live in Settings › Appearance (and ⌘⇧L), not here.
            .child({
                let hover = t.hover;
                self.cursor_on(
                    div().id("account"),
                    t,
                    &cursor,
                    SidebarRow::Settings,
                    false,
                    10.,
                )
                .flex()
                .items_center()
                .gap(dp(10.))
                .p(dp(6.))
                .rounded(dp(10.))
                .cursor_pointer()
                .hover(move |s| s.bg(hover))
                .press(t)
                .tooltip(tip(
                    t.dark,
                    t!("sidebar-settings"),
                    crate::shortcuts::label("settings"),
                ))
                .on_click(cx.listener(|this, _, _, cx| this.open_shown_account_settings(cx)))
                // The footer's height for a docked reply's footer to meet it in one line
                // (`compose_view`): this row's, the footer's padding (8 a side) and the 1 pt
                // line on top. Never an update notice above it, which comes and goes: the
                // reply's footer keeps its own height.
                .relative()
                .child({
                    let foot = self.sidebar_foot.clone();
                    gpui::canvas(
                        move |bounds, _, _| {
                            foot.set(crate::ui::from_screen(bounds.size.height) + 2. * 8. + 1.)
                        },
                        |_, _, _, _| {},
                    )
                    .absolute()
                    .size_full()
                })
                .child(
                    div()
                        .flex()
                        .flex_1()
                        .min_w(dp(0.))
                        .items_center()
                        .gap(dp(10.))
                        .child({
                            // The account the sidebar shows; under every account's mailboxes, a
                            // mark for them all.
                            if every {
                                // In the round frame the profile pictures have.
                                me_avatar(
                                    Some(if t.dark {
                                        &*EVERY_ICON_DARK
                                    } else {
                                        &*EVERY_ICON
                                    }),
                                    "",
                                    28.,
                                )
                            } else {
                                // As the account's row draws it: its picture, else its initial.
                                match self.photos.get(&self.account_id) {
                                    Some(photo) => me_avatar(Some(photo), &shown_initial, 28.),
                                    None if !shown_email.is_empty() => avatar(
                                        crate::data::tone_for(&shown_email),
                                        &shown_initial,
                                        28.,
                                    )
                                    .into_any_element(),
                                    None => me_avatar(None, &shown_initial, 28.),
                                }
                            }
                        })
                        .child(
                            div()
                                .flex_1()
                                .min_w(dp(0.))
                                .child(
                                    div()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .whitespace_nowrap()
                                        .overflow_hidden()
                                        .child(t!("sidebar-settings")),
                                )
                                // One line: an address too long for the sidebar ends in "…",
                                // measured as the update row's text is.
                                .child(one_line(meta(
                                    fit_at(
                                        &match (demo, self.settings.accounts.len()) {
                                            (true, _) => t!("sidebar-demo-accounts").to_string(),
                                            // The one account's address: nothing else here shows it.
                                            (false, 0 | 1) if !shown_email.is_empty() => {
                                                shown_email.clone()
                                            }
                                            (false, 0 | 1) => "Gmail".to_string(),
                                            // Several: the shown account's address, or
                                            // under All inboxes how many there are.
                                            (false, n) if every || shown_email.is_empty() => {
                                                t!("sidebar-accounts", n = n).to_string()
                                            }
                                            (false, _) => shown_email.clone(),
                                        },
                                        text_w,
                                        12.,
                                        cx,
                                    ),
                                    t.text3,
                                ))),
                        ),
                )
                .child(
                    // Where the theme button was, the same size, so nothing moves.
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_center()
                        .size(dp(30.))
                        .child(icon("settings", 16., t.text3)),
                )
            });

        div()
            .flex()
            .flex_col()
            .flex_none()
            .w(dp(self.side_w()))
            .h_full()
            // Floating, the panel around it has the colour and the outline. The border keeps
            // its 1pt, so that docking moves nothing inside.
            .border_r_1()
            .border_color(if floating {
                gpui::transparent_black()
            } else {
                t.border
            })
            .when(!floating, |d| d.bg(t.sidebar))
            // Its own text colour (custom colours can give the sidebar one).
            .text_color(t.text)
            // Space for the native traffic lights; dragging here moves the window.
            .child(
                div()
                    .h(dp(SIDEBAR_TOP))
                    .flex_none()
                    .on_mouse_down(MouseButton::Left, drag_or_zoom),
            )
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h(dp(0.))
                    .child(scrolled)
                    .child(crate::erase::fade(
                        SIDEBAR_FADE,
                        SIDEBAR_CLEAR,
                        t.sidebar,
                        self.sidebar_scroll.clone(),
                    )),
            )
            .child(footer)
    }
}

/// The app's icon for the Settings row under All inboxes, flat, light or dark with the
/// theme: 56 pixels, for 28 pt on a Retina screen, shrunk smoothly ahead of time
/// (`sips -Z 56`) from the full-size flat icons. GPUI scales an image down without
/// smoothing, so a large icon drawn this small comes out jagged.
static EVERY_ICON: std::sync::LazyLock<std::sync::Arc<gpui::Image>> =
    std::sync::LazyLock::new(|| crate::ui::png(include_bytes!("../assets/app-icon-56.png")));
static EVERY_ICON_DARK: std::sync::LazyLock<std::sync::Arc<gpui::Image>> =
    std::sync::LazyLock::new(|| crate::ui::png(include_bytes!("../assets/app-icon-dark-56.png")));

/// `text` on one line that ends in an ellipsis when it doesn't fit. GPUI cuts text short
/// at its box's width only for a flex item that may shrink (`min_w(0)`): in a plain box,
/// or a flex column, the text is laid out whole and clipped with no ellipsis.
fn one_line(text: Div) -> Div {
    div()
        .flex()
        .min_w(dp(0.))
        .child(text.flex_1().min_w(dp(0.)).truncate())
}

/// How narrow and how wide the sidebar can be dragged. No narrower than its usual width:
/// the window controls beside the traffic lights end 8pt before that edge (the reload
/// button), and a narrower sidebar would cut them off.
pub(super) const SIDEBAR_MIN: f32 = 236.;
pub(super) const SIDEBAR_MAX: f32 = 380.;

pub(super) const NAV_RADIUS: f32 = 8.;

/// Between the search field and the first row under it.
pub(super) const SEARCH_GAP: f32 = 10.;

/// The top of the sidebar's row of window controls (points), with the sidebar `inset` from
/// the window's edges as it floats. On a Mac the row is centred on the traffic lights'
/// line (y = 25), which keeps its place whatever the zoom and the float. Elsewhere there
/// are no traffic lights, and it moves down with the floating panel: left where the
/// docked sidebar has it, the buttons sat on the panel's top edge and the sidebar
/// button's highlight showed past its round corner.
fn controls_top(inset: f32) -> f32 {
    let top = 25. / crate::ui::zoom() - 14.;
    if cfg!(target_os = "macos") {
        top
    } else {
        top + inset
    }
}

/// The sidebar's row of window controls. Nothing scrolls into it, so nothing shows through
/// the buttons or outside the floating panel's round corners.
pub(super) const SIDEBAR_TOP: f32 = 40.;

/// The room kept clear over the search field when the sidebar scrolls to a row.
pub(super) const SIDEBAR_CLEAR: f32 = 12.;

/// The room from `SIDEBAR_TOP` to the search field: its top edge is on the line under the
/// toolbars to its right (whose height does not zoom, while the sidebar does).
fn search_clear() -> f32 {
    (crate::ui::top_bar() - 1. / crate::ui::zoom() - SIDEBAR_TOP).max(0.)
}

/// Below that row, where what scrolls up fades out.
pub(super) const SIDEBAR_FADE: f32 = 28.;

/// The gap around the sidebar while it floats over the content.
pub(super) const FLOAT_INSET: f32 = 6.;

/// Its corners then.
pub(super) const FLOAT_RADIUS: f32 = 18.;

/// Where the sidebar is drawn: its left edge, and its gap from the window's top and bottom
/// (none when docked).
#[derive(Clone, Copy)]
pub(super) struct SidebarPlace {
    pub(super) x: f32,
    pub(super) inset: f32,
}

/// How long the sidebar and the message list take to slide open or shut.
pub(super) const PANEL_SLIDE_SECONDS: f32 = 0.3;

/// The curve of those slides: a symmetric ease-in-out (cubic). It starts gently, so the
/// first frame after a click is not already halfway, and settles softly.
pub(super) fn panel_ease(t: f32) -> f32 {
    let t = t.clamp(0., 1.);
    if t < 0.5 {
        4. * t * t * t
    } else {
        1. - (-2. * t + 2.).powi(3) / 2.
    }
}

/// The height of a sidebar row (folding animates rows to and from it).
pub(super) const NAV_ROW: f32 = 30.;

/// How long a sidebar section, or a label's labels, take to fold or unfold: as long as a
/// message in a thread (`reading::FOLD_TIME`), so every fold moves alike.
pub(super) const FOLD: Duration = Duration::from_millis((super::reading::FOLD_TIME * 1000.) as u64);

/// An account being dragged to another place in the sidebar's Accounts.
#[derive(Clone)]
pub(super) struct DraggedAccountRow {
    id: String,
    /// Its row, which its card is (`glide::lifted`).
    look: crate::glide::Look,
    dark: bool,
}

impl crate::glide::Card for DraggedAccountRow {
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

/// A sidebar mailbox being dragged to another place in its section, and what follows the
/// pointer meanwhile: the row itself.
#[derive(Clone)]
pub(super) struct DraggedView {
    pub(super) section: &'static str,
    pub(super) view: View,
    /// Its row, which its card is (`glide::lifted`).
    pub(super) look: crate::glide::Look,
    pub(super) dark: bool,
}

impl crate::glide::Card for DraggedView {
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

/// A sidebar row lifted off the sidebar, in the sidebar's type.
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
        .text_color(t.text2)
        .child(look());
    crate::glide::lifted(row.into_any_element(), size, NAV_RADIUS, lift, &t)
}

/// A sidebar row that can be dragged onto another of its section to take its place (a
/// click still opens it: a drag starts only once the pointer moves). With `slides`, the
/// section's rows make room for it as it is dragged past them (`glide::slot`).
fn draggable(
    row: Stateful<Div>,
    dragged: DraggedView,
    slides: bool,
    hover: Hsla,
    cx: &Context<Nimbra>,
) -> Stateful<Div> {
    let (section, onto) = (dragged.section, dragged.view);
    let key = view_key(onto) as u64;
    crate::glide::slot::<DraggedView>(section, key, row)
        .rounded(dp(NAV_RADIUS))
        .on_drag(dragged, move |dragged, grab, window, cx| {
            crate::glide::start_in(section, key, slides, dragged, grab, window, cx)
        })
        .can_drop(move |value, _, _| {
            value
                .downcast_ref::<DraggedView>()
                .is_some_and(|d| d.section == section)
                || (value.is::<DraggedThreads>() && drag_threads::accepts(onto))
        })
        // Without room made for it, the row it would take the place of shows.
        .when(!slides, |d| {
            d.drag_over::<DraggedView>(move |style, _, _, _| style.bg(hover))
        })
        .drag_over::<DraggedThreads>(move |style, _, _, _| style.bg(hover))
        .on_drop(cx.listener(move |this, dragged: &DraggedView, _, cx| {
            crate::glide::landed();
            this.move_in_sidebar(section, dragged.view, onto, cx);
        }))
        .on_drop(
            cx.listener(move |this, dragged: &DraggedThreads, window, cx| {
                crate::glide::landed();
                this.drop_threads(dragged, onto, None, window, cx);
            }),
        )
}

pub(super) fn view_key_for_section(key: &str) -> usize {
    match key {
        "split" => 0,
        "mailbox" => 1,
        "labels" => 2,
        // Its own: shared with Labels, a click on either title went astray.
        _ => 3,
    }
}

pub(super) fn nav(
    t: &Theme,
    name: &str,
    label: &str,
    count: Option<String>,
    selected: bool,
    tint: Option<Hsla>,
) -> Div {
    nav_in(t, name, label, count, selected, tint, 0., None)
}

/// A row `height` tall folding away (`open` false) or back: growing to or shrinking from
/// nothing as it fades.
pub(super) fn folding_row(
    row: AnyElement,
    id: (&'static str, usize),
    open: bool,
    height: f32,
) -> AnyElement {
    div()
        .flex_none()
        .overflow_hidden()
        .child(row)
        .with_animation(id, Animation::new(FOLD), move |d, delta| {
            // Eased as a message folds in a thread: the same both ways.
            let eased = super::reading::ease_in_out(delta);
            let shown = if open { eased } else { 1. - eased };
            // The text fades well before the row gets thin, so no slivers show.
            d.h(dp(height * shown)).opacity(shown.powi(3))
        })
        .into_any_element()
}

/// The arrow after a section's title or a label with labels inside: down when open,
/// pointing at the name when folded, turning between the two while its rows fold (`moving`,
/// the fold's id), as a message's arrow turns in a thread.
pub(super) fn fold_chevron(
    arrow: gpui::Svg,
    open: bool,
    moving: Option<(&'static str, usize)>,
) -> AnyElement {
    // A quarter turn back from down is right.
    let turned = |shown: f32| {
        gpui::Transformation::rotate(gpui::radians(-(1. - shown) * std::f32::consts::FRAC_PI_2))
    };
    match moving {
        Some(id) => arrow
            .with_animation(id, Animation::new(FOLD), move |arrow, delta| {
                let eased = super::reading::ease_in_out(delta);
                arrow.with_transformation(turned(if open { eased } else { 1. - eased }))
            })
            .into_any_element(),
        None => arrow
            .with_transformation(turned(if open { 1. } else { 0. }))
            .into_any_element(),
    }
}

/// The download note's height above the footer (`downloading`).
const DOWNLOADING_H: f32 = 40.;

/// How far in a nested label's row starts, for each label it is under.
pub(super) const LABEL_INDENT: f32 = 16.;
/// The arrow after a label with labels under it, as after a section's title.
pub(super) const FOLD_ARROW: f32 = 11.;

/// As `nav`, `indent` further in (a nested label), with `after` just after its words (the
/// arrow that folds the labels under it).
#[allow(clippy::too_many_arguments)]
pub(super) fn nav_in(
    t: &Theme,
    name: &str,
    label: &str,
    count: Option<String>,
    selected: bool,
    tint: Option<Hsla>,
    indent: f32,
    after: Option<AnyElement>,
) -> Div {
    let hover = t.hover;
    div()
        .flex()
        .items_center()
        .gap(dp(10.))
        .pl(dp(10. + indent))
        .pr(dp(10.))
        .h(dp(NAV_ROW))
        .flex_none()
        .rounded(dp(NAV_RADIUS))
        .cursor_pointer()
        .when(selected, |d| {
            d.relative()
                .font_weight(FontWeight::MEDIUM)
                .child(active_pill(t))
        })
        .when(!selected, |d| d.hover(move |s| s.bg(hover)))
        .child(icon(
            name,
            16.,
            tint.unwrap_or(if selected { t.violet } else { t.text2 }),
        ))
        .child(
            div()
                .flex_1()
                .min_w(dp(0.))
                .flex()
                .items_center()
                .gap(dp(4.))
                .text_color(if selected { t.text } else { t.text2 })
                // A long name (some languages' "All inboxes") ends in … within the row.
                .child(
                    div()
                        .min_w(dp(0.))
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .child(label.to_string()),
                )
                .children(after),
        )
        // The open one's icon and count in the accent, on its tint (the Figma kit's NavItem).
        .children(count.map(|n| mono(n, if selected { t.violet } else { t.text3 })))
}

/// Laid over a row: once `armed`, scrolls `handle` so the row is in view, at least `top`
/// below the top (what a fade covers there).
pub(super) fn reveal(
    handle: gpui::ScrollHandle,
    armed: std::rc::Rc<std::cell::Cell<bool>>,
    top: f32,
) -> impl IntoElement {
    gpui::canvas(
        move |bounds, window, _| {
            if !armed.replace(false) {
                return;
            }
            let view = handle.bounds();
            // `top` is design points; the bounds are on the screen.
            let above = f32::from(view.top()) + top * crate::ui::zoom() - f32::from(bounds.top());
            let below = f32::from(bounds.bottom()) - f32::from(view.bottom());
            let shift = if above > 0. {
                above
            } else if below > 0. {
                -below
            } else {
                return;
            };
            let offset = handle.offset();
            handle.set_offset(gpui::point(offset.x, offset.y + px(shift)));
            window.refresh();
        },
        |_, _, _, _| {},
    )
    .absolute()
    .inset_0()
}

/// What is behind the sidebar's open row.
pub(super) fn active_pill(t: &Theme) -> impl IntoElement {
    // The accent's tint (Figma's `surface/selected`) at the sidebar's own see-through, so
    // the desktop's blur still shows behind it.
    crate::erase::glass(NAV_RADIUS, t.sidebar, t.selected, t.sidebar.a)
}

/// An account row's unread count, on a small pill.
/// The room an account row has for its address, or a label row for its name: the
/// sidebar, less its padding, the avatar (a label's icon is 2pt narrower), the gaps and
/// the count.
fn label_room(sidebar: f32, count: Option<&str>, cx: &App) -> f32 {
    let count = count.map_or(0., |n| text_width(n, 11., crate::theme::MONO, cx) + 10.);
    sidebar - 2. * 12. - 2. * 10. - 18. - 10. - count
}

/// The text, cut with "…" so that it fits `room` (13 pt, the sidebar's size).
pub(super) fn fit(text: &str, room: f32, cx: &App) -> String {
    fit_at(text, room, 13., cx)
}

/// `text` on one line in `room` points at `size`: whole when it fits, else cut at a
/// character and ended with "…". The cut is found by halving, so a long preview is
/// measured a few times rather than once per character.
pub(super) fn fit_at(text: &str, room: f32, size: f32, cx: &App) -> String {
    fit_by(text, room, |s| text_width(s, size, crate::theme::SANS, cx))
}

/// As `fit_at`, with `width` measuring the text.
pub(super) fn fit_by(text: &str, room: f32, width: impl Fn(&str) -> f32) -> String {
    if width(text) <= room {
        return text.to_string();
    }
    let chars: Vec<char> = text.chars().collect();
    let shown = |n: usize| format!("{}…", chars[..n].iter().collect::<String>().trim_end());
    // The most characters that still fit with the ellipsis: `lo` fits, `hi` does not.
    let (mut lo, mut hi) = (0, chars.len());
    while hi - lo > 1 {
        let mid = (lo + hi) / 2;
        if width(&shown(mid)) <= room {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    if lo == 0 && width(&shown(0)) > room {
        return "…".to_string();
    }
    shown(lo)
}

#[cfg(test)]
mod tests {
    use super::fit_by;

    /// Every character 1pt wide, the ellipsis too.
    fn width(s: &str) -> f32 {
        s.chars().count() as f32
    }

    #[test]
    fn a_name_shows_more_as_its_room_grows() {
        let name = "Health + Fitness/Grangers Gym";
        assert_eq!(fit_by(name, 10., width), "Health +…");
        assert_eq!(fit_by(name, 20., width), "Health + Fitness/Gr…");
        assert_eq!(fit_by(name, 40., width), name);
    }
}
