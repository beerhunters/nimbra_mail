//! Menus and the other small pop-ups (the Undo pill, notices). Each is a window of its own,
//! so it can lie over the email, which is a native view above everything GPUI draws.

use super::*;

/// What the reading pane's ⋯ menu can do (what the toolbar leaves out).
#[derive(Clone, Copy, PartialEq)]
pub(super) enum MoreAction {
    ToggleOriginal,
    /// Hide or show the conversation's images in the reader (`flip_open_images`).
    ToggleImages,
    /// Mark as read or unread, whichever the thread is not (`toggle_unread`).
    ToggleRead,
    /// The Snooze menu with "Only if nobody replies" on (`open_remind_menu`).
    Remind,
    /// The whole conversation (a single message with its full headers).
    Print,
    PrintMessage,
    /// The message as it arrived, attached to a new one (`ComposeKind::ForwardAsAttachment`).
    ForwardAsAttachment,
    OpenInGmail,
    Spam,
    Block,
}

/// What a row's right-click menu can do.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum RowAction {
    MarkRead,
    MarkUnread,
    Star,
    Unstar,
    Done,
    MoveToInbox,
    Trash,
    DeleteForever,
    ReportSpam,
    OpenInGmail,
    CreateRule,
    CreateEvent,
    /// Searches for mail related to the thread (`finder::Related`).
    Find(super::finder::Related),
}

impl RowAction {
    /// Icon and label for the menu.
    pub(super) fn label(self) -> (&'static str, SharedString) {
        match self {
            RowAction::MarkRead => ("mail-open", t!("actions-menu-mark-read")),
            RowAction::MarkUnread => ("mail-dot", t!("actions-menu-mark-unread")),
            RowAction::Star => ("star", t!("actions-menu-star")),
            RowAction::Unstar => ("star-minus", t!("actions-menu-unstar")),
            RowAction::Done => ("done", t!("actions-menu-mark-done")),
            RowAction::MoveToInbox => ("inbox", t!("actions-menu-move-to-inbox")),
            RowAction::Trash => ("trash", t!("actions-menu-move-to-trash")),
            RowAction::DeleteForever => ("trash", t!("actions-menu-delete-forever")),
            RowAction::ReportSpam => ("ban", t!("actions-menu-report-spam")),
            RowAction::OpenInGmail => ("link", t!("actions-menu-open-in-gmail")),
            RowAction::CreateRule => ("folder-input", "Создать правило…".into()),
            RowAction::CreateEvent => ("calendar", "Создать встречу…".into()),
            RowAction::Find(related) => (related_icon(related), t!("actions-menu-find-subject")),
        }
    }
}

/// The icon of a Find Related item, in the menu and the command palette.
pub(super) fn related_icon(related: super::finder::Related) -> &'static str {
    match related {
        super::finder::Related::From => "search",
        super::finder::Related::With => "users",
        super::finder::Related::Subject => "file-text",
    }
}

/// A small menu dropped from the reading toolbar.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Menu {
    Labels,
    More,
    /// Which account a new message is from (the composer's From).
    From,
    /// Inbox, a label or Spam, for the open thread.
    MoveTo,
    /// Edit a label, make one inside it (Gmail's), or delete it (right-click in the
    /// sidebar), by index.
    Label(usize),
    /// Delete a label of every account's (under All inboxes), by index in `every_labels`.
    EveryLabel(usize),
    /// The right-click menu of a row in the list (by index into the loaded threads).
    Row(usize),
    /// The right-click menu of a mailbox in the sidebar: hide it, or reset its section.
    Mailbox(View),
    /// The right-click menu of a section's "4 hidden" row: show one of them again, all of
    /// them, or Settings › Appearance › Sidebar.
    Hidden(&'static str),
    /// The From account's signatures, from the handle above the composer's signature.
    Signature,
    /// Right-click on the reader's text: Copy (`copy_from` says which reader).
    Copy,
}

/// What an item of the signature menu does.
#[derive(Clone, PartialEq)]
pub(super) enum SignatureChoice {
    Use(String),
    /// The saved signature again, in place of the one edited for this message.
    Reset(String),
    None,
    /// Settings › Composing, on the account's signatures.
    Edit,
}

pub(super) const MENU_WIDTH: f32 = 220.;

/// The notices at the bottom of the main window (Undo, a message, an update's progress) are
/// drawn in the main window itself on Linux, and in a pop-up window of their own elsewhere.
/// A Linux compositor blurs and dims what is behind a window across all of its rectangle
/// (Hyprland by default, picom often), and an X11 window cannot opt out: a pop-up's
/// see-through round corners showed as dark squares. In the main window they are drawn over
/// the app like the floating sidebar, and the emails, native views above the app, leave a
/// hole for them (`Nimbra::notice_holes`).
pub(super) const NOTICES_IN_WINDOW: bool = !POPUP_OWN_SHADOW;

/// A notice at the bottom of the main window: in a pop-up window of its own, or drawn in the
/// main window (`NOTICES_IN_WINDOW`).
pub(super) enum Floating<V: 'static> {
    Window(gpui::WindowHandle<V>),
    /// Drawn `size` (design points) at the bottom centre of the window's mail area, `above`
    /// its bottom edge (`Nimbra::inline_notices`).
    Inline {
        view: gpui::Entity<V>,
        size: (f32, f32),
        above: f32,
    },
}

impl<V: 'static + Render> Floating<V> {
    /// Changes the notice, wherever it is; `None` once its window has gone.
    pub(super) fn update<R>(
        &self,
        cx: &mut App,
        change: impl FnOnce(&mut V, &mut Context<V>) -> R,
    ) -> Option<R> {
        match self {
            Floating::Window(handle) => handle.update(cx, |view, _, cx| change(view, cx)).ok(),
            Floating::Inline { view, .. } => Some(view.update(cx, change)),
        }
    }

    pub(super) fn read<'a>(&self, cx: &'a App) -> Option<&'a V> {
        match self {
            Floating::Window(handle) => handle.read(cx).ok(),
            Floating::Inline { view, .. } => Some(view.read(cx)),
        }
    }

    /// Puts it away: a window fades out first (`remove_popup`); one drawn in the main window
    /// goes with the next frame.
    pub(super) fn remove(self, cx: &mut App) {
        if let Floating::Window(handle) = self {
            remove_popup(handle, cx);
        }
    }

    /// Where it is drawn in the main window, in design points (`viewport` the window's
    /// size, `left` where the mail area starts): `None` for one in a window of its own.
    pub(super) fn inline_bounds(&self, viewport: (f32, f32), left: f32) -> Option<Bounds4> {
        let Floating::Inline { size, above, .. } = self else {
            return None;
        };
        Some((
            left + (viewport.0 - left - size.0) / 2.,
            viewport.1 - above - size.1,
            size.0,
            size.1,
        ))
    }

    /// The view drawn in the main window, if it is drawn there.
    pub(super) fn inline_view(&self) -> Option<gpui::AnyView> {
        match self {
            Floating::Inline { view, .. } => Some(view.clone().into()),
            Floating::Window(_) => None,
        }
    }
}

/// Left, top, width and height, in design points.
pub(super) type Bounds4 = (f32, f32, f32, f32);

/// Shows the view `build` makes as a notice of `size` (design points), `above` the bottom
/// of the main window's mail area: in the main window on Linux (`NOTICES_IN_WINDOW`), else in
/// a pop-up window at `bounds` (screen) on `display`, set up by `enter`.
pub(super) fn open_notice<V: 'static + Render>(
    cx: &mut App,
    inline: Option<((f32, f32), f32)>,
    bounds: gpui::Bounds<gpui::Pixels>,
    display: Option<gpui::DisplayId>,
    enter: impl FnOnce(&gpui::Window),
    build: impl FnOnce(Option<&mut gpui::Window>, &mut App) -> gpui::Entity<V>,
) -> Option<Floating<V>> {
    if let Some((size, above)) = inline.filter(|_| NOTICES_IN_WINDOW) {
        let view = build(None, cx);
        return Some(Floating::Inline { view, size, above });
    }
    if crate::popup::held_back() {
        return None;
    }
    crate::popup::open(cx, bounds, display, false, false, |window, cx| {
        enter(window);
        build(Some(window), cx)
    })
    .ok()
    .map(Floating::Window)
}

/// Closes one of the small pop-up windows (a menu, the Undo or notice pill), once it has
/// faded out.
pub(super) fn remove_popup<V: 'static>(handle: gpui::WindowHandle<V>, cx: &mut App) {
    // It fades out first (`popup::leave`), then goes. A window busy with its own button's
    // click (Undo, Restart) cannot be reached now: it fades as soon as that is over.
    let faded = handle
        .update(cx, |_, window, _| crate::popup::leave(window))
        .is_ok();
    cx.spawn(async move |cx| {
        if !faded {
            handle
                .update(cx, |_, window, _| crate::popup::leave(window))
                .ok();
        }
        cx.background_executor()
            .timer(std::time::Duration::from_secs_f64(crate::popup::FADE))
            .await;
        handle
            .update(cx, |_, window, _| window.remove_window())
            .ok();
    })
    .detach();
}

/// What a menu row has beside its label: the card's border (1) and padding (6) and the row's
/// padding (10) on each side, and the icon (16) with its gap (10).
pub(super) const MENU_ROW_CHROME: f32 = 2. * (1. + 6. + 10.) + 16. + 10.;

/// Pop-up windows draw their card's shadow themselves, in a see-through margin, only where
/// the window server leaves a see-through window alone (macOS, Windows). A Linux compositor
/// may blur what is behind every window, or shadow its whole rectangle (Hyprland does both
/// by default, picom often): the margin would show there as a box around the card. So on
/// Linux the window is the card, and any shadow is the compositor's.
pub(super) const POPUP_OWN_SHADOW: bool = cfg!(any(target_os = "macos", target_os = "windows"));

/// Transparent space around the menu inside its window, so its shadow is not cut off.
pub(super) const MENU_MARGIN: f32 = if POPUP_OWN_SHADOW { 28. } else { 0. };

/// The shadow of a pop-up window's card (menus, the Undo and notice pills), none on Linux
/// (`POPUP_OWN_SHADOW`). It has to fade out inside the window's margin: GPUI draws a shadow
/// out to 3 times its blur, and what reaches the window's edge is cut off there, which
/// shows as a box around the card.
pub(super) fn popup_shadows(t: &Theme) -> Vec<gpui::BoxShadow> {
    if POPUP_OWN_SHADOW {
        vec![shadow(
            t.shadow,
            POPUP_SHADOW.0,
            POPUP_SHADOW.1,
            POPUP_SHADOW.2,
        )]
    } else {
        Vec::new()
    }
}

/// Offset down, blur, spread.
pub(super) const POPUP_SHADOW: (f32, f32, f32) = (4., 8., -2.);

/// One account in a list of accounts to pick from (the composer's From, Settings ›
/// Composing's account field).
pub(super) struct AccountChoice {
    pub(super) id: String,
    pub(super) email: String,
    pub(super) photo: Option<Arc<gpui::Image>>,
    /// The one picked now, which has a check.
    pub(super) on: bool,
}

/// How far the photo sits in from the composer's From button's left edge (its padding):
/// 3 more than the 4 that would start it where the fields' values do, as a recipient's
/// sits in its chip (border and padding).
pub(super) const FROM_PHOTO_INSET: f32 = 7.;

/// The height of a row in a list of accounts.
pub(super) const ACCOUNT_ROW: f32 = 40.;

/// What a list of accounts has around its rows, top and bottom: the card's border (1) and
/// padding (4) on each side.
pub(super) const ACCOUNT_LIST_CHROME: f32 = 2. * (1. + 4.);

/// A row of the composer's From menu (`from_choices`, in the same order).
pub(super) enum FromRow {
    /// An account: its photo and address.
    Account {
        email: String,
        photo: Option<Arc<gpui::Image>>,
        on: bool,
    },
    /// One of its aliases, under it: the address, lined up with the account's, and the
    /// name it is sent with.
    Alias {
        address: String,
        name: String,
        on: bool,
    },
    /// "Edit addresses…": Settings › Composing.
    Edit,
}

/// What a row of the From menu picks: an account's own address (`alias` `None`) or one of
/// its aliases, or Settings.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum FromChoice {
    Address {
        account: String,
        alias: Option<mail::Person>,
    },
    Edit,
}

/// The From menu's choices: each account (id, address, aliases), then its aliases, and
/// "Edit addresses…" last.
pub(super) fn from_choices(
    accounts: &[(String, String, Vec<crate::settings::Alias>)],
) -> Vec<FromChoice> {
    let mut choices = Vec::new();
    for (id, _, aliases) in accounts {
        choices.push(FromChoice::Address {
            account: id.clone(),
            alias: None,
        });
        choices.extend(aliases.iter().map(|alias| FromChoice::Address {
            account: id.clone(),
            alias: Some(super::composer::alias_person(alias)),
        }));
    }
    choices.push(FromChoice::Edit);
    choices
}

/// The height of a row of the From menu, and of the hairline between its accounts.
const FROM_ROW: f32 = 32.;
const FROM_DIVIDER: f32 = 9.;

/// What a From row has beside its address (and an alias's name, with its gap of 10): the
/// card's border (1) and padding (6) and the row's padding (10) on each side, the photo
/// (18) and the check (16) with their gaps (10).
const FROM_ROW_CHROME: f32 = 2. * (1. + 6. + 10.) + 18. + 10. + 16. + 10.;

/// How far a From row's photo sits in from the menu's left edge: the card's border (1) and
/// padding (6) and the row's padding (10).
const FROM_ROW_INSET: f32 = 1. + 6. + 10.;

/// Whether a hairline goes above the From row `index`: before every account but the first,
/// and before "Edit addresses…".
fn divider_before(rows: &[FromRow], index: usize) -> bool {
    index > 0
        && matches!(
            rows.get(index),
            Some(FromRow::Account { .. } | FromRow::Edit)
        )
}

/// Where each menu's button is drawn, by window (a conversation's own window has the same
/// toolbar): left, bottom and right, in the window's points.
pub(super) type Anchors =
    std::rc::Rc<std::cell::RefCell<HashMap<(gpui::WindowId, Menu), (f32, f32, f32)>>>;

/// An invisible layer over a button that records where it is drawn, for `menu` to open
/// under it (`menu_anchors`).
pub(super) fn anchor_for(anchors: &Anchors, menu: Menu) -> impl IntoElement {
    let anchors = anchors.clone();
    gpui::canvas(
        move |bounds, window, _| {
            anchors.borrow_mut().insert(
                (window.window_handle().window_id(), menu),
                (
                    from_screen(bounds.left()),
                    from_screen(bounds.bottom()),
                    from_screen(bounds.right()),
                ),
            );
        },
        |_, _, _, _| {},
    )
    .absolute()
    .inset_0()
}

/// An account's photo, or its initial on its tone when it has none.
pub(super) fn account_face(email: &str, photo: Option<&Arc<gpui::Image>>, size: f32) -> AnyElement {
    let initials = email
        .chars()
        .next()
        .map(|c| c.to_uppercase().to_string())
        .unwrap_or_default();
    match photo {
        Some(photo) => me_avatar(Some(photo), &initials, size),
        None => avatar(crate::data::tone_for(email), &initials, size).into_any_element(),
    }
}

/// An account pill, as Search's row of accounts draws them: its face (an account's photo,
/// or `every_accounts_face`) and its label, on surface/selected while picked. The caller
/// adds what a click does.
pub(super) fn account_pill(
    t: &Theme,
    id: impl Into<gpui::ElementId>,
    on: bool,
    face: AnyElement,
    label: SharedString,
) -> Stateful<Div> {
    let hover = t.hover;
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .gap(dp(6.))
        .h(dp(26.))
        .pl(dp(4.))
        .pr(dp(10.))
        .rounded_full()
        .border_1()
        .cursor_pointer()
        .when(on, |d| d.bg(t.selected).border_color(t.selected))
        .when(!on, |d| {
            d.border_color(t.border).hover(move |s| s.bg(hover))
        })
        .press(t)
        .child(face)
        .child(
            div()
                .text_size(dp(12.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(if on { t.text } else { t.text2 })
                .child(label),
        )
}

impl Nimbra {
    /// A row of account pills on one line, scrolled sideways (a trackpad's swipe, or click
    /// and drag, as a mouse has no sideways wheel); the pills fade out under an edge that
    /// has more past it, rather than being cut off there. `inset` is the room before the
    /// first and after the last. A pill's click should do nothing when `pill_dragged`.
    pub(super) fn account_pill_row(
        &self,
        t: &Theme,
        id: &'static str,
        scroll: &gpui::ScrollHandle,
        inset: f32,
        pills: Vec<Stateful<Div>>,
        cx: &mut Context<Self>,
    ) -> Div {
        let offset = from_screen(-scroll.offset().x);
        let max = from_screen(scroll.max_offset().x);
        let raised = t.raised;
        let edge = move |left: bool| {
            let clear = Hsla { a: 0., ..raised };
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .w(dp(40.))
                .when(left, |d| d.left_0().bg(gradient(90., raised, clear)))
                .when(!left, |d| d.right_0().bg(gradient(270., raised, clear)))
        };
        let dragging = self
            .pill_drag
            .as_ref()
            .is_some_and(|(row, drag)| *row == id && drag.moved);
        let (down, moving) = (scroll.clone(), scroll.clone());
        div()
            .relative()
            .child(
                div()
                    .id(id)
                    .flex()
                    .items_center()
                    .gap(dp(6.))
                    .px(dp(inset))
                    .overflow_x_scroll()
                    .track_scroll(scroll)
                    .when(dragging, |d| d.cursor(gpui::CursorStyle::ClosedHand))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, event: &gpui::MouseDownEvent, _, _| {
                            this.pill_dragged = false;
                            this.pill_drag = Some((
                                id,
                                crate::drag_scroll::DragScroll::start(event.position.x, &down),
                            ));
                        }),
                    )
                    .on_mouse_move(
                        cx.listener(move |this, event: &gpui::MouseMoveEvent, _, cx| {
                            if event.pressed_button != Some(MouseButton::Left) {
                                this.pill_drag = None;
                                return;
                            }
                            if let Some((row, drag)) = &mut this.pill_drag
                                && *row == id
                            {
                                let moved = drag.follow(event.position.x, &moving);
                                this.pill_dragged |= drag.moved;
                                if moved || drag.moved {
                                    cx.notify();
                                }
                            }
                        }),
                    )
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            this.pill_drag = None;
                            cx.notify();
                        }),
                    )
                    .on_mouse_up_out(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            this.pill_drag = None;
                            cx.notify();
                        }),
                    )
                    // The edges follow the scrolling. A sideways swipe is the row's alone
                    // (GPUI scrolls the row first): nothing under it takes the swipe's small
                    // vertical part.
                    .on_scroll(cx.listener(|_, event: &gpui::ScrollEvent, window, cx| {
                        let delta = event.delta.pixel_delta(window.line_height());
                        if delta.x.abs() > delta.y.abs() {
                            cx.stop_propagation();
                        }
                        cx.notify();
                    }))
                    .children(pills),
            )
            .when(offset > 0.5, |d| d.child(edge(true)))
            .when(max - offset > 0.5, |d| d.child(edge(false)))
    }
}

/// "All accounts"' face in an account pill: the mail glyph, in an avatar's place.
pub(super) fn every_accounts_face(t: &Theme) -> AnyElement {
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(dp(18.))
        .child(icon("mail", 13., t.text2))
        .into_any_element()
}

/// A row in a list of accounts: its photo, its address, and a check on the one picked. The
/// caller adds what a click does.
pub(super) fn account_row(
    t: &Theme,
    id: impl Into<gpui::ElementId>,
    account: &AccountChoice,
) -> Stateful<Div> {
    let hover = t.hover;
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .gap(dp(10.))
        .h(dp(ACCOUNT_ROW))
        .px(dp(8.))
        .rounded(dp(7.))
        .cursor_pointer()
        .press(t)
        .child(account_face(&account.email, account.photo.as_ref(), 24.))
        .child(
            div()
                .flex_1()
                .min_w(dp(0.))
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .child(account.email.clone()),
        )
        .when(account.on, |d| d.child(icon("done", 14., t.violet)))
        .hover(move |s| s.bg(hover))
}

/// The card a list of accounts sits on, inside its pop-up window's margin. A list taller
/// than its window scrolls, by `scroll`.
pub(super) fn account_list(
    t: &Theme,
    scroll: &gpui::ScrollHandle,
    rows: impl IntoIterator<Item = Stateful<Div>>,
) -> Div {
    div()
        .size_full()
        .p(dp(MENU_MARGIN))
        .font_family(crate::theme::SANS)
        .text_size(dp(13.))
        .line_height(dp(18.))
        .text_color(t.text)
        .child(
            div()
                .size_full()
                .flex()
                .flex_col()
                .p(dp(4.))
                .rounded(dp(10.))
                .bg(t.raised)
                .border_1()
                .border_color(t.border_strong)
                .shadow(popup_shadows(t))
                .overflow_hidden()
                .child(
                    div()
                        .id("list-rows")
                        .size_full()
                        .flex()
                        .flex_col()
                        .overflow_y_scroll()
                        .track_scroll(scroll)
                        .children(rows),
                ),
        )
}

/// A toolbar menu, shown in a small window of its own (see `Nimbra::toggle_menu`).
pub(super) struct MenuPopup {
    /// Drawn in the main window (`NOTICES_IN_WINDOW`), not in a window of its own.
    pub(super) inline: bool,
    pub(super) owner: gpui::WeakEntity<Nimbra>,
    pub(super) menu: Menu,
    pub(super) items: Vec<(&'static str, SharedString, Hsla)>,
    /// The composer's From: the accounts and their aliases, drawn in place of `items`.
    pub(super) from: Vec<FromRow>,
    /// False for a menu that only carries a message (no labels yet).
    pub(super) enabled: bool,
    pub(super) dark: bool,
    pub(super) was_active: bool,
    pub(super) opened: std::time::Instant,
    pub(super) _activation: gpui::Subscription,
    /// The row ↑ and ↓ are on, if they were pressed.
    pub(super) active: Option<usize>,
    /// Labels and Move to, with labels: a search over them, as a tree.
    pub(super) picker: Option<Picker>,
    /// The keys, while it is open: ↑ and ↓ move, Return or Space picks, Esc closes. A
    /// pop-up never has the keyboard itself, so they are taken on their way to the window
    /// that has it, before its own keys (Esc would close the composer too).
    pub(super) _keys: gpui::Subscription,
}

/// The labels of the Labels and Move to menus: the first items, as the sidebar's tree,
/// narrowed by what is typed in its search. The items after them always show.
pub(super) struct Picker {
    pub(super) tree: Vec<PickLabel>,
    /// The first item that is not a label.
    pub(super) rest: usize,
    pub(super) search: Entity<crate::input::TextInput>,
    /// The labels whose labels inside show, by item.
    pub(super) open: HashSet<usize>,
    pub(super) scroll: gpui::ScrollHandle,
    /// The menu's width, which its rows' names are cut to.
    pub(super) width: f32,
    pub(super) _typing: gpui::Subscription,
}

/// How many labels the picker shows before its list scrolls.
const PICK_ROWS: usize = 8;
/// A plain menu row's height: its padding (7) and line (18).
const MENU_ROW: f32 = 32.;
/// The widest the picker grows for its labels' names.
const PICK_WIDTH: f32 = 320.;

/// Where an update's progress is shown: over the main window's `frame`, in its look, and
/// as big as the notice that takes its place when the update is ready.
#[derive(Clone, Copy, PartialEq)]
pub(super) struct UpdatePlace {
    pub(super) frame: gpui::Bounds<gpui::Pixels>,
    pub(super) dark: bool,
    pub(super) size: (f32, f32),
}

impl UpdatePlace {
    /// Whether the card at `before` still fits `now`: the window may have moved, but a
    /// child window moves with it. Only a window of another size, or another look, needs a
    /// card of its own. Closing and opening it again at each step of a drag made it shake.
    pub(super) fn holds(before: Option<Self>, now: Option<Self>) -> bool {
        match (before, now) {
            (Some(a), Some(b)) => {
                a.frame.size == b.frame.size && a.dark == b.dark && a.size == b.size
            }
            (a, b) => a.is_none() && b.is_none(),
        }
    }
}

/// What the card at the bottom of the window shows: a new version on its way in, or an
/// account's mail coming down for the first time (`first_sync.rs`).
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Pill {
    Update(crate::update::Progress),
    /// The service's name ("Gmail"), if it has one to show, and the conversations kept
    /// so far.
    FirstSync {
        service: Option<&'static str>,
        threads: u64,
    },
    /// An account held back by its mail service's limit (`first_sync::cool_down`): its
    /// address, the time left (`4:07`; none once it is being checked again), and how much
    /// of the wait is over.
    Cooldown {
        account: String,
        left: Option<String>,
        done: f32,
    },
}

impl Pill {
    /// The same kind of thing at the same stage (only its amount moved on).
    fn same_stage(&self, other: &Pill) -> bool {
        match (self, other) {
            (Pill::Update(a), Pill::Update(b)) => {
                std::mem::discriminant(&a.stage) == std::mem::discriminant(&b.stage)
            }
            (Pill::FirstSync { .. }, Pill::FirstSync { .. }) => true,
            (Pill::Cooldown { .. }, Pill::Cooldown { .. }) => true,
            _ => false,
        }
    }
}

/// A new version on its way in, or a first sync: what is happening and a bar, at the
/// bottom of the window until it is done (see `Nimbra::sync_update_window`).
pub(super) struct UpdatePill {
    pub(super) owner: gpui::WeakEntity<Nimbra>,
    pub(super) progress: Pill,
    pub(super) dark: bool,
    /// What it said before it moved on to another stage, fading out over it (`show`).
    pub(super) previous: Option<Pill>,
    /// How many times it moved on, so each fade is an animation of its own.
    pub(super) changes: u64,
    /// When it opened: the checking bar moves by this clock, so it carries on unbroken
    /// while it fades out (an animation of its own would start over in the fading layer).
    pub(super) opened: std::time::Instant,
}

/// How long the card's content takes to fade from one stage to the next.
const UPDATE_FADE: Duration = Duration::from_millis(240);

impl UpdatePill {
    pub(super) fn new(owner: gpui::WeakEntity<Nimbra>, progress: Pill, dark: bool) -> Self {
        Self {
            owner,
            progress,
            dark,
            previous: None,
            changes: 0,
            opened: std::time::Instant::now(),
        }
    }

    /// Shows `progress`. Moving on to another stage (checking to up to date, downloading
    /// to ready), what it said fades out over the new one; a download only counts up.
    pub(super) fn show(&mut self, progress: Pill, cx: &mut Context<Self>) {
        let moved_on = !progress.same_stage(&self.progress);
        if moved_on {
            self.previous = Some(std::mem::replace(&mut self.progress, progress));
            self.changes += 1;
            let change = self.changes;
            // Gone once faded, so it never sits over the new one's Restart button.
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(UPDATE_FADE).await;
                this.update(cx, |this, cx| {
                    if this.changes == change {
                        this.previous = None;
                        cx.notify();
                    }
                })
                .ok();
            })
            .detach();
        } else {
            self.progress = progress;
        }
        cx.notify();
    }
}

impl Render for UpdatePill {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Every window draws at the interface zoom.
        crate::ui::apply_zoom(window);
        let progress = self.progress.clone();
        let now = self.card(&progress, window, cx);
        let Some(previous) = self.previous.clone() else {
            return now;
        };
        // The new stage underneath, whole; the old one over it, fading out.
        let before = self.card(&previous, window, cx);
        div()
            .size_full()
            .relative()
            .child(div().absolute().inset_0().child(now))
            .child(div().absolute().inset_0().child(before).with_animation(
                gpui::ElementId::NamedInteger("update-fade".into(), self.changes),
                gpui::Animation::new(UPDATE_FADE).with_easing(gpui::ease_in_out),
                |layer, delta| layer.opacity(1. - delta),
            ))
            .into_any_element()
    }
}

impl UpdatePill {
    /// The card as it is at `pill`.
    fn card(&self, pill: &Pill, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        use crate::update::Stage;
        let t = Theme::of(self.dark);
        // A first sync has no end it knows: the bar goes back and forth as a check does.
        let progress = match pill {
            Pill::Update(progress) => progress,
            Pill::FirstSync { service, threads } => {
                let amount = match threads {
                    0 => String::new(),
                    n => t!("actions-menu-first-sync-count", n = *n).to_string(),
                };
                let title = match service {
                    Some(service) => t!("actions-menu-first-sync", service = *service),
                    None => t!("actions-menu-first-sync-mail"),
                };
                return self.bar_card(&t, title.to_string(), amount, None, window);
            }
            Pill::Cooldown {
                account,
                left,
                done,
            } => {
                let title = t!("app-cooldown-card", account = account.as_str()).to_string();
                let amount = match left {
                    Some(time) => t!("app-cooldown-left", time = time.as_str()),
                    None => t!("app-cooldown-now"),
                };
                return self.bar_card(&t, title, amount.to_string(), Some(*done), window);
            }
        };
        let version = &progress.version;
        let frame = div()
            .size_full()
            .p(dp(MENU_MARGIN))
            .font_family(crate::theme::SANS)
            .text_size(dp(13.))
            .line_height(dp(18.))
            .text_color(t.text);
        let card = div()
            .size_full()
            .flex()
            .rounded(dp(12.))
            .bg(t.raised)
            .border_1()
            .border_color(t.border_strong)
            .shadow(popup_shadows(&t));
        // Asked for, and there is nothing newer: the same card says so, with the check
        // Settings shows beside Nimbra as the default mail app, and goes by itself.
        if progress.stage == Stage::Current {
            return frame
                .child(
                    card.items_center()
                        .gap(dp(10.))
                        .pl(dp(toast::LEFT))
                        .pr(dp(toast::LEFT))
                        .child(
                            div()
                                .flex()
                                .flex_none()
                                .items_center()
                                .justify_center()
                                .size(dp(18.))
                                .rounded_full()
                                .bg(t.mint)
                                .child(icon("done", 11., t.surface)),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w(dp(0.))
                                .whitespace_nowrap()
                                .overflow_hidden()
                                .text_ellipsis()
                                .text_size(dp(toast::FONT))
                                .line_height(dp(toast::LINE))
                                .child(system_events::up_to_date_text()),
                        )
                        .child(
                            div()
                                .flex_none()
                                .text_color(t.text3)
                                .child(t!("actions-menu-version", version = version)),
                        ),
                )
                .into_any_element();
        }
        // Ready: the same card says so, laid out as a notice with its Restart button. On
        // Linux a newer version the system can install says so the same way, with Update.
        if matches!(progress.stage, Stage::Ready | Stage::Available) {
            let owner = self.owner.clone();
            let ready = progress.stage == Stage::Ready;
            return frame
                .child(
                    card.items_center()
                        .justify_between()
                        .gap(dp(toast::GAP))
                        .pl(dp(toast::LEFT))
                        .pr(dp(toast::RIGHT))
                        .child(
                            div()
                                .flex_1()
                                .min_w(dp(0.))
                                .whitespace_nowrap()
                                .overflow_hidden()
                                .text_ellipsis()
                                .text_size(dp(toast::FONT))
                                .line_height(dp(toast::LINE))
                                .child(if ready {
                                    system_events::update_notice(version)
                                } else {
                                    system_events::available_notice(version)
                                }),
                        )
                        .child(
                            button(
                                &t,
                                ButtonKind::Primary,
                                &if ready {
                                    t!("actions-menu-restart")
                                } else {
                                    t!("actions-menu-update")
                                },
                                None,
                            )
                            .id("restart-to-update")
                            .justify_center()
                            .flex_none()
                            .w(dp(toast::DISMISS.0))
                            .h(dp(toast::DISMISS.1))
                            .press_soft()
                            .on_click(cx.listener(
                                move |_, _, _, cx| {
                                    owner
                                        .update(cx, |owner, cx| {
                                            if ready {
                                                owner.restart_to_update(cx)
                                            } else {
                                                owner.install_update(cx)
                                            }
                                        })
                                        .ok();
                                },
                            )),
                        ),
                )
                .into_any_element();
        }
        let (label, amount) = match progress.stage {
            Stage::Downloading { done, total } => (
                t!("actions-menu-updating", version = version).to_string(),
                match progress.fraction() {
                    Some(f) if total.is_some() => format!("{}%", (f * 100.).floor() as u32),
                    _ => t!(
                        "actions-menu-downloaded",
                        size = format!("{:.1}", done as f64 / (1024. * 1024.))
                    )
                    .to_string(),
                },
            ),
            Stage::Checking => (system_events::checking_text().to_string(), String::new()),
            Stage::Verifying | Stage::Ready | Stage::Available | Stage::Current => (
                t!("actions-menu-checking", version = version).to_string(),
                String::new(),
            ),
        };
        let fraction =
            (progress.stage != Stage::Checking).then(|| progress.fraction().unwrap_or(0.));
        self.bar_card(&t, label, amount, fraction, window)
    }

    /// The card with what is happening, an amount, and a bar: `fraction` of the way, or
    /// none known (a short piece of it goes back and forth).
    fn bar_card(
        &self,
        t: &Theme,
        label: String,
        amount: String,
        fraction: Option<f32>,
        window: &mut Window,
    ) -> AnyElement {
        let frame = div()
            .size_full()
            .p(dp(MENU_MARGIN))
            .font_family(crate::theme::SANS)
            .text_size(dp(13.))
            .line_height(dp(18.))
            .text_color(t.text);
        let card = div()
            .size_full()
            .flex()
            .rounded(dp(12.))
            .bg(t.raised)
            .border_1()
            .border_color(t.border_strong)
            .shadow(popup_shadows(t));
        let bar = if fraction.is_none() {
            const ROUND: f32 = 1.1;
            let delta = (self.opened.elapsed().as_secs_f32() % ROUND) / ROUND;
            // There and back: 0 → 1 → 0 over one round, easing at each end.
            let at = gpui::ease_in_out(1. - (2. * delta - 1.).abs());
            window.request_animation_frame();
            div()
                .absolute()
                .top_0()
                .left(gpui::relative(0.7 * at))
                .h_full()
                .w(gpui::relative(0.3))
                .rounded_full()
                .bg(crate::ui::bar_fill(t))
                .into_any_element()
        } else {
            div()
                .h_full()
                .w(gpui::relative(fraction.unwrap_or(0.)))
                .rounded_full()
                .bg(crate::ui::bar_fill(t))
                .into_any_element()
        };
        frame
            .child(
                card.flex_col()
                    .justify_center()
                    .gap(dp(10.))
                    .px(dp(toast::LEFT))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(dp(12.))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(dp(0.))
                                    .whitespace_nowrap()
                                    .overflow_hidden()
                                    .text_ellipsis()
                                    .child(label),
                            )
                            .child(div().flex_none().text_color(t.text3).child(amount)),
                    )
                    .child(
                        div()
                            .relative()
                            .overflow_hidden()
                            .h(dp(4.))
                            .w_full()
                            .rounded_full()
                            .bg(t.hover)
                            .child(bar),
                    ),
            )
            .into_any_element()
    }
}

/// A short message at the bottom of the window (see `Nimbra::sync_notice_window`).
pub(super) struct NoticeToast {
    pub(super) owner: gpui::WeakEntity<Nimbra>,
    pub(super) toast: Toast,
    pub(super) dark: bool,
}

impl Render for NoticeToast {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Every window draws at the interface zoom.
        crate::ui::apply_zoom(window);
        let t = Theme::of(self.dark);
        let owner = self.owner.clone();
        div()
            .size_full()
            .p(dp(MENU_MARGIN))
            .font_family(crate::theme::SANS)
            .text_size(dp(13.))
            .line_height(dp(18.))
            .text_color(t.text)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(dp(toast::GAP))
                    .size_full()
                    .pl(dp(toast::LEFT))
                    .pr(dp(toast::RIGHT))
                    .rounded(dp(12.))
                    .bg(t.raised)
                    .border_1()
                    .border_color(t.border_strong)
                    .shadow(popup_shadows(&t))
                    // As wide as it was measured, in the lines it was broken into
                    // (`toast::break_lines`), never wrapped again.
                    .child(
                        div()
                            .flex_none()
                            .w(dp(self.toast.text_width))
                            .whitespace_nowrap()
                            .text_size(dp(toast::FONT))
                            .line_height(dp(toast::LINE))
                            .child(self.toast.text.clone()),
                    )
                    .children(self.toast.action.map(|action| {
                        let owner = owner.clone();
                        button(&t, ButtonKind::Primary, &action.label(), None)
                            .id("notice-action")
                            .justify_center()
                            .flex_none()
                            .w(dp(toast::ACTION))
                            .h(dp(toast::DISMISS.1))
                            .mr(dp(toast::ACTION_GAP - toast::GAP))
                            .press_soft()
                            .on_click(cx.listener(move |_, _, _, cx| {
                                owner
                                    .update(cx, |owner, cx| owner.notice_acted(action, cx))
                                    .ok();
                            }))
                    }))
                    .child(
                        button(&t, ButtonKind::Secondary, &t!("actions-menu-dismiss"), None)
                            .id("dismiss-notice")
                            .justify_center()
                            .w(dp(toast::DISMISS.0))
                            .h(dp(toast::DISMISS.1))
                            .press_soft()
                            .on_click(cx.listener(move |_, _, _, cx| {
                                owner
                                    .update(cx, |owner, cx| {
                                        owner.notice = None;
                                        cx.notify();
                                    })
                                    .ok();
                            })),
                    ),
            )
    }
}

/// The "Undo" pill shown after a thread is removed (see `Nimbra::offer_undo`).
pub(super) struct UndoToast {
    pub(super) owner: gpui::WeakEntity<Nimbra>,
    pub(super) label: SharedString,
    pub(super) dark: bool,
    /// How long it can still be undone, shown as a bar filling up (`offer_undo_for`).
    pub(super) countdown: Option<Duration>,
    /// Undo still stops it (a message is on its way once its delay is over).
    pub(super) can_undo: bool,
    /// What happened, in place of `label`, with the bar full (`show_sent`).
    pub(super) sent: Option<SharedString>,
}

impl Render for UndoToast {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Every window draws at the interface zoom.
        crate::ui::apply_zoom(window);
        let t = Theme::of(self.dark);
        let owner = self.owner.clone();
        // A click on the pill away from Undo puts it away early (⌘Z still undoes, as once
        // it has gone by itself). Not a message's, whose bar counts down to its sending.
        let closer = self.owner.clone();
        let closable = self.countdown.is_none();
        div()
            .size_full()
            .p(dp(MENU_MARGIN))
            .font_family(crate::theme::SANS)
            .text_size(dp(13.))
            .line_height(dp(18.))
            .text_color(t.text)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .justify_center()
                    .gap(dp(8.))
                    .size_full()
                    .rounded(dp(12.))
                    .bg(t.raised)
                    .border_1()
                    .border_color(t.border_strong)
                    .shadow(popup_shadows(&t))
                    .id("undo-pill")
                    .when(closable, |d| {
                        d.on_click(move |_, _, cx| {
                            closer.update(cx, |owner, cx| owner.close_undo(cx)).ok();
                        })
                    })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(dp(12.))
                            .pl(dp(16.))
                            .pr(dp(6.))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(dp(0.))
                                    .whitespace_nowrap()
                                    .overflow_hidden()
                                    .child(self.sent.clone().unwrap_or_else(|| self.label.clone())),
                            )
                            // Kept in place but hidden once Undo can't stop it, so the words don't move.
                            .child({
                                let can_undo = self.can_undo;
                                button(
                                    &t,
                                    ButtonKind::Ghost,
                                    &t!("actions-menu-undo"),
                                    Some(&t!("actions-menu-undo-key")),
                                )
                                .id("undo")
                                .press_soft()
                                .when(!can_undo, |b| b.invisible())
                                .on_hover(move |hovered, _, _| {
                                    crate::popup::pointing_cursor(*hovered && can_undo)
                                })
                                .on_click(cx.listener(
                                    move |_, _, _, cx| {
                                        // Not a click on the pill as well.
                                        cx.stop_propagation();
                                        if can_undo {
                                            owner.update(cx, |owner, cx| owner.undo(cx)).ok();
                                        }
                                    },
                                ))
                            }),
                    )
                    // The countdown's bar: a track, and the time gone by filling it.
                    .children(self.countdown.map(|countdown| {
                        let fill = div().h_full().rounded_full().bg(crate::ui::bar_fill(&t));
                        div()
                            .mx(dp(16.))
                            .h(dp(4.))
                            .rounded_full()
                            .bg(t.hover)
                            .child(if self.sent.is_some() {
                                fill.w_full().into_any_element()
                            } else {
                                fill.with_animation(
                                    "undo-countdown",
                                    Animation::new(countdown),
                                    |fill, done| fill.w(gpui::relative(done)),
                                )
                                .into_any_element()
                            })
                    })),
            )
    }
}

impl MenuPopup {
    /// Closes the menu without choosing anything, and tells the owner so a click on the
    /// menu's own button closes it and does not reopen it straight away.
    pub(super) fn dismiss(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let menu = self.menu;
        self.owner
            .update(cx, |owner, _| {
                owner.menu_window = None;
                owner.menu_dismissed = Some((menu, std::time::Instant::now()));
            })
            .ok();
        self.close(window, cx);
    }

    /// Takes the menu off the screen: its window, or (drawn in the main window) its place
    /// there. Never `remove_window` for one drawn in the main window: that is the app's.
    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.inline {
            self.owner
                .update(cx, |owner, cx| owner.drop_inline_menu(cx))
                .ok();
        } else {
            window.remove_window();
        }
    }

    /// The rows the keyboard moves through, top to bottom, by item.
    fn order(&self, cx: &App) -> Vec<usize> {
        if !self.from.is_empty() {
            return (0..self.from.len()).collect();
        }
        if !self.enabled {
            return Vec::new();
        }
        match &self.picker {
            Some(picker) => {
                let query = picker.search.read(cx).text();
                pick_rows(&picker.tree, &picker.open, &query)
                    .iter()
                    .map(|l| l.item)
                    .chain(picker.rest..self.items.len())
                    .collect()
            }
            None => (0..self.items.len()).collect(),
        }
    }

    /// The search changed: the first row left is lit, so Return picks it.
    fn searched(&mut self, cx: &mut Context<Self>) {
        self.active = self.order(cx).first().copied();
        if let Some(picker) = &self.picker {
            picker.scroll.scroll_to_item(0);
        }
        cx.notify();
    }

    /// Shows the labels inside the label `item`, or folds them away.
    fn toggle_open(&mut self, item: usize, cx: &mut Context<Self>) {
        if let Some(picker) = &mut self.picker
            && !picker.open.remove(&item)
        {
            picker.open.insert(item);
        }
        cx.notify();
    }

    /// Picks row `index`, as a click on it does.
    fn choose(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let menu = self.menu;
        self.close(window, cx);
        self.owner
            .update(cx, |owner, cx| owner.menu_choice(menu, index, cx))
            .ok();
    }

    /// The pointer onto a row: it is the one lit, and the keys go on from it. Leaving it
    /// keeps it lit, as the keys left it.
    fn hover_row(&mut self, index: usize, hovered: bool, cx: &mut Context<Self>) {
        if hovered && self.active != Some(index) {
            self.active = Some(index);
            cx.notify();
        }
    }

    /// A key while the menu is open; whether the menu took it.
    fn key_down(
        &mut self,
        keystroke: &gpui::Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if keystroke.modifiers.modified() {
            return false;
        }
        let order = self.order(cx);
        let rows = order.len();
        match keystroke.key.as_str() {
            "escape" => self.dismiss(window, cx),
            "down" | "up" if rows > 0 => {
                let by = if keystroke.key == "down" { 1 } else { rows - 1 };
                let next = match self.active.and_then(|a| order.iter().position(|i| *i == a)) {
                    Some(at) => (at + by) % rows,
                    None if by == 1 => 0,
                    None => rows - 1,
                };
                self.active = Some(order[next]);
                if let Some(picker) = &self.picker {
                    picker.scroll.scroll_to_item(next);
                }
                cx.notify();
            }
            // Space types in the picker's search.
            "enter" | "space" if keystroke.key == "enter" || self.picker.is_none() => {
                if let Some(index) = self.active.filter(|i| order.contains(i)) {
                    self.choose(index, window, cx)
                }
            }
            _ => return false,
        }
        true
    }
}

impl MenuPopup {
    /// The composer's From menu: each account (photo and address), its aliases under it
    /// (their name at the right), a check on the one sending, a hairline between accounts,
    /// and "Edit addresses…" last. The menu's look, its rows lit by pointer and keys.
    fn draw_from(&self, t: &Theme, cx: &mut Context<Self>) -> Div {
        let active = self.active;
        let check = |on: bool| {
            div()
                .flex_none()
                .size(dp(16.))
                .when(on, |d| d.child(icon("done", 16., t.text2)))
        };
        let address = |text: &str| {
            div()
                .flex_1()
                .min_w(dp(0.))
                .truncate()
                .child(text.to_string())
        };
        let mut children: Vec<AnyElement> = Vec::new();
        for (index, row) in self.from.iter().enumerate() {
            if divider_before(&self.from, index) {
                children.push(
                    div()
                        .flex_none()
                        .h(dp(FROM_DIVIDER))
                        .px(dp(4.))
                        .flex()
                        .items_center()
                        .child(div().w_full().h(dp(1.)).bg(t.border))
                        .into_any_element(),
                );
            }
            let line = div()
                .id(("menu-from", index))
                .flex()
                .flex_none()
                .items_center()
                .gap(dp(10.))
                .h(dp(FROM_ROW))
                .px(dp(10.))
                .rounded(dp(8.))
                .cursor_pointer()
                .press(t)
                .when(active == Some(index), |d| d.bg(t.hover))
                .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                    this.hover_row(index, *hovered, cx)
                }))
                .on_click(cx.listener(move |this, _, window, cx| this.choose(index, window, cx)));
            let line = match row {
                FromRow::Account { email, photo, on } => line
                    .child(account_face(email, photo.as_ref(), 18.))
                    .child(address(email))
                    .child(check(*on)),
                FromRow::Alias {
                    address: text,
                    name,
                    on,
                } => line
                    // Where the account has its photo: the addresses line up.
                    .child(div().flex_none().size(dp(18.)))
                    .child(address(text))
                    .when(!name.is_empty(), |d| {
                        d.child(
                            div()
                                .flex_none()
                                .max_w(dp(160.))
                                .truncate()
                                .text_color(t.text3)
                                .child(name.clone()),
                        )
                    })
                    .child(check(*on)),
                FromRow::Edit => line
                    .child(icon("settings", 16., t.text2))
                    .child(address(&t!("actions-menu-edit-addresses")))
                    .child(check(false)),
            };
            children.push(line.into_any_element());
        }
        div()
            .size_full()
            .p(dp(MENU_MARGIN))
            .font_family(crate::theme::SANS)
            .text_size(dp(13.))
            .line_height(dp(18.))
            .text_color(t.text)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .size_full()
                    .p(dp(6.))
                    .rounded(dp(12.))
                    .bg(t.raised)
                    .border_1()
                    .border_color(t.border_strong)
                    .shadow(popup_shadows(t))
                    .children(children),
            )
    }
}

impl Render for MenuPopup {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Every window draws at the interface zoom.
        crate::ui::apply_zoom(window);
        let t = Theme::of(self.dark);
        if !self.from.is_empty() {
            return self.draw_from(&t, cx).into_any_element();
        }
        let card = div()
            .flex()
            .flex_col()
            .size_full()
            .p(dp(6.))
            .rounded(dp(12.))
            .bg(t.raised)
            .border_1()
            .border_color(t.border_strong)
            .shadow(popup_shadows(&t));
        let card = match &self.picker {
            Some(picker) => self.draw_picker(picker, card, &t, cx),
            None => card
                .children((0..self.items.len()).map(|index| self.row(index, None, None, &t, cx))),
        };
        div()
            .size_full()
            .p(dp(MENU_MARGIN))
            .font_family(crate::theme::SANS)
            .text_size(dp(13.))
            .line_height(dp(18.))
            .text_color(t.text)
            .child(card)
            .into_any_element()
    }
}

impl MenuPopup {
    /// The row of item `index`: its icon and label (or `name`), and `after` it: a label's
    /// fold arrow, or the labels it is in.
    fn row(
        &self,
        index: usize,
        name: Option<String>,
        after: Option<AnyElement>,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let (icon_name, label, tint) = &self.items[index];
        let label = name.map_or_else(|| label.clone(), SharedString::from);
        let enabled = self.enabled;
        let hover = t.hover;
        div()
            .id(("menu-item", index))
            .flex()
            .flex_none()
            .items_center()
            .gap(dp(10.))
            .px(dp(10.))
            .py(dp(7.))
            .rounded(dp(8.))
            .child(icon(icon_name, 16., *tint))
            .child(
                div()
                    .flex_1()
                    .min_w(dp(0.))
                    .flex()
                    .items_center()
                    .gap(dp(4.))
                    .child(div().min_w(dp(0.)).truncate().child(label))
                    .children(after),
            )
            .when(!enabled, |d| d.text_color(t.text3))
            .when(enabled && self.active == Some(index), |d| d.bg(hover))
            .when(enabled, |d| {
                d.cursor_pointer()
                    .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                        this.hover_row(index, *hovered, cx)
                    }))
                    .press(t)
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.choose(index, window, cx)),
                    )
            })
    }

    /// Labels and Move to with labels: the search, the labels (a tree, or flat by their
    /// whole names while searching) scrolling under it, then the rest.
    fn draw_picker(&self, picker: &Picker, card: Div, t: &Theme, cx: &mut Context<Self>) -> Div {
        let query = picker.search.read(cx).text();
        let searching = !query.trim().is_empty();
        let line = || div().flex_none().my(dp(4.)).h(dp(1.)).bg(t.border);
        let labels = pick_rows(&picker.tree, &picker.open, &query)
            .into_iter()
            .map(|label| {
                let item = label.item;
                let arrow = (label.parent && !searching).then(|| {
                    let bright = t.text2;
                    div()
                        .id(("pick-fold", item))
                        .flex_none()
                        .cursor_pointer()
                        .child(sidebar::fold_chevron(
                            icon("down", sidebar::FOLD_ARROW, t.text3)
                                .hover(move |s| s.text_color(bright)),
                            picker.open.contains(&item),
                            None,
                        ))
                        // Not a click on the row, which picks it.
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.toggle_open(item, cx)
                        }))
                        .into_any_element()
                });
                // Cut to the row's room: text in a scrolling list is not cut off by itself.
                let fit = |text: &str, room: f32| sidebar::fit_at(text, room, 13., cx);
                if searching {
                    // Its own name, then the labels it is in, dimmed and cut off first.
                    let room = picker.width - MENU_ROW_CHROME;
                    let path = label.whole.strip_suffix(&label.own).unwrap_or_default();
                    let path = path.trim_end_matches('/');
                    let left = room - text_width(&label.own, 13., crate::theme::SANS, cx) - 4.;
                    let within = (!path.is_empty() && left > 0.).then(|| {
                        div()
                            .text_color(t.text3)
                            .child(fit(path, left))
                            .into_any_element()
                    });
                    self.row(item, Some(fit(&label.own, room)), within, t, cx)
                } else {
                    // Its own part of the name, in from the label it is under.
                    let room = picker.width
                        - MENU_ROW_CHROME
                        - sidebar::LABEL_INDENT * label.depth as f32
                        - if label.parent {
                            sidebar::FOLD_ARROW + 4.
                        } else {
                            0.
                        };
                    self.row(item, Some(fit(&label.own, room)), arrow, t, cx)
                        .pl(dp(10. + sidebar::LABEL_INDENT * label.depth as f32))
                }
            })
            .collect::<Vec<_>>();
        card.child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(dp(10.))
                .px(dp(10.))
                .h(dp(MENU_ROW))
                .child(icon("search", 16., t.text3))
                .child(div().flex_1().child(picker.search.clone())),
        )
        .child(line())
        .child(
            div()
                .id("pick-labels")
                .flex()
                .flex_col()
                .flex_none()
                .h(dp(MENU_ROW * picker.tree.len().min(PICK_ROWS) as f32))
                .overflow_y_scroll()
                .track_scroll(&picker.scroll)
                .when(labels.is_empty(), |d| {
                    d.child(
                        div()
                            .px(dp(10.))
                            .py(dp(7.))
                            .text_color(t.text3)
                            .child(t!("actions-menu-no-matches")),
                    )
                })
                .children(labels),
        )
        .when(picker.rest < self.items.len(), |d| d.child(line()))
        .children((picker.rest..self.items.len()).map(|index| self.row(index, None, None, t, cx)))
    }
}

impl Nimbra {
    /// Where Move to can send the open or picked conversations: each of `labels` (their
    /// account's), the inbox from a mailbox they are out of it in, and Spam.
    pub(super) fn move_choices(&self, labels: &[mail::Label]) -> Vec<MoveTarget> {
        let mut targets: Vec<MoveTarget> = labels
            .iter()
            .map(|l| MoveTarget::Label(l.id.clone()))
            .collect();
        if matches!(
            self.mailbox.base(),
            View::Done
                | View::Spam
                | View::Trash
                | View::Label(_)
                | View::Starred
                | View::Important
                | View::AllMail
                | View::Search
        ) {
            targets.push(MoveTarget::Inbox);
        }
        if self.mailbox.base() != View::Spam && !self.is_demo() {
            targets.push(MoveTarget::Spam);
        }
        targets
    }

    /// Opens a toolbar menu as a small borderless window of its own, placed under the
    /// button. A separate window floats above the email's native web view, so the menu can
    /// overlap the email without moving or hiding it.
    pub(super) fn toggle_menu(&mut self, menu: Menu, window: &mut Window, cx: &mut Context<Self>) {
        // A scheduled message has no labels or folder to change.
        if self.in_scheduled() && matches!(menu, Menu::Labels | Menu::MoveTo | Menu::More) {
            return;
        }
        let just_dismissed = self.menu_dismissed.take().is_some_and(|(closed, at)| {
            closed == menu && at.elapsed() < Duration::from_millis(400)
        });
        self.close_menu_window(cx);
        if just_dismissed {
            return;
        }
        if menu == Menu::More {
            self.more_from = Some(window.window_handle());
        }
        self.menu_for = match menu {
            Menu::Row(index) => Some(self.meant_for(&self.row_menu_rows(index))),
            Menu::Labels | Menu::MoveTo | Menu::More => Some(self.meant_for(&self.targets())),
            _ => None,
        };
        // The labels of the threads' own account (in every account's mailboxes, maybe not
        // the one shown), or none when they are from several.
        let targets_account = self.targets_account();
        let account_labels: Vec<mail::Label> = targets_account
            .as_deref()
            .map(|account| self.labels_of(account).to_vec())
            .unwrap_or_default();
        self.menu_labels = match menu {
            Menu::Labels => account_labels.clone(),
            Menu::Label(index) => self.labels.get(index).cloned().into_iter().collect(),
            _ => Vec::new(),
        };
        let t = self.theme();
        let tints: Vec<Hsla> = (0..account_labels.len())
            .map(|index| match targets_account.as_deref() {
                Some(account) => self.label_tint(&t, account, index),
                None => t.label_tint(None, index),
            })
            .collect();
        // Labels and Move to list the labels as the sidebar's tree, each in the colour of
        // the one at the top of its branch, then what is not a label.
        let tree = pick_tree(&account_labels);
        let mut tops: Vec<usize> = (0..account_labels.len()).collect();
        for label in &tree {
            if let Some(&top) = label.above.first() {
                tops[label.item] = top;
            }
        }
        let label_item = |icon_name: &'static str, index: usize, name: &str| {
            let tint = tints[tops[index]];
            (icon_name, SharedString::from(name.to_string()), tint)
        };
        let mut nowhere = false;
        let items: Vec<(&'static str, SharedString, Hsla)> = match menu {
            Menu::Labels if self.is_demo() => {
                vec![("tag", t!("actions-menu-labels-need-account"), t.text3)]
            }
            Menu::Labels if targets_account.is_none() => {
                vec![("tag", t!("actions-menu-one-account"), t.text3)]
            }
            Menu::Labels => account_labels
                .iter()
                .enumerate()
                .map(|(index, label)| label_item("tag", index, &label.name))
                .chain(std::iter::once((
                    "tag",
                    t!("actions-menu-create-new"),
                    t.text2,
                )))
                .collect(),
            Menu::MoveTo => {
                let targets = self.move_choices(&account_labels);
                let mut items = targets
                    .iter()
                    .enumerate()
                    .map(|(index, target)| match target {
                        MoveTarget::Inbox => ("inbox", t!("actions-menu-inbox"), t.text2),
                        MoveTarget::Spam => ("ban", t!("actions-menu-spam"), t.text2),
                        MoveTarget::Label(_) => {
                            label_item("folder", index, &account_labels[index].name)
                        }
                    })
                    .collect::<Vec<_>>();
                self.move_targets = targets;
                // Into a label made for it (after `move_targets`).
                if targets_account.is_some() && !self.is_demo() {
                    items.push(("folder", t!("actions-menu-create-new"), t.text2));
                }
                nowhere = items.is_empty();
                if nowhere {
                    vec![("folder", t!("actions-menu-nowhere"), t.text3)]
                } else {
                    items
                }
            }
            // Drawn from `accounts` below, with their photos.
            Menu::From => Vec::new(),
            Menu::Copy => vec![("copy", t!("actions-menu-copy"), t.text2)],
            Menu::Signature => {
                let from = self.compose_from().unwrap_or_default();
                let current = self
                    .compose
                    .as_ref()
                    .and_then(|c| c.signature.as_ref().map(|(id, _)| id.clone()));
                let mut choices: Vec<SignatureChoice> = self
                    .settings
                    .signatures_of(&from)
                    .map(|s| SignatureChoice::Use(s.id.clone()))
                    .collect();
                if self.compose_signature_edited()
                    && let Some(id) = current.clone()
                {
                    choices.push(SignatureChoice::Reset(id));
                }
                choices.push(SignatureChoice::None);
                choices.push(SignatureChoice::Edit);
                let items = choices
                    .iter()
                    .map(|choice| match choice {
                        SignatureChoice::Use(id) => {
                            let name = self
                                .settings
                                .signature(id)
                                .map(|s| s.name.clone())
                                .unwrap_or_default();
                            let name = short(&signature_name(&name), 40);
                            if current.as_deref() == Some(id.as_str()) {
                                ("done", name, t.text)
                            } else {
                                ("draft", name, t.text2)
                            }
                        }
                        SignatureChoice::Reset(_) => {
                            ("reload", t!("actions-menu-reset-signature"), t.text2)
                        }
                        SignatureChoice::None if current.is_none() => {
                            ("done", t!("actions-menu-no-signature"), t.text)
                        }
                        SignatureChoice::None => ("x", t!("actions-menu-no-signature"), t.text2),
                        SignatureChoice::Edit => {
                            ("list", t!("actions-menu-edit-signatures"), t.text2)
                        }
                    })
                    .collect();
                self.signature_choices = choices;
                items
            }
            Menu::Label(_) if self.shows_folders() => vec![
                ("folder", t!("actions-menu-edit"), t.text2),
                ("folder", t!("actions-menu-new-folder-inside"), t.text2),
                ("trash", t!("actions-menu-delete-folder"), t.rose),
            ],
            Menu::Label(_) => vec![
                ("tag", t!("actions-menu-edit"), t.text2),
                ("tag", t!("actions-menu-new-label-inside"), t.text2),
                ("trash", t!("actions-menu-delete-label"), t.rose),
            ],
            Menu::EveryLabel(_) if self.shows_folders() => vec![
                ("folder", t!("actions-menu-edit"), t.text2),
                ("trash", t!("actions-menu-delete-folder"), t.rose),
            ],
            Menu::EveryLabel(_) => vec![
                ("tag", t!("actions-menu-edit"), t.text2),
                ("trash", t!("actions-menu-delete-label"), t.rose),
            ],
            // Each hidden one to show again, then them all, then Settings.
            Menu::Hidden(section) => {
                let mut items: Vec<_> = self
                    .sidebar_now()
                    .hidden_views(section)
                    .into_iter()
                    .map(|view| {
                        (
                            "eye",
                            t!(
                                "actions-menu-show-mailbox",
                                name = self.title(view).to_string()
                            ),
                            t.text2,
                        )
                    })
                    .collect();
                items.push(("eye", t!("actions-menu-show-all-hidden"), t.text2));
                items.push(("settings", t!("actions-menu-sidebar-settings"), t.text2));
                items
            }
            Menu::Mailbox(view) => {
                let section = if matches!(
                    view,
                    View::Inbox | View::Primary | View::Updates | View::Promotions | View::Social
                ) && !self.own_servers()
                {
                    "split"
                } else {
                    "mailbox"
                };
                let mut items = Vec::new();
                if self.sidebar_now().can_hide(view) {
                    if self.sidebar_now().is_hidden(view) {
                        items.push(("eye", t!("actions-menu-show-in-sidebar"), t.text2));
                    } else {
                        items.push(("eye", t!("actions-menu-hide-from-sidebar"), t.text2));
                    }
                }
                items.push((
                    "reload",
                    t!("actions-menu-reset-order", section = section),
                    t.text2,
                ));
                // Last, as deleting a label is: away from what is harmless.
                if let Some(bin) = mail::Bin::of_view(view).filter(|_| !self.is_demo()) {
                    let bin = match bin {
                        mail::Bin::Spam => "spam",
                        mail::Bin::Trash => "trash",
                    };
                    items.push(("trash", t!("actions-menu-empty-bin", bin = bin), t.rose));
                }
                items
            }
            Menu::More => {
                let menu = self.more_menu();
                self.more_actions = menu.iter().map(|(action, _, _)| *action).collect();
                menu.into_iter()
                    .map(|(_, icon, label)| (icon, label, t.text2))
                    .collect()
            }
            Menu::Row(index) => {
                let rows = self.row_menu_rows(index);
                let Some(mails) = rows
                    .iter()
                    .map(|i| self.mails.get(*i))
                    .collect::<Option<Vec<_>>>()
                else {
                    return;
                };
                let many = rows.len() > 1;
                // In the inbox; elsewhere (not Done, Spam or Trash, which offer Move to inbox)
                // while the thread is still in its inbox.
                let archivable = inbox_like(self.mailbox)
                    || (self.done_change().is_none()
                        && rows.iter().all(|i| self.can_mark_done(*i)));
                // For several, as their toolbar's buttons and the keys do.
                let mut actions = vec![
                    if mails.iter().all(|m| m.unread) {
                        RowAction::MarkRead
                    } else {
                        RowAction::MarkUnread
                    },
                    if mails.iter().all(|m| m.starred) {
                        RowAction::Unstar
                    } else {
                        RowAction::Star
                    },
                ];
                if archivable {
                    actions.push(RowAction::Done);
                }
                if matches!(self.mailbox.base(), View::Done | View::Trash | View::Spam) {
                    actions.push(RowAction::MoveToInbox);
                }
                if self.mailbox.base() == View::Trash {
                    actions.push(RowAction::DeleteForever);
                } else {
                    actions.push(RowAction::Trash);
                }
                if !self.is_demo() && !matches!(self.mailbox.base(), View::Spam | View::Trash) {
                    actions.push(RowAction::ReportSpam);
                }
                if !many && !self.is_demo() && self.gmail_at(index) {
                    actions.push(RowAction::OpenInGmail);
                }
                if !many && !self.is_demo() {
                    actions.push(RowAction::CreateRule);
                    if crate::calendar_macos::available() {
                        actions.push(RowAction::CreateEvent);
                    }
                }
                // Outlook's Find Related, for one thread: what it would search is said.
                let person = (!many)
                    .then(|| {
                        let mail = &self.mails[index];
                        let own = self.own_addresses(self.account_of(mail));
                        super::finder::related_person(&mail.row, &own).map(str::to_string)
                    })
                    .flatten();
                if person.is_some() {
                    actions.push(RowAction::Find(super::finder::Related::From));
                    actions.push(RowAction::Find(super::finder::Related::With));
                }
                if !many
                    && self
                        .related_query_at(index, super::finder::Related::Subject)
                        .is_some()
                {
                    actions.push(RowAction::Find(super::finder::Related::Subject));
                }
                let items = actions
                    .iter()
                    .map(|action| {
                        let (name, label) = match (action, &person) {
                            (RowAction::Find(super::finder::Related::From), Some(address)) => (
                                related_icon(super::finder::Related::From),
                                t!(
                                    "actions-menu-find-from",
                                    address = super::finder::shown_address(address)
                                ),
                            ),
                            (RowAction::Find(super::finder::Related::With), Some(address)) => (
                                related_icon(super::finder::Related::With),
                                t!(
                                    "actions-menu-find-with",
                                    address = super::finder::shown_address(address)
                                ),
                            ),
                            _ => action.label(),
                        };
                        (name, label, t.text2)
                    })
                    .collect();
                self.row_actions = actions;
                items
            }
        };
        // The composer's From: every account (or the sample's one), as in Settings ›
        // Composing, each with its aliases. Kept as they are now: what a pick means does
        // not move if Settings change while the menu is open.
        let from_rows: Vec<FromRow> = if menu == Menu::From {
            let account_now = self.compose_from().unwrap_or_default();
            let alias_now = self
                .compose
                .as_ref()
                .and_then(|c| c.from.as_ref().map(|p| p.address.clone()));
            let accounts: Vec<(String, String, Vec<crate::settings::Alias>)> = self
                .signature_accounts()
                .into_iter()
                .map(|(id, email)| {
                    let aliases = self
                        .account_ref(&id)
                        .map(|a| a.aliases.clone())
                        .unwrap_or_default();
                    (id, email, aliases)
                })
                .collect();
            let choices = from_choices(&accounts);
            let rows = choices
                .iter()
                .map(|choice| match choice {
                    FromChoice::Address { account, alias } => {
                        let on = *account == account_now
                            && match (alias, &alias_now) {
                                (None, None) => true,
                                (Some(alias), Some(now)) => alias.address.eq_ignore_ascii_case(now),
                                _ => false,
                            };
                        match alias {
                            Some(alias) => FromRow::Alias {
                                address: alias.address.clone(),
                                name: alias.name.clone(),
                                on,
                            },
                            None => FromRow::Account {
                                email: accounts
                                    .iter()
                                    .find(|(id, _, _)| id == account)
                                    .map(|(_, email, _)| email.clone())
                                    .unwrap_or_default(),
                                photo: self.photos.get(account).cloned(),
                                on,
                            },
                        }
                    }
                    FromChoice::Edit => FromRow::Edit,
                })
                .collect();
            self.from_choices = choices;
            rows
        } else {
            Vec::new()
        };
        let enabled = !(menu == Menu::Labels && self.is_demo()) && !nowhere;
        // The labels the menu lists first, as a tree with a search.
        let picking = (matches!(menu, Menu::Labels | Menu::MoveTo) && enabled && !tree.is_empty())
            .then_some((tree, account_labels.len()));

        // Where the menu goes, in window coordinates: under its button.
        let viewport = window.viewport_size();
        let pane_left = if self.sidebar_open { self.side_w() } else { 0. }
            + if self.list_open {
                self.list_shown()
            } else {
                0.
            };
        // Addresses can be longer than the usual menu: From grows to fit its longest one,
        // so it keeps the same space on its right as on its left.
        let width = if menu == Menu::From {
            let longest = from_rows
                .iter()
                .map(|row| match row {
                    FromRow::Account { email, .. } => {
                        text_width(email, 13., crate::theme::SANS, cx)
                    }
                    FromRow::Alias { address, name, .. } => {
                        let name = if name.is_empty() {
                            0.
                        } else {
                            text_width(name, 13., crate::theme::SANS, cx).min(160.) + 10.
                        };
                        text_width(address, 13., crate::theme::SANS, cx) + name
                    }
                    FromRow::Edit => text_width(
                        &t!("actions-menu-edit-addresses"),
                        13.,
                        crate::theme::SANS,
                        cx,
                    ),
                })
                .fold(0., f32::max);
            MENU_WIDTH.max((longest + FROM_ROW_CHROME).ceil())
        } else {
            // Any other grows to fit its longest item too (Send later's times, a long
            // signature's name), rather than cutting it off.
            let longest = items
                .iter()
                .map(|(_, label, _)| text_width(label, 13., crate::theme::SANS, cx))
                .fold(0., f32::max);
            let width = MENU_WIDTH.max((longest + MENU_ROW_CHROME).ceil());
            // A label's whole name can be long: the picker cuts it off.
            if picking.is_some() {
                width.min(PICK_WIDTH)
            } else {
                width
            }
        };
        let height = if let Some((tree, rest)) = &picking {
            // Its search, the labels it shows before scrolling, and the rest after a line.
            let lines = if *rest < items.len() { 2. } else { 1. };
            (1 + tree.len().min(PICK_ROWS) + items.len() - rest) as f32 * MENU_ROW
                + lines * 9.
                + 14.
        } else if menu == Menu::From {
            let dividers = (0..from_rows.len())
                .filter(|&i| divider_before(&from_rows, i))
                .count();
            from_rows.len() as f32 * FROM_ROW + dividers as f32 * FROM_DIVIDER + 2. * (1. + 6.)
        } else {
            items.len() as f32 * MENU_ROW + 14.
        };
        let anchored = self
            .menu_anchors
            .borrow()
            .get(&(window.window_handle().window_id(), menu))
            .copied();
        let (left, top) = match menu {
            // Under its button, wherever the toolbar has it: Label and Move to start at the
            // button's left edge, ⋯ (at the far right) ends at its right one.
            Menu::Labels | Menu::MoveTo => match anchored {
                Some((left, bottom, _)) => (left, bottom + 4.),
                None => (pane_left + 150., 50.),
            },
            Menu::More => match anchored {
                Some((_, bottom, right)) => (right - width, bottom + 4.),
                None => (from_screen(viewport.width) - 20. - width, 50.),
            },
            // Under the composer's From button, its photos over the button's.
            Menu::From => {
                let (left, bottom) = self.from_anchor.get();
                (left - FROM_ROW_INSET + FROM_PHOTO_INSET, bottom + 4.)
            }
            // At the pointer, nudged back inside the window if it would hang over an edge.
            Menu::Row(_)
            | Menu::Label(_)
            | Menu::EveryLabel(_)
            | Menu::Mailbox(_)
            | Menu::Hidden(_)
            | Menu::Signature
            | Menu::Copy => (
                self.menu_at.0.min(from_screen(viewport.width) - width - 8.),
                self.menu_at
                    .1
                    .min(from_screen(viewport.height) - height - 8.),
            ),
        };
        // A menu under its button stays inside the window, however narrow.
        let left = if matches!(menu, Menu::Labels | Menu::MoveTo | Menu::More) {
            left.min(from_screen(viewport.width) - width - 8.).max(8.)
        } else {
            left
        };
        let origin = window.bounds().origin;
        let bounds = gpui::Bounds::new(
            gpui::point(
                origin.x + to_screen(left - MENU_MARGIN),
                origin.y + to_screen(top - MENU_MARGIN),
            ),
            gpui::size(
                to_screen(width + 2. * MENU_MARGIN),
                to_screen(height + 2. * MENU_MARGIN),
            ),
        );
        let owner = cx.weak_entity();
        let dark = self.dark;
        let display_id = crate::popup::display_of(window, cx);
        // In the main window itself on Linux (`NOTICES_IN_WINDOW`): a pop-up window's round
        // corners showed the desktop's blur behind them, and a scaled screen put it apart
        // from what opened it.
        let inline = NOTICES_IN_WINDOW;
        let build = move |window: &mut Window, cx: &mut App| {
            cx.new(|cx| {
                // Closes on any click outside it (`popup::close_on_outside_click`); drawn in
                // the main window, the window watches (`watch_inline_menu`).
                if !inline {
                    crate::popup::close_on_outside_click(
                        window,
                        cx,
                        MENU_MARGIN,
                        MenuPopup::dismiss,
                    );
                }
                let picker = picking.map(|(tree, rest)| {
                    let t = Theme::of(dark);
                    let search = cx.new(|cx| {
                        crate::input::TextInput::new(
                            cx,
                            &t!("actions-menu-search"),
                            t.faint,
                            t.violet,
                        )
                    });
                    window.focus(&search.focus_handle(cx), cx);
                    let _typing = cx.subscribe(&search, |this: &mut MenuPopup, _, event, cx| {
                        if matches!(event, InputEvent::Changed) {
                            this.searched(cx);
                        }
                    });
                    Picker {
                        tree,
                        rest,
                        search,
                        open: HashSet::new(),
                        scroll: gpui::ScrollHandle::new(),
                        width,
                        _typing,
                    }
                });
                MenuPopup {
                    inline,
                    picker,
                    owner,
                    menu,
                    items,
                    from: from_rows,
                    enabled,
                    dark,
                    was_active: false,
                    opened: std::time::Instant::now(),
                    active: None,
                    _keys: {
                        let own = window.window_handle();
                        let this = cx.weak_entity();
                        cx.intercept_keystrokes(move |event, window, cx| {
                            let key = &event.keystroke;
                            // In the menu's own window (it has the keyboard, and is busy
                            // with this key) or another one of the app's.
                            let taken = if window.window_handle() == own {
                                this.update(cx, |this, cx| this.key_down(key, window, cx))
                                    .unwrap_or(false)
                            } else {
                                own.update(cx, |_, window, cx| {
                                    this.update(cx, |this, cx| this.key_down(key, window, cx))
                                        .unwrap_or(false)
                                })
                                .unwrap_or(false)
                            };
                            if taken {
                                cx.stop_propagation();
                            }
                        })
                    },
                    // Losing focus (switching apps with the keyboard, say) closes it too.
                    _activation: cx.observe_window_activation(
                        window,
                        |this: &mut MenuPopup, window, cx| {
                            if window.is_window_active() {
                                this.was_active = true;
                            } else if this.was_active
                                && this.opened.elapsed() > Duration::from_millis(500)
                            {
                                // Focus moving away right as the menu opens is part of
                                // the click that opened it, not a reason to close.
                                this.dismiss(window, cx);
                            }
                        },
                    ),
                }
            })
        };
        if inline {
            let before = window.focused(cx);
            let view = build(window, cx);
            // The search over labels takes the keyboard: it goes back when the menu goes.
            self.menu_focus_back =
                before.filter(|before| window.focused(cx).as_ref() != Some(before));
            self.menu_inline = Some((
                view.clone(),
                (left, top, width, height),
                window.window_handle(),
            ));
            self.watch_inline_menu(view, window, cx);
            cx.notify();
            return;
        }
        let opened = crate::popup::open(cx, bounds, display_id, true, true, build);
        match opened {
            Ok(handle) => self.menu_window = Some(handle),
            // No pop-up windows here: fall back to the menu drawn inside the pane.
            Err(_) => self.show_drawn_menu(menu, cx),
        }
    }

    pub(super) fn close_menu_window(&mut self, cx: &mut Context<Self>) {
        if let Some(handle) = self.menu_window.take() {
            remove_popup(handle, cx);
        }
        self.drop_inline_menu(cx);
    }

    /// A menu open, in a window of its own or drawn in the main one.
    pub(super) fn menu_open(&self) -> bool {
        self.menu_window.is_some() || self.menu_inline.is_some()
    }

    /// The menu drawn in the main window goes, and the keyboard back to where it was.
    pub(super) fn drop_inline_menu(&mut self, cx: &mut Context<Self>) {
        if self.menu_inline.take().is_some() {
            if let Some(back) = self.menu_focus_back.take() {
                self.pending_focus = Some(back);
            }
            cx.notify();
        }
    }

    /// Closes the menu drawn in the main window on a press anywhere outside it, as a pop-up
    /// window's does (`popup::close_on_outside_click`): also over an email or the editor,
    /// native views whose clicks never reach the app.
    fn watch_inline_menu(
        &mut self,
        view: gpui::Entity<MenuPopup>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.spawn_in(window, async move |this, cx| {
            let mut armed = false;
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(30))
                    .await;
                if !crate::blur::mouse_down() {
                    armed = true;
                }
                let open = this.update_in(cx, |this, window, cx| {
                    let Some((shown, (x, y, w, h), _)) = &this.menu_inline else {
                        return false;
                    };
                    if shown != &view {
                        return false;
                    }
                    let (x, y, w, h) = (*x, *y, *w, *h);
                    if armed && pressed_outside(window, (x, y, w, h)) {
                        let menu = view.read(cx).menu;
                        this.menu_dismissed = Some((menu, std::time::Instant::now()));
                        this.drop_inline_menu(cx);
                        return false;
                    }
                    true
                });
                if !matches!(open, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }

    /// Where the menu drawn in `window` is (`menu_inline`), design points: the window that
    /// opened it, the main one or a message window.
    pub(super) fn inline_menu_in(&self, window: gpui::AnyWindowHandle) -> Option<Bounds4> {
        self.menu_inline
            .as_ref()
            .filter(|(_, _, opened_in)| *opened_in == window)
            .map(|(_, bounds, _)| *bounds)
    }

    /// The menu drawn in `window` (`menu_inline`), over everything else: only in the window
    /// that opened it, so one opened in a message window is not drawn over the main one.
    pub(super) fn inline_menu_view(
        &self,
        window: gpui::AnyWindowHandle,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let (view, (x, y, w, h), opened_in) = self.menu_inline.clone()?;
        if opened_in != window {
            return None;
        }
        let menu = view.read(cx).menu;
        Some(
            div()
                .absolute()
                .left(dp(x))
                .top(dp(y))
                .w(dp(w))
                .h(dp(h))
                .occlude()
                .on_mouse_down_out(cx.listener(move |this, _, _, cx| {
                    this.menu_dismissed = Some((menu, std::time::Instant::now()));
                    this.drop_inline_menu(cx);
                }))
                .child(view)
                .into_any_element(),
        )
    }

    /// The ⋯ menu's items, in order: what the toolbar leaves out.
    pub(super) fn more_menu(&self) -> Vec<(MoreAction, &'static str, SharedString)> {
        let demo = self.is_demo();
        // Several picked: what is done to all of them at once (`toggle_unread`'s way).
        if self.picked.len() >= 2 {
            let unread = self.targets().iter().all(|i| self.mails[*i].unread);
            let mut items = vec![read_item(unread), remind_item()];
            if !demo && self.mailbox.base() != View::Spam {
                items.push((MoreAction::Spam, "ban", t!("actions-menu-report-spam")));
            }
            return items;
        }
        let html = self.mails.get(self.selected).is_some_and(|m| m.has_html());
        let draft = self.mailbox.base() == View::Drafts && !demo;
        let mut items = Vec::new();
        // First, where there is an original to show (not a draft, not plain text): the
        // switch between the email's own design and the reader.
        if html && !draft {
            let label = if self.original {
                t!("actions-menu-reader-view")
            } else {
                t!("actions-menu-original")
            };
            items.push((MoreAction::ToggleOriginal, "eye", label));
        }
        // In the reader, where the conversation has images: hiding or showing them there.
        if let Some(mail) = self.mails.get(self.selected)
            && !self.original_on()
            && super::reading::has_images(mail)
        {
            let label = if self.reader_images_shown(&self.original_thread(mail)) {
                t!("reading-hide-images")
            } else {
                t!("reading-show-images")
            };
            items.push((MoreAction::ToggleImages, "image", label));
        }
        // As the thread is now: read on opening, or still unread (Settings › Mark as read).
        items.push(read_item(
            self.mails.get(self.selected).is_some_and(|m| m.unread),
        ));
        // Forward's other way, which the toolbar has no room for (not a draft's).
        if !draft {
            items.push(remind_item());
            items.push((
                MoreAction::ForwardAsAttachment,
                "forward",
                t!("actions-menu-forward-attachment"),
            ));
        }
        // A conversation prints whole or only the message being read; a lone message just
        // prints.
        let conversation = self
            .mails
            .get(self.selected)
            .is_some_and(|m| !m.earlier.is_empty());
        if conversation {
            items.push((
                MoreAction::Print,
                "printer",
                t!("actions-menu-print-conversation"),
            ));
            items.push((
                MoreAction::PrintMessage,
                "printer",
                t!("actions-menu-print-message"),
            ));
        } else {
            items.push((MoreAction::Print, "printer", t!("actions-menu-print")));
        }
        if !demo {
            if self.gmail_at(self.selected) {
                items.push((
                    MoreAction::OpenInGmail,
                    "link",
                    t!("actions-menu-open-in-gmail"),
                ));
            }
            items.push((MoreAction::Spam, "ban", t!("actions-menu-report-spam")));
            let block = if self.sender_blocked(self.selected) {
                t!("actions-menu-unblock-sender")
            } else {
                t!("actions-menu-block-sender")
            };
            items.push((MoreAction::Block, "user-round-x", block));
        }
        items
    }

    fn menu_choice(&mut self, menu: Menu, index: usize, cx: &mut Context<Self>) {
        self.menu_window = None;
        self.drop_inline_menu(cx);
        self.menu = None;
        // Whatever a menu shows may have moved or gone while it was open (new mail, a label
        // made elsewhere): nothing here trusts a position from when it opened.
        let meant = self.menu_for.clone();
        if matches!(menu, Menu::Labels | Menu::MoveTo | Menu::More) && !self.still_meant(&meant, cx)
        {
            return;
        }
        match (menu, index) {
            // From several accounts, the menu only said to pick from one.
            (Menu::Labels, _) if self.targets_account().is_none() => {}
            (Menu::Labels, index) if index == self.menu_labels.len() => {
                self.open_new_label(false, cx)
            }
            (Menu::Labels, index) => {
                let id = self.menu_labels.get(index).map(|l| l.id.clone());
                let account = self.targets_account().unwrap_or_default();
                match id.filter(|id| self.labels_of(&account).iter().any(|l| &l.id == id)) {
                    Some(id) => self.apply_label(id, cx),
                    None => self.list_changed(cx),
                }
            }
            (Menu::Label(_), choice) => {
                let Some(label) = self.menu_labels.first().cloned() else {
                    return;
                };
                let Some(now) = self.labels.iter().position(|l| l.id == label.id) else {
                    self.list_changed(cx);
                    return;
                };
                if choice == 0 {
                    self.open_edit_label(now, cx);
                } else if choice == 1 {
                    self.open_new_label_inside(now, cx);
                } else {
                    self.confirm = Some(Ask::DeleteLabel(label.id, label.name));
                    cx.notify();
                }
            }
            (Menu::EveryLabel(index), 0) => self.open_edit_every_label(index, cx),
            (Menu::EveryLabel(index), _) => {
                if let Some(label) = self.every_labels.get(index).cloned() {
                    self.ask_delete_every_label(label, cx);
                }
            }
            (Menu::MoveTo, index) if index == self.move_targets.len() => {
                self.open_new_label(true, cx)
            }
            (Menu::MoveTo, index) => {
                if let Some(target) = self.move_targets.get(index).cloned() {
                    self.move_selected(target, cx);
                }
            }
            (Menu::Hidden(section), index) => {
                let hidden = self.sidebar_now().hidden_views(section);
                if let Some(view) = hidden.get(index) {
                    self.set_hidden(*view, false, cx);
                } else if index == hidden.len() {
                    self.show_hidden_in(section, cx);
                } else {
                    self.open_settings_on(Some(settings_window::Tab::Appearance), None, cx);
                }
            }
            (Menu::Mailbox(view), index) => {
                let section = if matches!(
                    view,
                    View::Inbox | View::Primary | View::Updates | View::Promotions | View::Social
                ) && !self.own_servers()
                {
                    "split"
                } else {
                    "mailbox"
                };
                // Hide (the inbox only when it can be), Reset, then Empty (Trash and Spam).
                let reset = usize::from(self.sidebar_now().can_hide(view));
                if index < reset {
                    let hidden = self.sidebar_now().is_hidden(view);
                    self.set_hidden(view, !hidden, cx);
                } else if index == reset {
                    self.reset_sidebar_section(section, cx);
                } else {
                    self.ask_empty_bin(view, cx);
                }
            }
            (Menu::More, index) => match self.more_actions.get(index).copied() {
                Some(MoreAction::ToggleOriginal) => self.toggle_original(cx),
                Some(MoreAction::ToggleImages) => self.flip_open_images(cx),
                Some(MoreAction::ToggleRead) => self.toggle_unread(cx),
                Some(MoreAction::Remind) => self.open_remind_menu(cx),
                Some(MoreAction::Print) => {
                    self.print_selected(crate::print::Scope::Conversation, cx)
                }
                Some(MoreAction::PrintMessage) => {
                    self.print_selected(crate::print::Scope::Message, cx)
                }
                Some(MoreAction::ForwardAsAttachment) => {
                    self.open_compose(ComposeKind::ForwardAsAttachment, cx)
                }
                Some(MoreAction::OpenInGmail) => self.open_in_gmail(cx),
                Some(MoreAction::Spam) => self.remove_selected(mail::Change::Spam, cx),
                Some(MoreAction::Block) => self.toggle_block(cx),
                None => {}
            },
            // The same list the menu showed (`toggle_menu`).
            (Menu::From, index) => match self.from_choices.get(index).cloned() {
                Some(FromChoice::Address { account, alias }) => {
                    self.set_compose_account(account, alias, cx)
                }
                Some(FromChoice::Edit) => {
                    let from = self.compose_from().unwrap_or_default();
                    self.open_settings_on(Some(settings_window::Tab::Composing), Some(from), cx);
                }
                None => {}
            },
            (Menu::Copy, _) => {
                if let Some((place, window)) = self.copy_from.take() {
                    self.copy_picked(place, window, cx);
                }
            }
            (Menu::Signature, index) => match self.signature_choices.get(index).cloned() {
                Some(SignatureChoice::Use(id) | SignatureChoice::Reset(id)) => {
                    self.set_compose_signature(Some(id), cx)
                }
                Some(SignatureChoice::None) => self.set_compose_signature(None, cx),
                Some(SignatureChoice::Edit) => {
                    let from = self.compose_from().unwrap_or_default();
                    self.open_settings_on(Some(settings_window::Tab::Composing), Some(from), cx);
                }
                None => {}
            },
            (Menu::Row(_), index) => {
                let Some(action) = self.row_actions.get(index).copied() else {
                    return;
                };
                let Some(meant) = meant else { return };
                // Its actions are those of the mailbox it was opened in.
                if meant.mailbox != self.mailbox {
                    self.list_changed(cx);
                    return;
                }
                if meant.threads.len() > 1 {
                    return self.picked_action(action, cx);
                }
                if let Some((key, account)) = meant.threads.first()
                    && let Some(row) = self.row_to_act_on(key, account, cx)
                {
                    self.row_action(row, action, cx);
                }
            }
        }
    }

    fn show_drawn_menu(&mut self, menu: Menu, cx: &mut Context<Self>) {
        let just_dismissed = self.menu_dismissed.take().is_some_and(|(closed, at)| {
            closed == menu && at.elapsed() < Duration::from_millis(400)
        });
        self.menu = if self.menu == Some(menu) || just_dismissed {
            None
        } else {
            Some(menu)
        };
        cx.notify();
    }

    /// Opens the right-click menu for a row of the list.
    pub(super) fn open_row_menu(
        &mut self,
        index: usize,
        at: gpui::Point<gpui::Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.menu_at = (from_screen(at.x), from_screen(at.y));
        // A second right-click should always open the menu again, never just close it.
        self.menu_dismissed = None;
        self.toggle_menu(Menu::Row(index), window, cx);
    }

    /// What a row's right-click menu acts on: every picked one when it is one of them.
    fn row_menu_rows(&self, index: usize) -> Vec<usize> {
        if self.picked.len() > 1 && self.picked.contains(&index) {
            self.targets()
        } else {
            vec![index]
        }
    }

    /// Runs one action from a picked row's right-click menu on all of them.
    fn picked_action(&mut self, action: RowAction, cx: &mut Context<Self>) {
        match action {
            RowAction::MarkRead | RowAction::MarkUnread => self.toggle_unread(cx),
            RowAction::Star | RowAction::Unstar => self.toggle_star(cx),
            RowAction::Done | RowAction::MoveToInbox => self.mark_done(cx),
            RowAction::Trash | RowAction::DeleteForever => self.trash(cx),
            RowAction::ReportSpam => self.remove_selected(mail::Change::Spam, cx),
            // Offered for one thread only.
            RowAction::OpenInGmail | RowAction::CreateRule | RowAction::CreateEvent | RowAction::Find(_) => {}
        }
    }

    /// Runs one action from a row's right-click menu on that row.
    pub(super) fn row_action(&mut self, row: usize, action: RowAction, cx: &mut Context<Self>) {
        match action {
            RowAction::MarkRead => self.set_unread(row, false, cx),
            RowAction::MarkUnread => self.set_unread(row, true, cx),
            RowAction::Star | RowAction::Unstar => {
                let starred = action == RowAction::Star;
                self.mails[row].starred = starred;
                let change = if starred {
                    mail::Change::Star
                } else {
                    mail::Change::Unstar
                };
                self.sync(row, change, false, cx);
            }
            RowAction::Done
            | RowAction::MoveToInbox
            | RowAction::Trash
            | RowAction::DeleteForever
            | RowAction::ReportSpam => {
                // That row alone. Only if it is the open one does the next open, as with E;
                // any other leaves what is open as it is, and nothing else is marked read.
                let open = row == self.selected && self.picked.len() < 2;
                match action {
                    RowAction::Trash | RowAction::DeleteForever => {
                        self.trash_thread(row, cx);
                    }
                    RowAction::ReportSpam => self.remove_thread(row, mail::Change::Spam, cx),
                    _ => {
                        self.done_thread(row, cx);
                    }
                }
                if open && self.done[row] {
                    self.open_selected(cx);
                }
            }
            RowAction::OpenInGmail => self.open_in_gmail_at(row, cx),
            RowAction::CreateRule => self.open_rule_for_row(row, cx),
            RowAction::CreateEvent => self.create_event_from_row(row, cx),
            RowAction::Find(related) => self.find_related(row, related, cx),
        }
        cx.notify();
    }

    /// Shows the "Undo" pill at the bottom centre of the window for a few seconds.
    pub(super) fn offer_undo(&mut self, label: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.offer_undo_for(label, None, cx);
    }

    /// `offer_undo`, with a bar that fills for `countdown` (and the pill shown as long), as
    /// the update's progress bar does: for a message being sent, the time left to take it
    /// back.
    pub(super) fn offer_undo_for(
        &mut self,
        label: impl Into<SharedString>,
        countdown: Option<Duration>,
        cx: &mut Context<Self>,
    ) {
        // Something else to undo now: Z no longer schedules a cancelled message again.
        self.undo_unscheduled = None;
        // A message being sent stays until it is sent (`show_sent`); this is in case it
        // never says.
        let shown = countdown.map_or(Duration::from_secs(6), |c| c + Duration::from_secs(60));
        let label: SharedString = label.into();
        // Wide enough for the label, the Undo button and the padding; 300 at least.
        let width = (text_width(&label, 13., crate::theme::SANS, cx) + 150.)
            .clamp(300., 460.)
            .ceil();
        // Room for the bar under the label and the button.
        let size = (width, if countdown.is_some() { 62. } else { 44. });
        self.close_undo(cx);
        // Over the message window it was done in, when it was (a reply discarded there):
        // a notice of the main window would bring the main window in front of it.
        let over = self
            .desk_at
            .and_then(|key| self.window_frames.get(&key).copied());
        // On the display of the window it is placed by: a message window may be on another
        // screen than the main one.
        let Some((frame, display)) =
            over.or_else(|| self.frame.map(|f| (self.popup_frame(f), self.display)))
        else {
            return;
        };
        let lift = if over.is_some() {
            0.
        } else {
            self.update_lift()
        };
        let origin = gpui::point(
            frame.origin.x + (frame.size.width - to_screen(size.0)) / 2. - to_screen(MENU_MARGIN),
            frame.origin.y + frame.size.height
                - to_screen(size.1 + 24. + lift)
                - to_screen(MENU_MARGIN),
        );
        let owner = cx.weak_entity();
        let dark = self.dark;
        // Keyboard focus stays in the main window, so ⌘Z still reaches it. Over a message
        // window it is a pop-up still: only the main window draws notices itself.
        let opened = open_notice(
            cx,
            over.is_none().then_some((size, 24. + lift)),
            gpui::Bounds::new(
                origin,
                gpui::size(
                    to_screen(size.0 + 2. * MENU_MARGIN),
                    to_screen(size.1 + 2. * MENU_MARGIN),
                ),
            ),
            display,
            // Comes in smoothly, and stays with its window.
            |window| {
                if over.is_some() {
                    crate::popup::enter_over_key(window);
                } else {
                    crate::popup::enter(window, true);
                }
            },
            |window, cx| {
                cx.new(|cx| {
                    // A window of its own goes away by itself too, so it can never be left
                    // behind.
                    if let Some(window) = window {
                        cx.spawn_in(window, async move |_, cx| {
                            cx.background_executor().timer(shown).await;
                            cx.update(|window, _| crate::popup::leave(window)).ok();
                            cx.background_executor()
                                .timer(std::time::Duration::from_secs_f64(crate::popup::FADE))
                                .await;
                            cx.update(|window, _| window.remove_window()).ok();
                        })
                        .detach();
                    }
                    UndoToast {
                        owner,
                        label,
                        dark,
                        countdown,
                        can_undo: true,
                        sent: None,
                    }
                })
            },
        );
        let Some(floating) = opened else {
            return;
        };
        self.undo_window = Some(floating);
        cx.notify();
        self.undo_sending = countdown.is_some();
        self.undo_gen += 1;
        let shown_gen = self.undo_gen;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(shown).await;
            this.update(cx, |this, cx| {
                if this.undo_gen == shown_gen {
                    this.close_undo(cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// Shows the current message in a small window at the bottom centre, above the email
    /// (a native view that would cover anything drawn in the main window). It goes away by
    /// itself after a few seconds, longer for longer messages.
    pub(super) fn sync_notice_window(&mut self, toast: Option<Toast>, cx: &mut Context<Self>) {
        if let Some(floating) = self.notice_window.take() {
            floating.remove(cx);
            cx.notify();
        }
        // The time to read it counts only while it is on screen.
        self.notice_gen += 1;
        let (Some(toast), Some(frame)) = (toast, self.frame.map(|f| self.popup_frame(f))) else {
            return;
        };
        let (width, height) = (toast.width, toast.height);
        // Long enough to read it.
        let seconds = (4. + toast.text.chars().count() as f32 / 25.).min(20.);
        // Above the Undo pill when that is showing too.
        let lift = if self.undo_window.is_some() { 54. } else { 0. } + self.update_lift();
        let origin = gpui::point(
            frame.origin.x + (frame.size.width - to_screen(width)) / 2. - to_screen(MENU_MARGIN),
            frame.origin.y + frame.size.height
                - to_screen(height + 24. + lift)
                - to_screen(MENU_MARGIN),
        );
        let owner = cx.weak_entity();
        let dark = self.dark;
        let opened = open_notice(
            cx,
            Some(((width, height), 24. + lift)),
            gpui::Bounds::new(
                origin,
                gpui::size(
                    to_screen(width + 2. * MENU_MARGIN),
                    to_screen(height + 2. * MENU_MARGIN),
                ),
            ),
            self.display,
            // Comes in smoothly, and stays with the main window.
            |window| crate::popup::enter(window, true),
            |_, cx| cx.new(|_| NoticeToast { owner, toast, dark }),
        );
        let Some(floating) = opened else {
            return;
        };
        self.notice_window = Some(floating);
        cx.notify();
        let shown = self.notice_gen;
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_secs_f32(seconds))
                .await;
            this.update(cx, |this, cx| {
                if this.notice_gen == shown {
                    this.notice = None;
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// The notices drawn in the main window (`NOTICES_IN_WINDOW`), each with where it sits in
    /// a window of `viewport` (design points): the bottom centre of the mail area, as their
    /// windows are placed elsewhere (`popup_frame`).
    pub(super) fn inline_notices(&self, viewport: (f32, f32)) -> Vec<(Bounds4, gpui::AnyView)> {
        let left = if self.sidebar_open { self.side_w() } else { 0. };
        let place = |floating: &dyn Fn(&Self) -> Option<(Bounds4, gpui::AnyView)>| floating(self);
        [
            place(&|this| {
                let f = this.update_window.as_ref()?;
                Some((f.inline_bounds(viewport, left)?, f.inline_view()?))
            }),
            place(&|this| {
                let f = this.undo_window.as_ref()?;
                Some((f.inline_bounds(viewport, left)?, f.inline_view()?))
            }),
            place(&|this| {
                let f = this.notice_window.as_ref()?;
                Some((f.inline_bounds(viewport, left)?, f.inline_view()?))
            }),
        ]
        .into_iter()
        .flatten()
        .collect()
    }

    /// What the main window draws over the emails and the editor, native views that would
    /// hide it, to be cut out of them (design points): its notices and its menu (a message
    /// window's menu is cut out of its own, `inline_menu_in`).
    pub(super) fn notches(&self, viewport: (f32, f32)) -> Vec<Bounds4> {
        self.inline_notices(viewport)
            .into_iter()
            .map(|(bounds, _)| bounds)
            .chain(
                crate::MAIN_WINDOW
                    .with(|main| main.get())
                    .and_then(|main| self.inline_menu_in(main)),
            )
            .collect()
    }

    /// Draws the notices of `inline_notices` over everything else in the main window.
    pub(super) fn inline_notice_views(&self, viewport: (f32, f32)) -> Vec<gpui::AnyElement> {
        self.inline_notices(viewport)
            .into_iter()
            .map(|((x, y, w, h), view)| {
                div()
                    .absolute()
                    .left(dp(x))
                    .top(dp(y))
                    .w(dp(w))
                    .h(dp(h))
                    // Clicks on it are its own, not the list's or the email's under it.
                    .occlude()
                    .child(view)
                    .into_any_element()
            })
            .collect()
    }

    /// The part of the main window (`frame`) the bottom popups centre in: the mail, right
    /// of the sidebar while it is fixed; the whole window while it hides.
    pub(super) fn popup_frame(
        &self,
        frame: gpui::Bounds<gpui::Pixels>,
    ) -> gpui::Bounds<gpui::Pixels> {
        if !self.sidebar_open {
            return frame;
        }
        let side = to_screen(self.side_w());
        gpui::Bounds::new(
            gpui::point(frame.origin.x + side, frame.origin.y),
            gpui::size(frame.size.width - side, frame.size.height),
        )
    }

    /// Shows `progress` in its window at the bottom of the main window (`placed`: its frame
    /// and look), or closes that window when there is nothing to show. The window is placed
    /// again when the main window moves or changes look, and otherwise only redrawn.
    pub(super) fn sync_update_window(
        &mut self,
        progress: Option<Pill>,
        placed: Option<UpdatePlace>,
        cx: &mut Context<Self>,
    ) {
        let (Some(progress), Some(place)) = (progress, placed) else {
            if let Some(floating) = self.update_window.take() {
                floating.remove(cx);
                cx.notify();
            }
            self.update_window_for = None;
            return;
        };
        if let Some(floating) = &self.update_window
            && UpdatePlace::holds(self.update_window_for, placed)
        {
            let redrawn = floating.update(cx, |pill, cx| {
                pill.show(progress.clone(), cx);
            });
            if redrawn.is_some() {
                return;
            }
        }
        if let Some(floating) = self.update_window.take() {
            floating.remove(cx);
        }
        let owner = cx.weak_entity();
        let UpdatePlace {
            frame,
            dark,
            size: (width, height),
        } = place;
        let origin = gpui::point(
            frame.origin.x + (frame.size.width - to_screen(width)) / 2. - to_screen(MENU_MARGIN),
            frame.origin.y + frame.size.height - to_screen(height + 24.) - to_screen(MENU_MARGIN),
        );
        // Keyboard focus stays in the main window.
        let opened = open_notice(
            cx,
            Some(((width, height), 24.)),
            gpui::Bounds::new(
                origin,
                gpui::size(
                    to_screen(width + 2. * MENU_MARGIN),
                    to_screen(height + 2. * MENU_MARGIN),
                ),
            ),
            self.display,
            // Comes in smoothly, and stays with the main window.
            |window| crate::popup::enter(window, true),
            |_, cx| cx.new(|_| UpdatePill::new(owner, progress, dark)),
        );
        self.update_window_for = opened.as_ref().and(placed);
        self.update_window = opened;
        cx.notify();
    }

    /// How far the pop-ups at the bottom of the window (Undo, notices) move up to clear an
    /// update's progress. Not at all once the update is done: its notice then takes the
    /// progress's place while that window is still on its way out.
    fn update_lift(&self) -> f32 {
        let shows = self.update_progress.is_some() || self.first_sync_pill().is_some();
        match (shows, &self.update_window_for) {
            (true, Some(place)) if self.update_window.is_some() => place.size.1 + 10.,
            _ => 0.,
        }
    }

    pub(super) fn close_undo(&mut self, cx: &mut Context<Self>) {
        self.undo_sending = false;
        if let Some(floating) = self.undo_window.take() {
            floating.remove(cx);
            cx.notify();
        }
    }

    /// Changes the pill of a message being sent, if it is on screen.
    pub(super) fn update_sending_toast(
        &mut self,
        change: impl FnOnce(&mut UndoToast),
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(floating) = self.undo_window.as_ref().filter(|_| self.undo_sending) else {
            return false;
        };
        floating
            .update(cx, |toast, cx| {
                change(toast);
                cx.notify();
            })
            .is_some()
    }

    /// The message went: its pill says "Sent" in place of a notice of its own, then goes
    /// by itself. False when there is no pill to say it (the caller says it another way).
    pub(super) fn show_sent(&mut self, cx: &mut Context<Self>) -> bool {
        const SHOWN: Duration = Duration::from_millis(2800);
        let said = self.update_sending_toast(
            |toast| {
                toast.can_undo = false;
                toast.sent = Some(t!("actions-menu-sent"));
            },
            cx,
        );
        if !said {
            return false;
        }
        let shown_gen = self.undo_gen;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SHOWN).await;
            this.update(cx, |this, cx| {
                if this.undo_gen == shown_gen {
                    this.close_undo(cx);
                }
            })
            .ok();
        })
        .detach();
        true
    }

    /// The Labels or More menu, dropped under its toolbar button.
    pub(super) fn menu_view(&self, t: &Theme, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let menu = self.menu?;
        let hover = t.hover;
        let item = move |id: usize, icon_name: &str, label: SharedString, tint: Hsla| {
            div()
                .id(("menu-item", id))
                .press(t)
                .flex()
                .items_center()
                .gap(dp(10.))
                .px(dp(10.))
                .py(dp(7.))
                .rounded(dp(8.))
                .cursor_pointer()
                .hover(move |s| s.bg(hover))
                .child(icon(icon_name, 16., tint))
                .child(div().flex_1().child(label))
        };
        let panel = div()
            .id("menu")
            .absolute()
            .top(dp(50.))
            .flex()
            .flex_col()
            .min_w(dp(220.))
            .p(dp(6.))
            .rounded(dp(12.))
            .bg(t.raised)
            .border_1()
            .border_color(t.border_strong)
            .shadow(vec![shadow(t.shadow, 14., 36., -6.)])
            .occlude()
            // Any click outside the menu closes it.
            .on_mouse_down_out(cx.listener(move |this, _, _, cx| {
                this.menu = None;
                this.menu_dismissed = Some((menu, std::time::Instant::now()));
                cx.notify();
            }));
        Some(match menu {
            // These menus only exist as pop-up windows.
            Menu::Row(_)
            | Menu::MoveTo
            | Menu::Label(_)
            | Menu::EveryLabel(_)
            | Menu::From
            | Menu::Signature
            | Menu::Copy
            | Menu::Mailbox(_)
            | Menu::Hidden(_) => {
                return None;
            }
            Menu::Labels => panel
                .left(dp(150.))
                .when(self.labels.is_empty(), |d| {
                    d.child(div().px(dp(10.)).py(dp(7.)).text_color(t.text3).child(
                        if self.is_demo() {
                            t!("actions-menu-labels-need-account")
                        } else {
                            t!("actions-menu-no-labels")
                        },
                    ))
                })
                .children(
                    self.labels
                        .iter()
                        .enumerate()
                        .take(12)
                        .map(|(index, label)| {
                            item(
                                index,
                                "tag",
                                short(&label.name, 28),
                                self.label_tint(t, &self.account_id, index),
                            )
                            .on_click(cx.listener(
                                move |this, _, _, cx| this.menu_choice(Menu::Labels, index, cx),
                            ))
                        }),
                ),
            Menu::More => {
                panel
                    .right(dp(20.))
                    .children(self.more_menu().into_iter().enumerate().map(
                        |(index, (_, icon, label))| {
                            item(index, icon, label, t.text2).on_click(cx.listener(
                                move |this, _, _, cx| this.menu_choice(Menu::More, index, cx),
                            ))
                        },
                    ))
            }
        })
    }
}

/// A mouse button is down away from `menu` (design points in `window`), anywhere on the
/// screen: over the app, over a native view in it, or past the window.
fn pressed_outside(window: &Window, menu: Bounds4) -> bool {
    #[cfg(target_os = "linux")]
    {
        let Some((x, y, true)) = crate::gtk_loop::pointer() else {
            return false;
        };
        let Some((left, top, _, _)) = crate::gtk_loop::frame(window) else {
            return false;
        };
        // X11 pixels to design points.
        let per_point = window.scale_factor() * crate::ui::zoom();
        let (x, y) = ((x - left) as f32 / per_point, (y - top) as f32 / per_point);
        let (mx, my, mw, mh) = menu;
        !(mx..=mx + mw).contains(&x) || !(my..=my + mh).contains(&y)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (window, menu);
        false
    }
}

/// The ⋯ menu's way to Snooze's "Only if nobody replies", which opens the menu of times.
fn remind_item() -> (MoreAction, &'static str, SharedString) {
    (
        MoreAction::Remind,
        "bell",
        t!("actions-menu-remind-if-no-reply"),
    )
}

/// The ⋯ menu's read item: Mark as read for unread mail, else Mark as unread.
fn read_item(unread: bool) -> (MoreAction, &'static str, SharedString) {
    if unread {
        (
            MoreAction::ToggleRead,
            "mail-open",
            t!("actions-menu-mark-read"),
        )
    } else {
        (
            MoreAction::ToggleRead,
            "mail-dot",
            t!("actions-menu-mark-unread"),
        )
    }
}

/// A signature's name as shown: one without a name still has something to click.
pub(super) fn signature_name(name: &str) -> SharedString {
    if name.trim().is_empty() {
        t!("actions-menu-untitled-signature")
    } else {
        SharedString::from(name.to_string())
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_bottom_card_stays_when_the_window_only_moves() {
        let place = |x: f32, width: f32, dark: bool| super::UpdatePlace {
            frame: gpui::Bounds::new(
                gpui::point(gpui::px(x), gpui::px(40.)),
                gpui::size(gpui::px(width), gpui::px(800.)),
            ),
            dark,
            size: (320., 64.),
        };
        let held = |a, b| super::UpdatePlace::holds(a, b);
        assert!(held(
            Some(place(0., 1200., true)),
            Some(place(300., 1200., true))
        ));
        assert!(!held(
            Some(place(0., 1200., true)),
            Some(place(0., 900., true))
        ));
        assert!(!held(
            Some(place(0., 1200., true)),
            Some(place(0., 1200., false))
        ));
        assert!(!held(None, Some(place(0., 1200., true))));
        assert!(!held(Some(place(0., 1200., true)), None));
        assert!(held(None, None));
    }

    use super::*;
    use crate::settings::{Alias, AliasSource};

    fn alias(address: &str, name: &str) -> Alias {
        Alias {
            address: address.into(),
            name: name.into(),
            source: AliasSource::Typed,
            ..Alias::default()
        }
    }

    #[test]
    fn from_lists_each_account_then_its_aliases_then_edit() {
        let accounts = vec![
            (
                "a".to_string(),
                "mira@northwind.studio".to_string(),
                vec![
                    alias("launch@northwind.studio", "Northwind Launch"),
                    alias("hello@northwind.studio", ""),
                ],
            ),
            ("b".to_string(), "mira.kovac@gmail.com".to_string(), vec![]),
        ];
        let choices = from_choices(&accounts);
        let address = |account: &str, alias: Option<(&str, &str)>| FromChoice::Address {
            account: account.into(),
            alias: alias.map(|(address, name)| mail::Person {
                name: name.into(),
                address: address.into(),
            }),
        };
        assert_eq!(
            choices,
            [
                address("a", None),
                address("a", Some(("launch@northwind.studio", "Northwind Launch"))),
                address("a", Some(("hello@northwind.studio", ""))),
                address("b", None),
                FromChoice::Edit,
            ]
        );
        // A hairline before each account but the first, and before Edit.
        let rows: Vec<FromRow> = choices
            .iter()
            .map(|choice| match choice {
                FromChoice::Address { alias: None, .. } => FromRow::Account {
                    email: String::new(),
                    photo: None,
                    on: false,
                },
                FromChoice::Address { alias: Some(_), .. } => FromRow::Alias {
                    address: String::new(),
                    name: String::new(),
                    on: false,
                },
                FromChoice::Edit => FromRow::Edit,
            })
            .collect();
        let dividers: Vec<usize> = (0..rows.len())
            .filter(|&i| divider_before(&rows, i))
            .collect();
        assert_eq!(dividers, [3, 4]);
    }
}
