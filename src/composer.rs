//! The composer: writing a message (new, reply, forward or a draft), floating over the mail,
//! under the conversation it answers or in a window of its own. Its state, its fields and editor, saving it as a draft,
//! and how it is drawn. Sending is in `outgoing.rs`.

use super::*;

/// A point or a size, in window points.
type Xy = (f32, f32);

/// Where something is drawn (x, y, width, height), in window points.
type Area = (f32, f32, f32, f32);

/// What a click on one of an attachment chip's buttons does.
type OnClick = Box<dyn Fn(&gpui::ClickEvent, &mut Window, &mut App)>;

/// The attachment row's fold: how tall its chips are when every line shows, as last laid
/// out, and the open or fold under way (the height it started from, since when, and whether
/// it is folding). The composer is drawn from `&self`, so these are cells.
#[derive(Default)]
pub(super) struct FilesFold {
    full: std::cell::Cell<f32>,
    moving: std::cell::Cell<Option<(f32, std::time::Instant, bool)>>,
    /// Where the open row is scrolled to, for its fades.
    scroll: gpui::ScrollHandle,
    /// Where it was scrolled to when it began to fold (px, negative down the list): the fold
    /// takes it back to the top on the same curve, so it settles on the first line.
    scroll_from: std::cell::Cell<f32>,
}

/// One line of attachment chips: as tall as a chip.
const FILES_LINE: f32 = 28.;

/// The most the attachment row opens to: three lines and half of the next, which says
/// there is more to scroll to.
const FILES_MAX: f32 = FILES_LINE * 3.5 + 8. * 3.;

/// The space over and under the attachment row's chips.
const FILES_PAD: f32 = 12.;

/// The open composer: two single-line fields and a body made of one field per line.
pub(super) struct Composer {
    /// Tells composers apart while one is still finishing in the background.
    pub(super) serial: u64,
    pub(super) to: Entity<TextInput>,
    pub(super) cc: Entity<TextInput>,
    pub(super) bcc: Entity<TextInput>,
    /// The Cc and Bcc fields are shown (after "Cc Bcc" is pressed, or when they have text).
    pub(super) show_cc: bool,
    /// The "Cc Bcc" button, which Tab stops on.
    pub(super) cc_pill: FocusHandle,
    /// The From account button, a Tab stop when there is an account to change to.
    pub(super) from_focus: FocusHandle,
    /// Finished addresses in To, Cc and Bcc, shown as pills; the fields hold only what is
    /// still being typed.
    pub(super) chips: [Vec<String>; 3],
    /// Address suggestions under a recipient field.
    pub(super) suggest: Option<Suggest>,
    /// Generation counter for debounced Exchange directory (GAL) lookups.
    pub(super) directory_serial: u64,
    /// Files picked or dropped in.
    pub(super) files: Vec<mail::OutgoingFile>,
    /// The attachment row shows every line of chips, not only the first.
    pub(super) files_open: bool,
    pub(super) files_fold: std::rc::Rc<FilesFold>,
    /// Files already in Gmail: attached to the draft being edited, or to the message being
    /// forwarded. Only the account they are in can read them.
    pub(super) kept: Vec<mail::Attachment>,
    /// The account From is changing to (and the alias of it picked, if one was), while
    /// `kept` is read from the one it is leaving (see `Nimbra::set_compose_account`).
    pub(super) moving_to: Option<(String, Option<mail::Person>)>,
    /// Counts edits; the draft is saved a moment after the last one.
    pub(super) edits: u64,
    /// The edit count the saved draft has.
    pub(super) saved_edits: u64,
    /// What to do once the draft is saved.
    pub(super) after_save: Option<After>,
    /// Written in the formatted editor (a web view) rather than the plain line fields.
    pub(super) rich: bool,
    /// The editor's content, as HTML and as plain text.
    pub(super) html: String,
    pub(super) text: String,
    /// The signature under what is written, kept apart from it: its id (empty for one a
    /// draft was saved with that Settings no longer has) and its cleaned HTML. `None`: no
    /// signature. Only a formatted message has one.
    pub(super) signature: Option<(String, String)>,
    /// The signature changed and the editor still shows the old one.
    pub(super) show_signature: bool,
    /// Content still to be put into the editor.
    pub(super) load: Option<String>,
    /// Bold, italic, underline, bullets, numbers at the cursor.
    pub(super) format: [bool; 5],
    /// Put the keyboard in the message body once the editor shows it.
    pub(super) focus_body: bool,
    pub(super) subject: Entity<TextInput>,
    pub(super) lines: Vec<Entity<TextInput>>,
    pub(super) reply: Option<mail::ReplyTo>,
    /// The conversation a reply or forward answers, by account then thread id: marked done
    /// once it is sent when Settings › Composing says so.
    pub(super) answers: Option<(String, String)>,
    /// A reply's own account and its thread there, once From changed: a reply written from
    /// another account has no thread in it (only its reply headers), and has it again when
    /// From changes back.
    pub(super) reply_home: Option<(String, String)>,
    /// The Gmail draft being edited, if this message was saved or opened from Drafts.
    pub(super) draft_id: Option<String>,
    /// The user decided to keep this as a draft: opened from Drafts, or saved with Save
    /// draft (the button, the close question or ⌘S). Closing it then saves without asking;
    /// a draft is deleted with its Delete or Discard buttons. A new message that was only
    /// saved in the background (typing paused) has not been decided on, and still asks.
    pub(super) keep_draft: bool,
    /// The thread its row has in Drafts, to show its edits there at once when it is saved;
    /// `listed_new`: a row made up for it until Drafts is listed again (a new draft).
    pub(super) listed_as: Option<String>,
    pub(super) listed_new: bool,
    /// The thread its last save put it in, as Gmail answered (`SavedDraft`): what Drafts
    /// lists it under from then on.
    pub(super) saved_thread: Option<String>,
    /// When it was last known to be in Drafts, in milliseconds since 1970 (opened, or saved
    /// here): a draft gone since then that was sent at or after it went out elsewhere.
    pub(super) in_drafts_at: i64,
    /// When Drafts was last asked whether it still has the draft (`recheck_drafts`).
    pub(super) checked_at: i64,
    /// The message under the composer is about a failed save, and goes with the next one
    /// that works.
    pub(super) save_failed: bool,
    /// The account it is written from, when not the one shown (a reply in All inboxes).
    pub(super) account: Option<String>,
    /// The alias of that account it is sent from, with its name (`settings::Alias`);
    /// `None` for the account's own address.
    pub(super) from: Option<mail::Person>,
    /// The earlier message a draft quotes or forwards. Kept out of the editor behind a
    /// "…" toggle and added back when the message is saved or sent.
    pub(super) quoted: Option<String>,
    /// A saved draft's own quote block, as it was in its HTML (`editor::draft_parts`): sent
    /// as it is under what was written, so saving again never rebuilds or repeats it.
    pub(super) quoted_html: Option<String>,
    pub(super) show_quoted: bool,
    pub(super) saving: bool,
    /// What the last save left in Gmail, set by the thread that saved it (for quitting).
    pub(super) saved_as: SavedAs,
    /// The last save succeeded (shown in the footer).
    pub(super) saved: bool,
    /// Fills a window of its own instead of floating over the mail.
    pub(super) full: bool,
    /// The pointer is over a button of the editor's page ("•••", the signature's handle):
    /// the editor's space shows the pointing hand (`EditorEvent::Pointer`).
    pub(super) pointing: bool,
    /// A reply's conversation, under which it is written in the main window's reading
    /// pane while that conversation is open (`Nimbra::compose_docked`); `docked`: it is
    /// there, not floating (the pop-out button).
    pub(super) dock_on: Option<ThreadKey>,
    pub(super) docked: bool,
    /// Where the docked composer was last drawn, for the Send later menu to open by its
    /// button.
    pub(super) dock_rect: std::rc::Rc<std::cell::Cell<Option<Area>>>,
    /// Docked, the conversation's column it keeps to: its width and side padding, as last
    /// drawn, for the editor's text to line up with the fields (`compose_view`).
    pub(super) dock_column: std::cell::Cell<Option<(f32, f32)>>,
    /// Top-left corner of the floating card; `None` until it is first laid out, centred.
    pub(super) position: Option<(f32, f32)>,
    pub(super) size: (f32, f32),
    /// An in-progress move or resize: what, where the mouse started, and the card's
    /// position and size at that moment.
    pub(super) grab: Option<(Grab, Xy, Xy, Xy)>,
    pub(super) sending: bool,
    pub(super) error: Option<SharedString>,
    /// The message window it was discarded in, for Undo to bring it back there.
    pub(super) discarded_in: Option<gpui::AnyWindowHandle>,
    pub(super) _subscriptions: Vec<gpui::Subscription>,
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum ComposeKind {
    New,
    Reply,
    ReplyAll,
    Forward,
    /// A forward with the message as it arrived attached as a `.eml`, nothing quoted.
    ForwardAsAttachment,
}

impl ComposeKind {
    /// What an answer of this kind is to the engine (a new message is none: `Reply`).
    pub(super) fn answer(self) -> nimbra_core::composing::Answer {
        use nimbra_core::composing::Answer;
        match self {
            ComposeKind::Forward => Answer::Forward,
            ComposeKind::ForwardAsAttachment => Answer::ForwardAsAttachment,
            ComposeKind::ReplyAll => Answer::ReplyAll,
            ComposeKind::New | ComposeKind::Reply => Answer::Reply,
        }
    }
}

/// What the mouse is doing to the floating composer.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Grab {
    Move,
    /// Resizing from an edge or corner: which way each side moves (-1 the left or top
    /// edge, 1 the right or bottom one, 0 that axis stays).
    Resize(i8, i8),
}

pub(super) const COMPOSER_MIN: (f32, f32) = (460., 320.);

/// What the editor's page was last styled for: dark, full page, the colours (custom ones
/// change without the set changing), and docked, the column it keeps to (width, side
/// padding).
pub(super) type EditorLook = (bool, bool, [Hsla; 6], Option<(f32, f32)>);

/// How tall a docked composer is in a window this tall: at least its fields, a few lines
/// and its footer, and never so tall that the conversation above it has no room.
fn dock_height(height: f32, window: f32) -> f32 {
    height.min(window - 240.).max(300.)
}

/// Address suggestions for one recipient field.
pub(super) struct Suggest {
    pub(super) field: Field,
    pub(super) people: Vec<mail::Person>,
    pub(super) selected: usize,
}

/// Something to do once a composer's draft is saved.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum After {
    /// Send it at this time (milliseconds since the epoch).
    Schedule(i64),
}

/// How the ids of rows made up for new drafts start (`show_in_drafts`): never a
/// provider's thread id.
const MADE_UP: &str = "nimbra-draft-";

/// Whether two subjects are the same as shown: no subject at all and Gmail's
/// "(no subject)" are one.
fn same_subject(a: &str, b: &str) -> bool {
    let plain = |s: &str| {
        let s = s.trim();
        if s.eq_ignore_ascii_case("(no subject)") {
            String::new()
        } else {
            s.to_string()
        }
    };
    plain(a) == plain(b)
}

/// Moves the rows of thread `old` of `account` (rows name their account when it is not
/// `shown`) to thread `new`, in place. One of them, as it is now.
fn rethread<'a>(
    rows: impl Iterator<Item = &'a mut Mail>,
    shown: &str,
    account: &str,
    old: &str,
    new: &str,
) -> Option<Mail> {
    let mut moved = None;
    for mail in rows
        .filter(|m| m.id.as_deref() == Some(old))
        .filter(|m| m.account.as_deref().unwrap_or(shown) == account)
    {
        mail.id = Some(new.to_string());
        moved.get_or_insert_with(|| mail.clone());
    }
    moved
}

/// Whether a row's thread id is one made up for a new draft: never sent to the provider.
pub(super) fn made_up(id: &str) -> bool {
    id.starts_with(MADE_UP)
}

/// Gmail gave a draft that was just saved a new message, so asking for it by what was
/// listed can be answered "not found" for a moment.
#[derive(Debug)]
pub(super) struct StillSaving;

impl std::fmt::Display for StillSaving {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&t!("compose-still-saving"))
    }
}

impl std::error::Error for StillSaving {}

/// A draft asked for right after a save: `call`, and once more after `wait` if the answer
/// was "not found" (`gone`), as its new message may not have been listed yet. Not found
/// twice, it is `StillSaving` rather than the server's own words. Blocking.
pub(super) fn once_more<T>(
    mut call: impl FnMut() -> anyhow::Result<T>,
    gone: impl Fn(&anyhow::Error) -> bool,
    wait: impl FnOnce(),
) -> anyhow::Result<T> {
    match call() {
        Err(error) if gone(&error) => {
            wait();
            call().map_err(|error| {
                if gone(&error) {
                    StillSaving.into()
                } else {
                    error
                }
            })
        }
        answer => answer,
    }
}

/// How many drafts saved this session are opened by their id (`saved_drafts`).
const SAVED_DRAFTS_KEPT: usize = 256;

/// How long a draft asked for just after a save waits before it is asked for again.
const ONCE_MORE_AFTER: Duration = Duration::from_millis(1500);

/// A composer that is off screen but still has work to finish.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Parked {
    /// Closed; kept until its last edits are saved.
    Closing,
    /// Sent, waiting out the undo delay.
    Sending,
    /// Being sent now; brought back if sending fails.
    InFlight,
    /// Discarded, waiting out the undo delay before its draft is deleted.
    Discarded,
}

impl Composer {
    pub(super) fn input(&self, field: Field) -> Option<Entity<TextInput>> {
        match field {
            Field::To => Some(self.to.clone()),
            Field::Cc => Some(self.cc.clone()),
            Field::Bcc => Some(self.bcc.clone()),
            Field::Subject => Some(self.subject.clone()),
            Field::Line(index) => self.lines.get(index).cloned(),
        }
    }

    /// Where a recipient field keeps its pills.
    pub(super) fn slot(field: Field) -> Option<usize> {
        match field {
            Field::To => Some(0),
            Field::Cc => Some(1),
            Field::Bcc => Some(2),
            _ => None,
        }
    }

    /// A recipient field's pills and typed text, as one comma-separated list.
    pub(super) fn recipients(&self, field: Field, cx: &App) -> String {
        let (Some(slot), Some(input)) = (Self::slot(field), self.input(field)) else {
            return String::new();
        };
        let typed = input.read(cx).text();
        self.chips[slot]
            .iter()
            .map(String::as_str)
            .chain(std::iter::once(typed.trim()).filter(|t| !t.is_empty()))
            .collect::<Vec<_>>()
            .join(", ")
    }

    /// Turns the finished addresses typed in a recipient field into pills. `all` also takes
    /// the part after the last comma (on Tab, Enter, or when filled in by the app). Anything
    /// that is not a valid address stays as text, to be corrected.
    pub(super) fn chipify(&mut self, field: Field, all: bool, cx: &mut App) {
        let (Some(slot), Some(input)) = (Self::slot(field), self.input(field)) else {
            return;
        };
        let text = input.read(cx).text();
        let mut parts: Vec<&str> = text.split([',', ';']).collect();
        let last = if all { "" } else { parts.pop().unwrap_or("") };
        let mut keep: Vec<String> = Vec::new();
        for part in parts {
            let part = part.trim();
            if part.is_empty() {
                continue;
            }
            match mail::addresses(part) {
                Ok(found) if !found.is_empty() => {
                    for address in found {
                        if !self.chips[slot]
                            .iter()
                            .any(|c| c.eq_ignore_ascii_case(&address))
                        {
                            self.chips[slot].push(address);
                        }
                    }
                }
                _ => keep.push(part.to_string()),
            }
        }
        let mut rest = keep.join(", ");
        if !last.trim().is_empty() {
            if !rest.is_empty() {
                rest.push_str(", ");
            }
            rest.push_str(last.trim_start());
        }
        if rest != text {
            input.update(cx, |input, cx| input.set(rest, usize::MAX, cx));
        }
        self.sync_placeholder(field, cx);
    }

    /// The To field's hint shows only while it has no pills.
    pub(super) fn sync_placeholder(&self, field: Field, cx: &mut App) {
        if let (Field::To, Some(input)) = (field, self.input(field)) {
            let hint = if self.chips[0].is_empty() {
                "name@example.com"
            } else {
                ""
            };
            input.update(cx, |input, cx| input.set_placeholder(hint, cx));
        }
    }

    /// The signature's HTML, when the message has one.
    fn signature_html(&self) -> Option<&str> {
        self.signature
            .as_ref()
            .map(|(_, html)| html.as_str())
            .filter(|_| self.rich)
    }

    /// The thread its draft is in, as far as it knows: where a message sent from it
    /// elsewhere shows up.
    fn draft_thread(&self) -> Option<String> {
        self.saved_thread
            .clone()
            .or_else(|| self.listed_as.clone().filter(|_| !self.listed_new))
            .or_else(|| self.reply.as_ref().map(|r| r.thread_id.clone()))
            .filter(|t| !t.is_empty())
    }

    /// The message as it would be saved or sent.
    pub(super) fn outgoing(&self, cx: &App) -> mail::Outgoing {
        let html = self.rich.then(|| match &self.quoted_html {
            Some(quote) => {
                crate::editor::message_html_quoting(&self.html, self.signature_html(), quote)
            }
            None => crate::editor::message_html(
                &self.html,
                self.signature_html(),
                self.quoted.as_deref(),
            ),
        });
        mail::Outgoing {
            to: self.recipients(Field::To, cx),
            cc: self.recipients(Field::Cc, cx),
            bcc: self.recipients(Field::Bcc, cx),
            subject: self.subject.read(cx).text(),
            body: self.body(cx),
            html,
            files: self.files.clone(),
            kept: self.kept.clone(),
            reply: self.reply.clone(),
            from: self.from.clone(),
            // Filled in as it goes (`sent_as`).
            reply_to: None,
        }
    }

    /// The quote block as it is sent (`outgoing`), which the editor shows and edits.
    pub(super) fn quote_block(&self) -> Option<String> {
        self.quoted_html.clone().or_else(|| {
            let html = crate::editor::message_html("", None, self.quoted.as_deref());
            crate::editor::draft_parts(&html).map(|(_, quote)| quote)
        })
    }

    /// Anything typed or attached.
    pub(super) fn has_content(&self, cx: &App) -> bool {
        (self.rich && !self.text.trim().is_empty())
            || self.chips.iter().any(|c| !c.is_empty())
            || !self.files.is_empty()
            || !self.kept.is_empty()
            || [&self.to, &self.cc, &self.bcc, &self.subject]
                .iter()
                .chain(self.lines.iter().collect::<Vec<_>>().iter())
                .any(|input| !input.read(cx).text().trim().is_empty())
    }

    pub(super) fn dirty(&self) -> bool {
        self.edits != self.saved_edits
    }

    /// The whole message text: the edited lines, the signature after the usual "-- "
    /// line, then the quoted earlier message.
    pub(super) fn body(&self, cx: &App) -> String {
        let mut body = if self.rich {
            self.text.trim_end().to_string()
        } else {
            self.lines
                .iter()
                .map(|line| line.read(cx).text())
                .collect::<Vec<_>>()
                .join("\n")
        };
        if let Some(signature) = self.signature_html() {
            let text = crate::signature::to_text(signature);
            if !text.is_empty() {
                body.push_str("\n\n-- \n");
                body.push_str(&text);
            }
        }
        if let Some(quoted) = &self.quoted {
            body.push_str("\n\n");
            body.push_str(quoted);
        }
        body
    }
}

/// Which composer field an event came from.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Field {
    To,
    Cc,
    Bcc,
    Subject,
    Line(usize),
}

actions!(
    compose_pill,
    [
        /// Tab on the "Cc Bcc" button (or From): the next place in the composer.
        PillNext,
        /// Shift-Tab on it: the place before.
        PillPrev,
        /// Space or Return on it: show Cc and Bcc and go into Cc (From: open its menu).
        PillOpen,
    ]
);

/// The keys of the composer's "Cc Bcc" and From buttons. In their own context, the
/// deepest there, so they win over the app's (Space pages the reader).
pub(crate) fn pill_bindings() -> Vec<gpui::KeyBinding> {
    let mut keys = Vec::new();
    for context in [Some("ComposePill"), Some("ComposeFrom")] {
        keys.extend([
            gpui::KeyBinding::new("tab", PillNext, context),
            gpui::KeyBinding::new("shift-tab", PillPrev, context),
            gpui::KeyBinding::new("space", PillOpen, context),
            gpui::KeyBinding::new("enter", PillOpen, context),
        ]);
    }
    // From is a pop-up button: ↑ and ↓ open its menu too, as on the Mac.
    keys.push(gpui::KeyBinding::new("down", PillOpen, Some("ComposeFrom")));
    keys.push(gpui::KeyBinding::new("up", PillOpen, Some("ComposeFrom")));
    keys
}

/// A place the keyboard can be in the composer, in the order Tab walks them.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Stop {
    /// The From account button, when there is another account to send from.
    From,
    To,
    /// The "Cc Bcc" button, while the two fields are hidden.
    ShowCc,
    Cc,
    Bcc,
    Subject,
    Body,
}

/// What the Tab order depends on.
#[derive(Clone, Copy)]
pub(super) struct Places {
    /// From can change (more than one account).
    pub(super) from: bool,
    /// The Cc and Bcc fields are shown.
    pub(super) cc: bool,
}

impl Stop {
    /// Every place in order. `buttons` false leaves From and "Cc Bcc" out: Return and the
    /// arrows go field to field.
    fn order(places: Places, buttons: bool) -> Vec<Stop> {
        [
            (Stop::From, buttons && places.from),
            (Stop::To, true),
            (Stop::ShowCc, buttons && !places.cc),
            (Stop::Cc, places.cc),
            (Stop::Bcc, places.cc),
            (Stop::Subject, true),
            (Stop::Body, true),
        ]
        .into_iter()
        .filter_map(|(stop, shown)| shown.then_some(stop))
        .collect()
    }

    /// The place `by` steps from this one (1 next, -1 before), round from the end to the
    /// start. A place not in the order (a button just hidden) counts from To.
    pub(super) fn step(self, places: Places, buttons: bool, by: isize) -> Stop {
        let order = Self::order(places, buttons);
        let at = order
            .iter()
            .position(|s| *s == self)
            .or_else(|| order.iter().position(|s| *s == Stop::To))
            .unwrap_or(0) as isize;
        let n = order.len() as isize;
        order[(at + by).rem_euclid(n) as usize]
    }

    fn of(field: Field) -> Stop {
        match field {
            Field::To => Stop::To,
            Field::Cc => Stop::Cc,
            Field::Bcc => Stop::Bcc,
            Field::Subject => Stop::Subject,
            Field::Line(_) => Stop::Body,
        }
    }
}

impl Nimbra {
    fn new_field(
        &mut self,
        field: Field,
        placeholder: &str,
        cx: &mut Context<Self>,
    ) -> (Entity<TextInput>, gpui::Subscription) {
        let t = self.theme();
        let placeholder = placeholder.to_string();
        let input = cx.new(|cx| TextInput::new(cx, &placeholder, t.faint, t.violet));
        // Lines move around as the body is edited, so events look their line up by entity.
        let subscription = cx.subscribe(&input, move |this, input, event: &InputEvent, cx| {
            let field = match field {
                Field::Line(_) => this
                    .compose
                    .as_ref()
                    .and_then(|c| c.lines.iter().position(|line| *line == input))
                    .map(Field::Line),
                other => Some(other),
            };
            if let Some(field) = field {
                match event {
                    InputEvent::Changed => this.field_changed(field, cx),
                    event => this.field_event(field, event, cx),
                }
            }
        });
        (input, subscription)
    }

    /// Opens the composer, empty or as a reply to the open thread.
    pub(super) fn open_compose(&mut self, kind: ComposeKind, cx: &mut Context<Self>) {
        // A scheduled message is the user's own: nothing to reply to or forward.
        if kind != ComposeKind::New && self.in_scheduled() {
            return;
        }
        self.leave_sidebar(cx);
        let source = self
            .mails
            .get(self.selected)
            .filter(|_| !self.visible().is_empty())
            .map(Source::latest);
        self.open_compose_from(kind, source, cx);
    }

    /// Opens the composer to reply to, reply to all on, or forward one message.
    pub(super) fn open_compose_from(
        &mut self,
        kind: ComposeKind,
        source: Option<Source>,
        cx: &mut Context<Self>,
    ) {
        self.menu = None;
        // Not under a sheet or dialog (⌘N, the Dock): it would open beneath it.
        if self.compose.is_some() || self.palette || self.modal_open() {
            return;
        }
        let (to, s1) = self.new_field(Field::To, "name@example.com", cx);
        let (subject, s2) = self.new_field(Field::Subject, &t!("compose-subject"), cx);
        let (line, s3) = self.new_field(Field::Line(0), &t!("compose-body-placeholder"), cx);
        let (cc, s4) = self.new_field(Field::Cc, "", cx);
        let (bcc, s5) = self.new_field(Field::Bcc, "", cx);
        self.composer_serial += 1;
        let mut composer = Composer {
            serial: self.composer_serial,
            to,
            cc,
            bcc,
            show_cc: false,
            cc_pill: cx.focus_handle(),
            from_focus: cx.focus_handle(),
            chips: Default::default(),
            suggest: None,
            directory_serial: 0,
            files: Vec::new(),
            files_open: false,
            files_fold: Default::default(),
            kept: Vec::new(),
            moving_to: None,
            edits: 0,
            saved_edits: 0,
            after_save: None,
            rich: !self.editor_failed,
            html: String::new(),
            text: String::new(),
            signature: None,
            show_signature: true,
            load: None,
            format: [false; 5],
            focus_body: false,
            subject,
            lines: vec![line],
            reply: None,
            answers: None,
            reply_home: None,
            full: false,
            pointing: false,
            // An answer goes under its conversation; a new message floats.
            dock_on: (kind != ComposeKind::New)
                .then(|| self.mails.get(self.selected).map(|m| self.thread_key(m)))
                .flatten(),
            // Under it, or floating, as the last reply was left (the pop-out button).
            docked: !self.composer_place.reply_floats,
            dock_rect: Default::default(),
            dock_column: Default::default(),
            position: None,
            size: (720., 520.),
            grab: None,
            draft_id: None,
            keep_draft: false,
            listed_as: None,
            listed_new: false,
            saved_thread: None,
            in_drafts_at: now_ms(),
            checked_at: 0,
            save_failed: false,
            // A new message is from the account shown; an answer from its message's.
            account: if kind == ComposeKind::New {
                self.new_message_account()
            } else {
                source.as_ref().and_then(|s| s.account.clone())
            },
            from: None,
            quoted: None,
            quoted_html: None,
            show_quoted: false,
            saving: false,
            saved_as: SavedAs::default(),
            saved: false,
            sending: false,
            error: None,
            discarded_in: None,
            _subscriptions: vec![s1, s2, s3, s4, s5],
        };
        let mut focus = composer.to.read(cx).focus_handle(cx);
        if kind != ComposeKind::New
            && let Some(source) = source
        {
            composer.answers = source.thread.clone().map(|thread| {
                let account = source
                    .account
                    .clone()
                    .unwrap_or_else(|| self.account_id.clone());
                (account, thread)
            });
            use nimbra_core::composing;
            // Who "me" is: every address of the account the message is in (in All inboxes,
            // not necessarily the one shown), its own and its aliases.
            let account = source
                .account
                .clone()
                .unwrap_or_else(|| self.account_id.clone());
            let own = self.own_addresses(&account);
            let answered = composing::answer(
                kind.answer(),
                &composing::Source {
                    subject: &source.subject,
                    sender: &source.sender,
                    header: &source.header,
                    body: &source.body,
                    html: source.html.as_deref(),
                    reply_to: source.reply_to.clone(),
                    fallback_to: source.fallback_to.clone(),
                    fallback_all: &source.fallback_all,
                },
                &own,
                &long_date(source.header.date_ms),
                self.settings.quote_replies,
            );
            composer
                .subject
                .update(cx, |input, cx| input.set(answered.subject, usize::MAX, cx));
            if matches!(
                kind,
                ComposeKind::Forward | ComposeKind::ForwardAsAttachment
            ) {
                // The forwarded message is folded behind "•••" and added when sent. Its
                // files go along: read from Gmail when it is saved or sent, and shown as
                // chips, each with a button to leave it out. With HTML it goes as it was
                // (`message_html_quoting`); the text is the plain version and the preview.
                // Forwarded as an attachment, nothing is quoted: its one file is the
                // message as it arrived (`.eml`), read the same way.
                composer.quoted = answered.quoted;
                composer.quoted_html = answered.quoted_html;
                composer.kept = answered.kept;
            } else {
                // Each address in the field it was in (reply-all keeps Cc on Cc, and on my
                // own message Bcc on Bcc), with the Cc and Bcc row open when either has one.
                composer.show_cc = !answered.cc.is_empty() || !answered.bcc.is_empty();
                for (field, list) in [
                    (Field::To, &answered.to),
                    (Field::Cc, &answered.cc),
                    (Field::Bcc, &answered.bcc),
                ] {
                    if list.is_empty() {
                        continue;
                    }
                    let text = list.join(", ");
                    if let Some(input) = composer.input(field) {
                        input.update(cx, |input, cx| input.set(text, usize::MAX, cx));
                    }
                    composer.chipify(field, true, cx);
                }
                composer.reply = answered.reply;
                // A reply goes out from the address its message was sent to, when that is
                // one of the account's aliases; when it was sent to none of the account's
                // addresses, from the one Gmail starts new mail from.
                composer.from = match composing::sent_to(&source.header, &own) {
                    Some(address) => self.alias_from(&account, &address),
                    None => self.new_message_from(&account),
                };
                // The message being answered is quoted below, folded behind "•••": as its
                // HTML when it has some (`message_html_quoting`), else as text.
                composer.quoted = answered.quoted;
                composer.quoted_html = answered.quoted_html;
                focus = composer.lines[0].read(cx).focus_handle(cx);
            }
        }
        // The editor starts empty; the signature of the address it is from is shown under
        // it. A new message starts from the address Gmail starts new mail from.
        composer.load = Some("<div><br></div>".to_string());
        let account = composer
            .account
            .clone()
            .unwrap_or_else(|| self.account_id.clone());
        if kind == ComposeKind::New {
            composer.from = self.new_message_from(&account);
        }
        composer.signature = self.default_signature_for(&account, composer.from.as_ref());
        if composer.rich
            && composer
                .lines
                .first()
                .is_some_and(|l| l.read(cx).focus_handle(cx) == focus)
        {
            composer.focus_body = true;
            focus = self.editor_focus.clone();
        }
        self.pending_focus = Some(focus);
        self.compose = Some(composer);
        // Shown in the window it is written in (`desk.rs`), floating there.
        self.compose_host = self.desk_at;
        self.compose_detached = false;
        // Docked: half the window at most, with the end of the conversation just above it
        // (a message window scrolls its own there, `MessageWindow::render`).
        if self.compose_docked() {
            let window = self.compose_window_height();
            if let Some(composer) = &mut self.compose {
                composer.size.1 = composer.size.1.min(window / 2.);
            }
            if self.compose_host.is_none() {
                self.reader_scroll.scroll_to_bottom();
            }
        }
        cx.notify();
    }

    /// Something is drawn over the composer's editor: "Save this draft?", or a sheet or
    /// dialog over the main window while the composer is in it (`modal_open`).
    pub(super) fn editor_covered(&self) -> bool {
        self.compose_ask || (self.compose_host.is_none() && self.modal_open())
    }

    /// Creates, fills, shows or hides the message editor to match the composer.
    pub(super) fn sync_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // The editor is a native view, drawn over everything GPUI draws and taking the
        // keyboard from it: under a question, a sheet or a dialog it steps aside, so that
        // shows whole and nothing typed there reaches the message.
        if self.editor_covered() {
            if let Some(editor) = &self.editor {
                editor.set_visible(false);
                editor.blur();
            }
            self.editor_keys = false;
            return;
        }
        let Some(serial) = self.compose.as_ref().filter(|c| c.rich).map(|c| c.serial) else {
            if self.editor_shown.take().is_some()
                && let Some(editor) = &self.editor
            {
                editor.set_visible(false);
                editor.blur();
            }
            return;
        };
        // The composer moved to another window: the editor is made again there (its content
        // is kept in the composer and loaded once the new one is ready).
        if self.editor.is_some() && self.editor_window != Some(window.window_handle()) {
            if let Some(editor) = self.editor.take() {
                // It may still have the keyboard of the window it leaves (a native view):
                // given back there, or typing in that window's own fields goes nowhere.
                editor.set_visible(false);
                editor.blur();
            }
            self.editor_ready = false;
            self.editor_painted = false;
            self.editor_shown = None;
            self.editor_theme = None;
            self.editor_keys = false;
        }
        if self.editor.is_none() && !self.editor_failed {
            self.editor_window = Some(window.window_handle());
            let (events, mut incoming) = futures::channel::mpsc::unbounded();
            // Its events are its window's composer's (`desk.rs`).
            let desk = self.desk_at;
            match crate::editor::EditorView::new(window, events) {
                Some(view) => {
                    self.editor = Some(std::rc::Rc::new(view));
                    cx.spawn(async move |this, cx| {
                        use futures::StreamExt as _;
                        while let Some(event) = incoming.next().await {
                            if this
                                .update(cx, |this, cx| {
                                    this.on_desk(desk, cx, |this, cx| this.editor_event(event, cx))
                                })
                                .is_err()
                            {
                                break;
                            }
                        }
                    })
                    .detach();
                }
                None => self.editor_failed = true,
            }
        }
        let Some(editor) = self.editor.clone().filter(|_| !self.editor_failed) else {
            // No editor here: fall back to the plain fields, which hold the same text.
            if let Some(composer) = &mut self.compose {
                composer.rich = false;
            }
            return;
        };
        if !self.editor_ready {
            return;
        }
        // Focus moved from the editor to one of the app's own fields (a click, Tab, ↑):
        // the web view must also give up the keyboard, or typing would still go there.
        let focused = self.editor_focus.is_focused(window);
        if self.editor_keys && !focused {
            editor.blur();
        }
        self.editor_keys = focused;
        let t = self.theme();
        let full = self.compose.as_ref().is_some_and(|c| c.full);
        let column = self
            .compose
            .as_ref()
            .filter(|_| self.compose_docked())
            .and_then(|c| c.dock_column.get());
        let look = (
            self.dark,
            full,
            [
                t.raised,
                t.text,
                t.text3,
                t.violet,
                t.border_strong,
                t.shadow,
            ],
            column,
        );
        if self.editor_theme != Some(look) {
            let css = |color: Hsla| {
                let c = color.to_rgb();
                format!(
                    "rgba({},{},{},{:.3})",
                    (c.r * 255.).round(),
                    (c.g * 255.).round(),
                    (c.b * 255.).round(),
                    c.a
                )
            };
            editor.theme(serde_json::json!({
                "--bg": css(t.raised),
                "--text": css(t.text),
                "--dim": css(t.text3),
                "--accent": css(t.violet),
                "--line": css(t.border_strong),
                "--shadow": css(t.shadow),
                "--max": match column {
                    _ if full => "860px".to_string(),
                    Some((width, _)) => format!("{width}px"),
                    None => "none".to_string(),
                },
                "--pad": if full { "24px" } else { "14px" },
                "--side": format!("{}px", column.map_or(20., |(_, side)| side)),
            }));
            self.editor_theme = Some(look);
        }
        let shown = self.editor_shown;
        let Some(composer) = self.compose.as_mut() else {
            return;
        };
        let focus = std::mem::take(&mut composer.focus_body);
        if shown != Some(serial) || composer.load.is_some() {
            let html = composer
                .load
                .take()
                .unwrap_or_else(|| composer.html.clone());
            editor.load(
                serial,
                &html,
                &composer.quote_block().unwrap_or_default(),
                focus,
            );
            composer.show_signature = true;
            self.editor_shown = Some(serial);
        } else if focus {
            editor.focus();
        }
        if std::mem::take(&mut composer.show_signature) {
            let shown = composer
                .signature
                .as_ref()
                .map(|(_, html)| crate::signature::for_display(html))
                .unwrap_or_default();
            let saved = composer
                .signature
                .as_ref()
                .and_then(|(id, _)| self.settings.signature(id));
            let name = saved
                .map(|s| super::menus::signature_name(&s.name))
                .unwrap_or_default();
            let edited = composer
                .signature
                .as_ref()
                .is_some_and(|(_, html)| saved.is_some_and(|s| &s.html != html));
            editor.signature(&shown, &name, edited);
            // Pictures not downloaded yet: shown once they are.
            let sources = composer
                .signature
                .as_ref()
                .map(|(_, html)| crate::signature::image_sources(html))
                .unwrap_or_default();
            let this = cx.entity().downgrade();
            let serial = composer.serial;
            crate::signature_images::ensure(sources, cx, move |cx| {
                this.update(cx, |this, cx| {
                    if let Some(composer) = this.composer_mut(serial) {
                        composer.show_signature = true;
                    }
                    cx.notify();
                })
                .ok();
            });
        }
        editor.set_opaque(self.editor_painted);
        editor.set_visible(true);
    }

    fn editor_event(&mut self, event: crate::editor::EditorEvent, cx: &mut Context<Self>) {
        use crate::editor::EditorEvent;
        match event {
            EditorEvent::Ready => {
                // A new page has no pointer over its buttons yet.
                if let Some(composer) = &mut self.compose {
                    composer.pointing = false;
                }
                self.editor_ready = true;
                self.editor_painted = false;
                self.editor_shown = None;
                self.editor_theme = None;
            }
            EditorEvent::SignatureEdited { session, html } => {
                let on_screen = self.compose.as_ref().is_some_and(|c| c.serial == session);
                let Some(composer) = self.composer_mut(session) else {
                    return;
                };
                let Some((_, kept)) = &mut composer.signature else {
                    return;
                };
                let html = edited_signature(&html, kept);
                if *kept != html {
                    *kept = html;
                    if on_screen {
                        self.composer_changed(cx);
                    }
                }
            }
            EditorEvent::Quoted {
                session,
                html,
                text,
            } => {
                let on_screen = self.compose.as_ref().is_some_and(|c| c.serial == session);
                let Some(composer) = self.composer_mut(session) else {
                    return;
                };
                // Sent as edited, its HTML kept; all of it deleted sends none.
                composer.quoted = edited_quote(&text);
                composer.quoted_html = composer.quoted.as_ref().map(|_| quote_block(html));
                if on_screen {
                    self.composer_changed(cx);
                }
            }
            EditorEvent::Pointer(on) => {
                if let Some(composer) = &mut self.compose
                    && composer.pointing != on
                {
                    composer.pointing = on;
                    cx.notify();
                }
            }
            EditorEvent::Painted => {
                if !self.editor_painted {
                    self.editor_painted = true;
                    cx.notify();
                }
            }
            EditorEvent::Content {
                session,
                html,
                text,
                edited,
            } => {
                let on_screen = self.compose.as_ref().is_some_and(|c| c.serial == session);
                let Some(composer) = self.composer_mut(session) else {
                    return;
                };
                let differs = composer.html != html;
                composer.html = html;
                composer.text = text;
                if edited && differs && on_screen {
                    if let Some(composer) = &mut self.compose {
                        composer.suggest = None;
                    }
                    self.composer_changed(cx);
                }
            }
            EditorEvent::Format { session, state } => {
                if let Some(composer) = self.compose.as_mut().filter(|c| c.serial == session) {
                    composer.format = state;
                }
            }
            // Covered, it never takes the keyboard from what covers it.
            EditorEvent::Focused if self.editor_covered() => {
                if let Some(editor) = &self.editor {
                    editor.blur();
                }
            }
            EditorEvent::Focused => {
                if let Some(composer) = &mut self.compose {
                    composer.suggest = None;
                }
                self.pending_focus = Some(self.editor_focus.clone());
            }
            EditorEvent::Up => self.focus_field(Field::Subject, None, cx),
            // Only Settings' signature editor asks for it (`tab_leaves`).
            EditorEvent::Down => {}
            EditorEvent::Escape => self.request_close_compose(cx),
            EditorEvent::Send => self.send_mail(cx),
            EditorEvent::Attach => self.pick_files(cx),
            // The menu opens in the window, which this event does not come with.
            EditorEvent::SendLater => {
                if let Some(handle) = self.editor_window {
                    let this = cx.entity().downgrade();
                    cx.defer(move |cx| {
                        handle
                            .update(cx, |_, window, cx| {
                                this.update(cx, |this, cx| this.open_send_later(window, cx))
                            })
                            .ok();
                    });
                }
            }
            EditorEvent::Save => self.save_draft(cx),
            EditorEvent::ToggleFull => self.toggle_compose_window(cx),
            EditorEvent::Dropped(paths) => self.attach_files(paths, cx),
            // The page asks: it cannot read the clipboard itself.
            EditorEvent::PastePlain => {
                let text = cx.read_from_clipboard().and_then(|item| item.text());
                if let (Some(text), Some(editor)) = (text, &self.editor) {
                    editor.insert_plain(&text);
                }
            }
            EditorEvent::SignatureMenu { session, at } => {
                if self.compose.as_ref().is_some_and(|c| c.serial == session) {
                    self.open_signature_menu(at, cx);
                }
            }
            // Only the signature editor in Settings edits source.
            EditorEvent::Source { .. } => {}
        }
        cx.notify();
    }

    /// The signature a message from `account` starts with, sent from `from` (one of its
    /// aliases; `None` for its own address): the alias's own when one was chosen, else the
    /// account's default.
    pub(super) fn default_signature_for(
        &self,
        account: &str,
        from: Option<&mail::Person>,
    ) -> Option<(String, String)> {
        self.settings
            .default_signature_from(account, from.map(|p| p.address.as_str()))
            .filter(|s| !s.html.trim().is_empty())
            .map(|s| (s.id.clone(), s.html.clone()))
    }

    /// Who a new message from `account` is from: the alias Gmail starts new mail from, or
    /// `None` for the account's own address.
    pub(super) fn new_message_from(&self, account: &str) -> Option<mail::Person> {
        self.account_ref(account)?.default_from()
    }

    /// The menu of the From account's signatures, under the handle above the signature
    /// (`at`, in the editor). It is a window of its own, opened once this update is over.
    fn open_signature_menu(&mut self, at: (f32, f32), cx: &mut Context<Self>) {
        let Some(handle) = self.editor_window else {
            return;
        };
        // The editor's origin and the page's place are window points (the page is not
        // zoomed with the interface); menus are placed in design points. At any interface
        // size but 100% the menu fell further right and down the further the card was
        // from the window's top left.
        let origin = self.editor_origin.get();
        let zoom = crate::ui::zoom();
        self.menu_at = ((origin.0 + at.0) / zoom, (origin.1 + at.1) / zoom + 4.);
        cx.spawn(async move |this, cx| {
            cx.update_window(handle, |_, window, cx| {
                this.update(cx, |this, cx| this.toggle_menu(Menu::Signature, window, cx))
            })
            .ok();
        })
        .detach();
    }

    /// The composer's signature changes to `id` (or, with `None`, to none).
    pub(super) fn set_compose_signature(&mut self, id: Option<String>, cx: &mut Context<Self>) {
        let signature = id.and_then(|id| {
            self.settings
                .signature(&id)
                .map(|s| (s.id.clone(), s.html.clone()))
        });
        let Some(composer) = &mut self.compose else {
            return;
        };
        if composer.signature == signature {
            return;
        }
        composer.signature = signature;
        composer.show_signature = true;
        self.composer_changed(cx);
        cx.notify();
    }

    /// Starts moving or resizing the floating composer.
    fn grab_composer(&mut self, grab: Grab, event: &gpui::MouseDownEvent, cx: &mut Context<Self>) {
        // Docked, only its height changes (`drag_composer`): it needs no place of its own,
        // and one that opened docked has none (a message window's never floated).
        let docked = self.compose_docked();
        if let Some(composer) = &mut self.compose
            && let Some(position) = composer.position.or(docked.then_some((0., 0.)))
            && !composer.full
        {
            let mouse = (from_screen(event.position.x), from_screen(event.position.y));
            composer.grab = Some((grab, mouse, position, composer.size));
            cx.notify();
            self.lift_editor(cx);
        }
    }

    /// The card is being moved or resized: the editor, a native view, reaches the screen
    /// apart from the app's drawing, so it trailed the card by a frame or two (on Linux,
    /// where X11 moves it), and resized it showed black where WebKit had yet to draw. A
    /// picture of it is drawn in its place instead, with the card, and the editor is set
    /// aside until the card is let go (`release_composer`), laid out at the size it is left
    /// at. Elsewhere no picture comes, and the editor moves itself.
    fn lift_editor(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = self.editor.clone() else {
            return;
        };
        let size = editor.shown_size();
        let (taken, picture) = futures::channel::oneshot::channel();
        editor.picture(move |picture| {
            let _ = taken.send(picture);
        });
        cx.spawn(async move |this, cx| {
            let Ok(Some(picture)) = picture.await else {
                return;
            };
            this.update(cx, |this, cx| {
                // Still being moved or resized, by the same editor's card.
                let moving = this.compose.as_ref().is_some_and(|c| c.grab.is_some());
                let same = this
                    .editor
                    .as_ref()
                    .is_some_and(|now| std::rc::Rc::ptr_eq(now, &editor));
                if moving && same {
                    this.editor_picture = Some((picture, size));
                    editor.set_aside(true);
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// Follows the mouse while the composer is grabbed, keeping it reachable on screen.
    pub(super) fn drag_composer(
        &mut self,
        event: &gpui::MouseMoveEvent,
        viewport: (f32, f32),
        cx: &mut Context<Self>,
    ) {
        if event.pressed_button != Some(MouseButton::Left) {
            self.release_composer(cx);
            return;
        }
        let docked = self.compose_docked();
        let Some(composer) = &mut self.compose else {
            return;
        };
        let Some((grab, start, position, size)) = composer.grab else {
            return;
        };
        let dx = from_screen(event.position.x) - start.0;
        let dy = from_screen(event.position.y) - start.1;
        match grab {
            // Docked: its bottom stays and the top follows the mouse (`dock_height`).
            Grab::Resize(_, _) if docked => {
                composer.size.1 = dock_height(dock_height(size.1, viewport.1) - dy, viewport.1);
            }
            Grab::Move => {
                composer.position = Some((
                    (position.0 + dx).clamp(80. - size.0, viewport.0 - 80.),
                    (position.1 + dy).clamp(0., viewport.1 - 60.),
                ));
            }
            Grab::Resize(hx, hy) => {
                // One axis: the far edge stays put, the grabbed one follows the mouse,
                // within the window and never below the smallest size.
                let axis =
                    |side: i8, start: f32, length: f32, delta: f32, room: f32, min: f32| match side
                    {
                        1 => (start, (length + delta).clamp(min, (room - start).max(min))),
                        -1 => {
                            let end = start + length;
                            let begin = (start + delta).clamp(0., end - min);
                            (begin, end - begin)
                        }
                        _ => (start, length),
                    };
                let (x, w) = axis(hx, position.0, size.0, dx, viewport.0, COMPOSER_MIN.0);
                let (y, h) = axis(hy, position.1, size.1, dy, viewport.1, COMPOSER_MIN.1);
                composer.position = Some((x, y));
                composer.size = (w, h);
            }
        }
        cx.notify();
    }

    /// The composer, shown in `window` when that is where it lives, with the
    /// composer's keys, the editor and the keyboard focus. None anywhere else.
    pub(super) fn hosted_compose(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let here = Some(window.window_handle());
        self.on_desk(here, cx, |this, cx| this.hosted_compose_here(window, cx))
    }

    /// Where the composer written in `window` floats there (x, y, width, height).
    pub(super) fn hosted_card(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<(f32, f32, f32, f32)> {
        self.on_desk(Some(window.window_handle()), cx, |this, _| {
            let c = this.compose.as_ref().filter(|_| !this.compose_docked())?;
            let (x, y) = c.position?;
            Some((x, y, c.size.0, c.size.1))
        })
    }

    /// The title of `window`, a composer's own: what is being written there.
    pub(super) fn hosted_title(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<SharedString> {
        self.on_desk(Some(window.window_handle()), cx, |this, _| {
            this.compose.as_ref().map(|composer| {
                if composer.reply.is_some() {
                    t!("compose-reply")
                } else {
                    t!("compose-new-message")
                }
            })
        })
    }

    fn hosted_compose_here(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if self.compose.is_none() || self.compose_host != Some(window.window_handle()) {
            return None;
        }
        let size = window.viewport_size();
        let viewport = (from_screen(size.width), from_screen(size.height));
        let detached = self.compose_detached;
        let docked = self.compose_docked();
        if let Some(composer) = &mut self.compose {
            // A window of its own is all composer; elsewhere it floats as in the main window,
            // or docks under the conversation as there.
            if detached {
                composer.full = true;
            } else if !docked && composer.position.is_none() {
                // In the bottom-right corner, sized to fit the window with a margin.
                const MARGIN: f32 = 20.;
                composer.size = (
                    composer
                        .size
                        .0
                        .min(620.)
                        .min(viewport.0 - 2. * MARGIN)
                        .max(COMPOSER_MIN.0),
                    composer.size.1.min(viewport.1 - 92.).max(COMPOSER_MIN.1),
                );
                composer.position = Some((
                    (viewport.0 - composer.size.0 - MARGIN).max(0.),
                    (viewport.1 - composer.size.1 - MARGIN).max(0.),
                ));
            }
        }
        if let Some(focus) = self.pending_focus.take() {
            // The question takes the keyboard: remember where it was, for Cancel.
            if focus == self.ask_focus {
                self.ask_return = window
                    .focused(cx)
                    .filter(|focused| *focused != self.ask_focus);
            }
            self.apply_focus(&focus, window, cx);
        }
        self.sync_editor(window, cx);
        let t = self.theme();
        // Docked, it is laid out under the conversation (`MessageWindow::render`), across
        // the window, its rows as far in as the emails' as in the main window's pane.
        let (holder, dock) = if docked {
            (
                div().flex_none().w_full(),
                Some((viewport.0, super::reading::ORIGINAL_SIDE)),
            )
        } else {
            (div().absolute().inset_0(), None)
        };
        Some(
            holder
                .key_context("Composer")
                .on_action(cx.listener(|this, _: &SendMail, _, cx| this.send_mail(cx)))
                .on_action(cx.listener(|this, _: &SaveDraft, _, cx| this.save_draft(cx)))
                .on_action(cx.listener(|this, _: &AttachFiles, _, cx| this.pick_files(cx)))
                .on_action(cx.listener(|this, _: &SendLaterMenu, window, cx| {
                    this.open_send_later(window, cx)
                }))
                .on_action(cx.listener(|this, _: &ToggleFullCompose, window, cx| {
                    let here = Some(window.window_handle());
                    this.on_desk(here, cx, |this, cx| this.toggle_compose_window(cx))
                }))
                .on_action(cx.listener(|this, _: &Dismiss, _, cx| {
                    if let Some(composer) = this.compose.as_mut()
                        && composer.suggest.take().is_some()
                    {
                        cx.notify();
                    } else {
                        this.request_close_compose(cx);
                    }
                }))
                .child(self.compose_view(&t, viewport, dock, cx))
                .into_any_element(),
        )
    }

    /// How tall the reply docked in `window` is, while one is (design points).
    pub(super) fn hosted_dock_height(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<f32> {
        let viewport = from_screen(window.viewport_size().height);
        self.on_desk(Some(window.window_handle()), cx, |this, _| {
            let composer = this.compose.as_ref().filter(|_| this.compose_docked())?;
            Some(dock_height(composer.size.1, viewport))
        })
    }

    /// The height of the window the composer is written in (design points).
    fn compose_window_height(&self) -> f32 {
        let frame = match self.compose_host {
            None => self.frame,
            Some(host) => self.window_frames.get(&host).map(|(frame, _)| *frame),
        };
        frame.map_or(0., |f| from_screen(f.size.height))
    }

    /// The composer is gone, by whatever way it closed (Esc, ×, ⌘W, Save draft, Discard,
    /// Send, Send later): a window of its own closes with it, and the editor, a native view
    /// that a window no longer drawing the composer would leave showing, is hidden and let
    /// go of. In the main window or a message window it is hidden as before.
    pub(super) fn composer_gone(&mut self, cx: &mut Context<Self>) {
        if self.compose.is_some() {
            return;
        }
        self.compose_ask = false;
        if let Some(editor) = &self.editor {
            editor.set_visible(false);
            editor.blur();
        }
        self.editor_shown = None;
        let detached = std::mem::take(&mut self.compose_detached);
        let Some(host) = self.compose_host.take() else {
            return;
        };
        if !detached {
            return;
        }
        // Its editor lived in that window: the next composer makes one where it opens.
        if self.editor_window == Some(host) {
            self.editor = None;
            self.editor_window = None;
            self.editor_ready = false;
            self.editor_painted = false;
            self.editor_theme = None;
            self.editor_keys = false;
        }
        // The window it came from takes the keyboard back, so its keys work without a
        // click: the main window if that one has closed meanwhile.
        let home = self
            .compose_home
            .take()
            .filter(|home| cx.windows().contains(home))
            .or_else(|| crate::MAIN_WINDOW.with(|main| main.get()));
        cx.defer(move |cx| {
            host.update(cx, |_, window, _| window.remove_window()).ok();
            if let Some(home) = home {
                home.update(cx, |_, window, _| window.activate_window())
                    .ok();
            }
        });
    }

    /// Moves the composer into a window of its own.
    pub(super) fn detach_compose(&mut self, cx: &mut Context<Self>) {
        let Some(serial) = self
            .compose
            .as_ref()
            .filter(|_| !self.compose_detached)
            .map(|c| c.serial)
        else {
            return;
        };
        let owner = cx.entity();
        self.compose_home = self.compose_host;
        cx.defer(move |cx| {
            // Over the main window, on its display.
            let (display_id, bounds) =
                crate::popup::over_main_window(gpui::size(to_screen(820.), to_screen(700.)), cx);
            let me = owner.clone();
            let opened = cx.open_window_sync(
                gpui::WindowOptions {
                    window_min_size: Some(gpui::size(to_screen(520.), to_screen(420.))),
                    ..crate::ui::app_window(
                        t!("compose-new-message"),
                        gpui::WindowBounds::Windowed(bounds),
                        display_id,
                        18.,
                    )
                },
                |window, cx| {
                    let guard = owner.clone();
                    window.on_window_should_close(cx, move |window, cx| {
                        let handle = window.window_handle();
                        guard.update(cx, |n, cx| n.may_close_window(handle, cx))
                    });
                    // The composer's desk moves here (`desk.rs`).
                    let key = Some(window.window_handle());
                    owner.update(cx, |n, cx| n.watch_desk(window, key, cx));
                    cx.new(|cx| ComposeWindow {
                        _observe: cx.observe(&owner, |_, _, cx| cx.notify()),
                        owner,
                        shown: false,
                    })
                },
            );
            if let Ok(handle) = opened {
                let handle: gpui::AnyWindowHandle = handle.into();
                // In front of the window it came from, which still has the keyboard.
                handle
                    .update(cx, |_, window, _| window.activate_window())
                    .ok();
                me.update(cx, |n, cx| {
                    n.on_serial(serial, cx, |n, cx| {
                        n.compose_host = Some(handle);
                        n.compose_detached = true;
                        let home = n.compose_home;
                        n.move_desk(Some(handle));
                        if let Some(composer) = &n.compose {
                            n.pending_focus = Some(composer.to.read(cx).focus_handle(cx));
                        }
                        // The main window it left gives the keyboard back to its own view: its
                        // focus was in the composer's fields, which live on (a closed draft
                        // keeps them), so once this window closed its shortcuts matched
                        // nothing until it lost the keyboard and took it again.
                        if home.is_none() {
                            n.on_desk(None, cx, |n, _| {
                                n.pending_focus = Some(n.focus.clone());
                            });
                        }
                    });
                    cx.notify();
                });
            }
        });
    }

    /// The composer into a window of its own, or back from one (⌘⇧F, the editor's too).
    pub(super) fn toggle_compose_window(&mut self, cx: &mut Context<Self>) {
        if self.compose_detached {
            self.attach_compose(cx);
        } else {
            self.detach_compose(cx);
        }
    }

    /// Puts a composer in a window of its own back where it came from (the main window if
    /// that message window has closed), floating in its corner. Its window then closes.
    fn attach_compose(&mut self, cx: &mut Context<Self>) {
        if !self.compose_detached || self.compose.is_none() {
            return;
        }
        let home = self.compose_home.filter(|home| cx.windows().contains(home));
        // That window has a message of its own being written: this one stays here.
        if self.desk_busy(home) {
            self.notice = Some(t!("compose-desk-busy"));
            cx.notify();
            return;
        }
        self.compose_home = None;
        self.compose_host = home;
        self.compose_detached = false;
        self.move_desk(home);
        if let Some(composer) = &mut self.compose {
            composer.full = false;
            composer.position = None;
            composer.grab = None;
            self.pending_focus = Some(composer.to.read(cx).focus_handle(cx));
        }
        if let Some(home) = home {
            cx.defer(move |cx| {
                home.update(cx, |_, window, _| window.activate_window())
                    .ok();
            });
        } else {
            crate::show_main_window(cx);
        }
        cx.notify();
    }

    /// A reply shows under its conversation, the mail above it still readable: in the main
    /// window while that conversation is the one open, and in the message window it is
    /// written in. Elsewhere (another one opened, the list in its place, a window of its
    /// own) it floats as a new message does.
    pub(super) fn compose_docked(&self) -> bool {
        self.compose.as_ref().is_some_and(|c| c.docked) && self.dock_here()
    }

    /// How far up the reading pane the link pill sits: 8 px over its bottom, or over a reply
    /// docked there, so the pill never covers the composer's buttons and status.
    pub(super) fn link_peek_bottom(&self) -> f32 {
        let docked = self
            .compose
            .as_ref()
            .filter(|_| self.compose_docked())
            .map_or(0., |composer| {
                dock_height(composer.size.1, self.compose_window_height())
            });
        docked + 8.
    }

    /// The composer is a reply under whose conversation it can be docked: open in the main
    /// window's reading pane, or written in a message window, which shows only that one.
    fn dock_here(&self) -> bool {
        let Some(composer) = &self.compose else {
            return false;
        };
        if self.compose_host.is_some() {
            return !self.compose_detached && composer.dock_on.is_some();
        }
        matches!(self.status, Status::Demo | Status::Ready)
            && !self.list_fills()
            && self.picked.len() < 2
            && self.visible().contains(&self.selected)
            && composer.dock_on.as_ref().is_some_and(|key| {
                self.mails
                    .get(self.selected)
                    .is_some_and(|m| self.thread_key(m) == *key)
            })
    }

    /// Pops a docked reply out to float, or docks it under its conversation again.
    /// The next reply opens as this one is left.
    fn toggle_dock(&mut self, cx: &mut Context<Self>) {
        let Some(composer) = &mut self.compose else {
            return;
        };
        composer.docked = !composer.docked;
        composer.grab = None;
        let docked = composer.docked;
        if docked {
            // A message window scrolls its own (`MessageWindow::render`).
            if self.compose_host.is_none() {
                self.reader_scroll.scroll_to_bottom();
            }
        } else {
            // Placed again as it floats: where the card was last left (`Nimbra::render`).
            composer.position = None;
        }
        self.keep_composer_place(
            crate::composer_place::ComposerPlace {
                reply_floats: !docked,
                ..self.composer_place
            },
            cx,
        );
        cx.notify();
    }

    /// Lets go of the composer; a card floating in the main window is kept where it was
    /// left, for the next one there.
    pub(super) fn release_composer(&mut self, cx: &mut Context<Self>) {
        let docked = self.compose_docked();
        let elsewhere = self.compose_host.is_some();
        let Some(composer) = &mut self.compose else {
            return;
        };
        if composer.grab.take().is_none() {
            return;
        }
        // The editor back in its place, from the picture that stood in for it.
        if let Some((picture, _)) = self.editor_picture.take() {
            self.editor_pictures_dropped.push(picture);
            if let Some(editor) = &self.editor {
                editor.set_aside(false);
            }
        }
        cx.notify();
        if docked || elsewhere || composer.full {
            return;
        }
        if let Some((x, y)) = composer.position {
            let card = Some((x, y, composer.size.0, composer.size.1));
            self.keep_composer_place(
                crate::composer_place::ComposerPlace {
                    card,
                    ..self.composer_place
                },
                cx,
            );
        }
    }

    /// Where the composer opens from now on (`composer_place.rs`).
    fn keep_composer_place(
        &mut self,
        place: crate::composer_place::ComposerPlace,
        cx: &mut Context<Self>,
    ) {
        if place != self.composer_place {
            self.composer_place = place;
            cx.background_spawn(async move { crate::composer_place::save(place) })
                .detach();
        }
    }

    /// Opens the draft behind a row of the Drafts mailbox in the composer, from the row's
    /// own account (every account's Drafts mixes them); `in_window`: in a window of its own
    /// (a double-click on the row), as a detached composer is.
    pub(super) fn open_draft(&mut self, index: usize, in_window: bool, cx: &mut Context<Self>) {
        let Some(mail) = self.mails.get(index) else {
            return;
        };
        let account = self.account_of(mail).to_string();
        let Some(thread_id) = mail.id.clone() else {
            return;
        };
        if self.compose.is_some() || self.draft_saving(mail) {
            return;
        }
        // Already open in another window: that one comes forward, so two composers never
        // save over one draft.
        if let Some(window) = self.draft_open_in(mail) {
            if let Some(window) = window {
                cx.defer(move |cx| {
                    window
                        .update(cx, |_, window, _| window.activate_window())
                        .ok();
                });
            }
            return;
        }
        // A row made up for a draft written here: its own composer comes back.
        if made_up(&thread_id) {
            self.reopen_made_up(&thread_id, in_window, cx);
            return;
        }
        if self.client_at(index).is_none() {
            return;
        }
        self.notice = None;
        // Fetched ahead as its row was opened (`prefetch_draft`): the composer opens now.
        let key = (message_window::key_of(mail), account.clone());
        if let Some(draft) = self.drafts_ready.remove(&key) {
            self.draft_wanted = None;
            self.open_fetched_draft(draft, account, thread_id, in_window, cx);
            return;
        }
        // On its way (or fetched now): opened as soon as it is here, with the loading line
        // under the toolbar meanwhile. Pressing again changes nothing.
        self.draft_wanted = Some((key.clone(), in_window));
        if !self.drafts_fetching.contains(&key) {
            self.prefetch_draft(index, cx);
        }
        cx.notify();
    }

    /// A made-up row trashed: its draft is deleted through the composer that wrote it,
    /// once a save running for it is over.
    pub(super) fn trash_made_up(&mut self, id: &str, cx: &mut Context<Self>) {
        let composer = match self.closed_drafts.iter().position(|(i, _)| i == id) {
            Some(pos) => Some(self.closed_drafts.remove(pos).1),
            None => self
                .parked
                .iter()
                .position(|(kind, c)| {
                    matches!(kind, Parked::Closing) && c.listed_as.as_deref() == Some(id)
                })
                .map(|pos| self.parked.remove(pos).1),
        };
        let Some(composer) = composer else {
            return;
        };
        let serial = composer.serial;
        self.parked.push((Parked::Discarded, composer));
        self.finish_parked_later(serial, Duration::ZERO, cx);
    }

    /// Takes out of a fresh listing the rows made up for new drafts that Gmail lists now
    /// (same account, subject and first recipient, saved about then), and points what
    /// stood for them (their composer, a closed one kept for Edit draft, a hidden discard)
    /// at Gmail's row.
    pub(super) fn drop_made_up_listed(&mut self, fresh: &mut Vec<Mail>) {
        if self.mailbox.base() != View::Drafts {
            return;
        }
        let shown = self.account_id.clone();
        let account_of = |m: &Mail| m.account.clone().unwrap_or_else(|| shown.clone());
        // The thread Gmail said a made-up row's draft was saved in, from its composer.
        let saved_in = |id: &str| {
            self.compose
                .iter()
                .chain(self.parked.iter().map(|(_, c)| c))
                .chain(self.closed_drafts.iter().map(|(_, c)| c))
                .find(|c| c.listed_as.as_deref() == Some(id))
                .and_then(|c| c.saved_thread.clone())
        };
        let mut replaced: Vec<(String, String, String)> = Vec::new();
        for made in fresh
            .iter()
            .filter(|m| m.id.as_deref().is_some_and(made_up))
        {
            let account = account_of(made);
            let listed = |m: &&Mail| {
                m.id.as_deref().is_some_and(|id| !made_up(id)) && account_of(m) == account
            };
            // Its own thread when Gmail lists it; otherwise the row most like it.
            let exact = saved_in(made.id.as_deref().unwrap_or_default()).and_then(|thread| {
                fresh
                    .iter()
                    .filter(listed)
                    .find(|m| m.id.as_deref() == Some(thread.as_str()))
            });
            let real = exact.or_else(|| {
                fresh
                    .iter()
                    .filter(listed)
                    .filter(|m| same_subject(&m.subject, &made.subject))
                    .filter(|m| {
                        m.sender_address
                            .trim()
                            .eq_ignore_ascii_case(made.sender_address.trim())
                    })
                    .filter(|m| m.timestamp_ms >= made.timestamp_ms - 120_000)
                    .max_by_key(|m| m.timestamp_ms)
            });
            if let (Some(real), Some(id)) = (real.and_then(|m| m.id.clone()), made.id.clone()) {
                replaced.push((id, real, account));
            }
        }
        if replaced.is_empty() {
            return;
        }
        fresh.retain(|m| {
            !m.id
                .as_deref()
                .is_some_and(|id| replaced.iter().any(|(made, _, _)| made == id))
        });
        for (made, real, account) in replaced {
            self.pending.forget(View::Drafts, &account, &made);
            let point = |c: &mut Composer| {
                if c.listed_as.as_deref() == Some(made.as_str()) {
                    c.listed_as = Some(real.clone());
                    c.listed_new = false;
                }
            };
            if let Some(c) = &mut self.compose {
                point(c);
            }
            for (_, c) in &mut self.parked {
                point(c);
            }
            for (id, c) in &mut self.closed_drafts {
                point(c);
                if *id == made {
                    *id = real.clone();
                }
            }
            if let Some(deleted) = self.hidden_drafts.remove(&(made.clone(), account.clone())) {
                self.hidden_drafts.insert((real.clone(), account), deleted);
            }
        }
    }

    /// Edit draft on a made-up row: its composer, still saving or closed since.
    fn reopen_made_up(&mut self, id: &str, in_window: bool, cx: &mut Context<Self>) {
        let parked = self
            .parked
            .iter()
            .find(|(kind, c)| matches!(kind, Parked::Closing) && c.listed_as.as_deref() == Some(id))
            .map(|(_, c)| c.serial);
        let serial = match parked {
            Some(serial) => serial,
            None => {
                let Some(pos) = self.closed_drafts.iter().position(|(i, _)| i == id) else {
                    // Gone with an earlier listing: Drafts shows its real row.
                    self.refresh(cx);
                    return;
                };
                let (_, composer) = self.closed_drafts.remove(pos);
                let serial = composer.serial;
                self.parked.push((Parked::Closing, composer));
                serial
            }
        };
        self.unpark(serial, cx);
        // Its row in Drafts was opened: a draft the user kept.
        if let Some(composer) = &mut self.compose {
            composer.keep_draft = true;
        }
        if in_window && self.compose.is_some() {
            self.detach_compose(cx);
        }
        cx.notify();
    }

    /// The composer with a draft fetched for its row in Drafts (thread `thread`).
    fn open_fetched_draft(
        &mut self,
        draft: mail::Draft,
        account: String,
        thread: String,
        in_window: bool,
        cx: &mut Context<Self>,
    ) {
        let draft_id = draft.id.clone();
        self.edit_draft(draft, Some(account.clone()), cx);
        if let Some(composer) = &mut self.compose {
            composer.listed_as = Some(thread);
        }
        // Scheduled to send: editing it keeps its time (`draft_resaved`).
        self.opening_scheduled_draft(&account, &draft_id);
        if in_window {
            self.detach_compose(cx);
        }
    }

    /// Fetches the draft behind the row in Drafts at `index` in the background, so Edit
    /// draft (or a double-click) opens it at once. Each time the row is opened, as the draft
    /// may have changed elsewhere.
    pub(super) fn prefetch_draft(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(mail) = self.mails.get(index) else {
            return;
        };
        let key = (
            message_window::key_of(mail),
            self.account_of(mail).to_string(),
        );
        let (Some(client), Some(thread_id)) = (self.client_at(index), mail.id.clone()) else {
            return;
        };
        if made_up(&thread_id) {
            return; // its composer is here, not in Gmail
        }
        if !self.drafts_fetching.insert(key.clone()) {
            return; // already on its way
        }
        let generation = self.account_gen;
        let (checker, thread) = (client.clone(), thread_id.clone());
        // Saved here: asked for by its id, which a save keeps, as its thread may have just
        // changed. Not found by its id, it is gone.
        let by_id = self.saved_drafts.get(&key).cloned();
        cx.spawn(async move |this, cx| {
            let asked_by_id = by_id.is_some();
            let result = cx
                .background_executor()
                .spawn(async move {
                    match by_id {
                        Some(id) => client.draft(&id),
                        None => once_more(
                            || client.draft_for_thread(&thread_id),
                            mail::is_gone,
                            || std::thread::sleep(ONCE_MORE_AFTER),
                        ),
                    }
                })
                .await;
            this.update(cx, |this, cx| {
                this.drafts_fetching.remove(&key);
                let wanted = this
                    .draft_wanted
                    .as_ref()
                    .filter(|(k, _)| *k == key)
                    .map(|(_, in_window)| *in_window);
                if wanted.is_some() {
                    this.draft_wanted = None;
                    cx.notify();
                }
                if this.account_gen != generation {
                    return;
                }
                match (result, wanted) {
                    // Opened from the main window's Drafts: in its composer (`desk.rs`).
                    (Ok(draft), Some(in_window)) if !this.desk_busy(None) => {
                        let (thread, account) = key;
                        this.on_desk(None, cx, |this, cx| {
                            this.open_fetched_draft(draft, account, thread, in_window, cx)
                        });
                    }
                    (Ok(draft), _) => {
                        this.drafts_ready.insert(key, draft);
                    }
                    (Err(error), wanted) => {
                        // Sent, discarded or trashed where the change feed did not say:
                        // its row goes, rather than staying in Drafts with nothing behind it.
                        if error.is::<mail::DraftGone>() {
                            if asked_by_id {
                                this.saved_drafts.remove(&key);
                            }
                            this.recheck_kept(&key.1, checker, thread, cx);
                        }
                        if wanted.is_some() {
                            this.fail(error, cx);
                        }
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// The row in Drafts most like a draft written as `out` from `account`: same subject and
    /// first recipient, the newest. Only to hide it at once; Gmail's listing after the
    /// delete settles what is there.
    fn draft_row_like(&self, account: &str, out: &mail::Outgoing) -> Option<String> {
        if self.mailbox.base() != View::Drafts {
            return None;
        }
        let first = out.to.split(',').next().unwrap_or_default().trim();
        let address = first
            .split_once('<')
            .map_or(first, |(_, rest)| rest.trim_end_matches('>'))
            .trim()
            .to_lowercase();
        let subject = out.subject.trim();
        self.mails
            .iter()
            .enumerate()
            .filter(|(i, _)| self.done.get(*i) != Some(&true))
            .map(|(_, m)| m)
            .filter(|m| self.account_of(m) == account)
            .filter(|m| m.id.as_deref().is_some_and(|id| !made_up(id)))
            .filter(|m| same_subject(&m.subject, subject))
            .filter(|m| m.sender_address.trim().to_lowercase() == address)
            .max_by_key(|m| m.timestamp_ms)
            .and_then(|m| m.id.clone())
    }

    /// Hides (or shows again) a discarded draft's row in Drafts while its delete waits out
    /// the undo delay; the listing after the delete has it gone for good.
    pub(super) fn show_draft_row(
        &mut self,
        account: Option<String>,
        id: &str,
        show: bool,
        cx: &mut Context<Self>,
    ) {
        let shown = self.account_id.clone();
        let account = account.unwrap_or_else(|| shown.clone());
        let key = (id.to_string(), account.clone());
        // Out of Drafts, or back: its count moves with it, and every list of Drafts kept
        // for a return (the account's, every account's) leaves it out until it is undone.
        let moved = if show {
            self.pending.forget(View::Drafts, &account, id);
            self.hidden_drafts.remove(&key).is_some()
        } else {
            self.pending.remove(View::Drafts, &account, id);
            self.hidden_drafts.insert(key, false).is_none()
        };
        if moved {
            let total = if show { 1 } else { -1 };
            self.shift_counts(&account, &[("DRAFT".to_string(), 0, total)]);
        }
        let mut changed = false;
        for index in 0..self.mails.len() {
            let mail = &self.mails[index];
            if mail.id.as_deref() == Some(id)
                && self.account_of(mail) == account
                && !self.history.contains(&index)
            {
                self.done[index] = !show;
                changed = true;
            }
        }
        if !changed {
            return;
        }
        let visible = self.visible();
        if super::threads::settle_after_done(
            &self.done,
            &mut self.picked,
            &mut self.selected,
            &visible,
        ) {
            self.load_selected(cx);
        }
        cx.notify();
    }

    /// Shows a composer's draft in Drafts as it is being saved, before Gmail lists it: its
    /// row brought up to date, or for a new draft a row made up from it, until Drafts is
    /// listed again (`composer_saved`).
    fn show_in_drafts(&mut self, serial: u64, cx: &mut Context<Self>) {
        let shown = self.account_id.clone();
        let Some(composer) = self.composer_mut(serial) else {
            return;
        };
        let account = composer.account.clone().unwrap_or_else(|| shown.clone());
        // Saved already, with nothing more to save: no save will come to take its made-up row
        // out of `pending` (`composer_saved`), so it is shown without, until the listing
        // asked for below has the real one.
        let confirmed = composer.draft_id.is_some() && !composer.dirty() && !composer.saving;
        let out = composer.outgoing(cx);
        // Saved before and listed by Gmail since: that row is the one to bring up to date.
        if composer.listed_as.is_none()
            && composer.draft_id.is_some()
            && let Some(id) = self.draft_row_like(&account, &out)
        {
            let Some(composer) = self.composer_mut(serial) else {
                return;
            };
            composer.listed_as = Some(id);
            composer.listed_new = false;
        }
        let Some(composer) = self.composer_mut(serial) else {
            return;
        };
        let mut made_now = false;
        let id = match composer.listed_as.clone() {
            Some(id) => id,
            None => {
                composer.listed_new = true;
                made_now = true;
                let id = format!("{MADE_UP}{serial}");
                composer.listed_as = Some(id.clone());
                id
            }
        };
        // A new draft in Drafts: counted there as its row shows.
        if made_now {
            self.shift_counts(&account, &[("DRAFT".to_string(), 0, 1)]);
        }
        let Some(composer) = self.composer_mut(serial) else {
            return;
        };
        let new = composer.listed_new;
        let first = out.to.split(',').next().unwrap_or_default().trim();
        let (name, address) = match first.split_once('<') {
            Some((name, rest)) => (
                name.trim().trim_matches('"').trim(),
                rest.trim_end_matches('>').trim(),
            ),
            None => ("", first),
        };
        let snippet: String = out.body.split_whitespace().collect::<Vec<_>>().join(" ");
        let summary = mail::Summary {
            id: id.clone(),
            sender: if name.is_empty() { address } else { name }.to_string(),
            sender_address: address.to_string(),
            brand_domain: None,
            authenticity: mail::Authenticity::Unknown,
            subject: out.subject.trim().to_string(),
            snippet: snippet.chars().take(200).collect(),
            timestamp_ms: chrono::Utc::now().timestamp_millis(),
            message_count: 1,
            unread: false,
            starred: false,
            labels: vec!["DRAFT".into()],
            message_labels: vec![vec!["DRAFT".into()]],
            senders: Vec::new(),
            // Whether it carries files, as Drafts will say once Gmail has the draft.
            has_attachments: Some(!out.files.is_empty() || !out.kept.is_empty()),
            people: Vec::new(),
        };
        let mut row: Mail = nimbra_core::listing::Row::from_summary(summary).into();
        row.account = (account != shown).then(|| account.clone());
        // Its content as written, so a made-up row opens without asking Gmail.
        let me = self
            .signature_accounts()
            .into_iter()
            .find(|(a, _)| *a == account)
            .map(|(_, email)| email)
            .unwrap_or_else(|| self.account.to_string());
        let people = |list: &str| -> Vec<mail::Person> {
            list.split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|one| match one.split_once('<') {
                    Some((name, rest)) => mail::Person {
                        name: name.trim().trim_matches('"').trim().to_string(),
                        address: rest.trim_end_matches('>').trim().to_string(),
                    },
                    None => mail::Person {
                        name: String::new(),
                        address: one.to_string(),
                    },
                })
                .collect()
        };
        row.header.from = mail::Person {
            name: String::new(),
            address: me,
        };
        row.header.to = people(&out.to);
        row.header.cc = people(&out.cc);
        row.header.date_ms = row.timestamp_ms;
        let paragraphs: Vec<String> = out
            .body
            .split("\n\n")
            .map(|p| p.trim().to_string())
            .filter(|p| !p.is_empty())
            .collect();
        row.body = nimbra_core::rich::from_text(paragraphs).into();
        row.html = out.html.clone();
        row.loaded = new;
        // Its row where it is listed now (on screen, or kept for a return): brought up to
        // date in place.
        let mut found = false;
        for mail in self
            .mails
            .iter_mut()
            .chain(self.cache.values_mut().flatten())
            .filter(|m| m.id.as_deref() == Some(id.as_str()))
            .filter(|m| m.account.as_deref().unwrap_or(&shown) == account)
        {
            mail.sender = row.sender.clone();
            // Gmail's row has its thread's subject ("Plan" for a reply "Re: Plan"), which its
            // next listing brings back: left as it is.
            if new {
                mail.subject = row.subject.clone();
            }
            mail.snippet = row.snippet.clone();
            mail.timestamp_ms = row.timestamp_ms;
            mail.refresh_time();
            if new {
                mail.header = row.header.clone();
                mail.body = row.body.clone();
                mail.html = row.html.clone();
                mail.loaded = true;
            } else {
                // Gmail's row: its content is fetched again when it is opened.
                mail.loaded = false;
            }
            found = true;
        }
        if found && !new {
            cx.notify();
            return;
        }
        // Not listed yet: in Drafts now, as new mail is in the Inbox (`arrived`).
        self.pending.add(View::Drafts, &account, &row);
        let refresh_after = confirmed;
        for view in [View::Drafts, View::every(View::Drafts)] {
            if view == self.mailbox {
                continue;
            }
            if let Some(list) = self.cache.get_mut(&view) {
                self.pending.apply(
                    view,
                    &shown,
                    list,
                    false,
                    |_| false,
                    |m| m.account.clone().unwrap_or_else(|| shown.clone()),
                );
            }
        }
        let here = self.mailbox == View::every(View::Drafts)
            || (self.mailbox == View::Drafts && account == shown);
        if !here || self.status != Status::Ready || found {
            if refresh_after {
                self.pending.forget(View::Drafts, &account, &id);
            }
            cx.notify();
            return;
        }
        let mut fresh = self.listed();
        self.pending.apply(
            self.mailbox,
            &shown,
            &mut fresh,
            false,
            |_| false,
            |m| m.account.clone().unwrap_or_else(|| shown.clone()),
        );
        let pending = std::mem::take(&mut self.pending);
        let notice = self.notice.clone();
        self.install(fresh, cx);
        self.pending = pending;
        self.notice = notice;
        if refresh_after {
            self.pending.forget(View::Drafts, &account, &id);
            self.refresh(cx);
        }
        cx.notify();
    }

    /// Asks whether each open composer's draft is still in Drafts (one light request each,
    /// at most every `RECHECK_MS`): one sent or deleted elsewhere since says so, and what is
    /// written from then on is a new draft. A composer with unsaved edits finds out as it
    /// saves them (`save_or_redraft`).
    pub(super) fn recheck_drafts(&mut self, cx: &mut Context<Self>) {
        let now = now_ms();
        let due: Vec<_> = self
            .composers()
            .chain(self.parked.iter().map(|(_, c)| c))
            .filter(|c| {
                !c.saving && !c.sending && now - c.in_drafts_at.max(c.checked_at) >= RECHECK_MS
            })
            .filter_map(|c| {
                let id = c.draft_id.clone()?;
                Some((
                    c.serial,
                    id,
                    c.account.clone(),
                    c.draft_thread(),
                    c.in_drafts_at,
                ))
            })
            .collect();
        for (serial, id, account, thread, in_drafts_at) in due {
            let Some(client) = self.client_for(account.as_deref()) else {
                continue;
            };
            if let Some(composer) = self.composer_mut(serial) {
                // Not asked again while this one runs.
                composer.checked_at = now;
            }
            let asked = id.clone();
            cx.spawn(async move |this, cx| {
                let gone = cx
                    .background_executor()
                    .spawn(async move {
                        match client.draft_exists(&asked) {
                            Ok(true) => Ok(()),
                            Ok(false) => Err(thread.as_deref().is_some_and(|thread| {
                                client.sent_since(thread, in_drafts_at).unwrap_or(false)
                            })),
                            // Offline, or Gmail failing: asked again next time.
                            Err(_) => Ok(()),
                        }
                    })
                    .await;
                this.update(cx, |this, cx| {
                    let Some(composer) = this.composer_mut(serial) else {
                        return;
                    };
                    // Saved since (a new draft, or the same one again): that save knows.
                    if composer.saving || composer.draft_id.as_deref() != Some(id.as_str()) {
                        return;
                    }
                    let Err(sent) = gone else {
                        return;
                    };
                    composer.draft_id = None;
                    composer.saved_thread = None;
                    composer.saved = false;
                    composer.save_failed = true;
                    composer.error = Some(if sent {
                        SentElsewhere.to_string().into()
                    } else {
                        t!("compose-draft-deleted-elsewhere")
                    });
                    cx.notify();
                })
                .ok();
            })
            .detach();
        }
    }

    /// Whether a composer in another window has the draft behind this row of Drafts:
    /// `Some(that window)`, `Some(None)` for the main window.
    fn draft_open_in(&self, mail: &Mail) -> Option<Option<gpui::AnyWindowHandle>> {
        let id = mail.id.as_deref()?;
        let account = self.account_of(mail);
        let shown = self.account_id.as_str();
        self.desk_with(|c| {
            c.listed_as.as_deref() == Some(id) && c.account.as_deref().unwrap_or(shown) == account
        })
    }

    /// The draft in this row is being saved now (its composer open and saving, or closed
    /// and its last edits on their way): the row is drawn dimmed and does not open until
    /// the save is answered, as what it lists is about to change.
    pub(super) fn draft_saving(&self, mail: &Mail) -> bool {
        let Some(id) = mail.id.as_deref() else {
            return false;
        };
        let account = self.account_of(mail);
        let shown = self.account_id.as_str();
        let its = |c: &Composer| {
            c.listed_as.as_deref() == Some(id) && c.account.as_deref().unwrap_or(shown) == account
        };
        self.compose.iter().any(|c| its(c) && c.saving)
            || self
                .parked
                .iter()
                .any(|(kind, c)| its(c) && (c.saving || *kind == Parked::Closing))
    }

    /// Opens `draft` in the composer, from `account` (whose draft it is; `None`: as a new
    /// message is), so it is saved and sent there again.
    pub(super) fn edit_draft(
        &mut self,
        draft: mail::Draft,
        account: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.open_compose(ComposeKind::New, cx);
        let Some(mut composer) = self.compose.take() else {
            return;
        };
        // Opened from Drafts: the user kept it there.
        composer.keep_draft = true;
        if account.is_some() {
            composer.account = account;
        }
        // From one of the account's aliases, as it was saved; its own address otherwise
        // (or when the alias has gone from Settings since).
        let home = composer
            .account
            .clone()
            .unwrap_or_else(|| self.account_id.clone());
        composer.from = draft
            .from
            .as_ref()
            .and_then(|from| draft_alias(self.account_ref(&home), from));
        composer
            .to
            .update(cx, |input, cx| input.set(draft.to, usize::MAX, cx));
        composer
            .subject
            .update(cx, |input, cx| input.set(draft.subject, usize::MAX, cx));
        // One field per line of the part the user wrote.
        // (The plain fields have no signature apart: a draft's stays in its text there.)
        for (n, text) in draft.body.lines().take(400).enumerate() {
            let text = text.to_string();
            if n == 0 {
                composer.lines[0].update(cx, |input, cx| input.set(text, 0, cx));
            } else {
                let (line, subscription) = self.new_field(Field::Line(n), "", cx);
                line.update(cx, |input, cx| input.set(text, 0, cx));
                composer.lines.push(line);
                composer._subscriptions.push(subscription);
            }
        }
        composer.show_cc = !draft.cc.trim().is_empty() || !draft.bcc.trim().is_empty();
        let (cc, bcc) = (draft.cc, draft.bcc);
        composer
            .cc
            .update(cx, |input, cx| input.set(cc, usize::MAX, cx));
        composer
            .bcc
            .update(cx, |input, cx| input.set(bcc, usize::MAX, cx));
        for field in [Field::To, Field::Cc, Field::Bcc] {
            composer.chipify(field, true, cx);
        }
        composer.kept = draft.attachments;
        // With a quote: what was written goes in the editor, and the draft's own quote block
        // stays as it is, to go back under it on every save.
        let mut quoted_html = None;
        let html = draft
            .html
            .as_deref()
            .and_then(|html| {
                if draft.quoted.is_some() {
                    let (own, quote) = crate::editor::draft_parts(html)?;
                    quoted_html = Some(quote);
                    Some(own)
                } else {
                    Some(html.to_string())
                }
            })
            .unwrap_or_else(|| crate::editor::text_to_html(&draft.body));
        // Saved with a signature of its own: it stays apart, as it was. A draft from
        // before (its signature in the text) or without one starts with none, so nothing
        // is added twice.
        let (html, signature) = crate::editor::split_signature(&html);
        let from = composer
            .account
            .clone()
            .unwrap_or_else(|| self.account_id.clone());
        // One that matches no saved signature was edited for this message: it counts as an
        // edit of the address's own signature, so it keeps a name and can be reset.
        let fallback = self
            .default_signature_for(&from, composer.from.as_ref())
            .map(|(id, _)| id);
        composer.signature = signature.map(|html| {
            let html = crate::signature::clean(&html);
            let id = self
                .settings
                .signatures_of(&from)
                .find(|s| s.html == html)
                .map(|s| s.id.clone())
                .or(fallback)
                .unwrap_or_default();
            (id, html)
        });
        composer.show_signature = true;
        composer.load = Some(html);
        composer.focus_body = composer.rich;
        composer.draft_id = Some(draft.id);
        composer.quoted = draft.quoted;
        composer.quoted_html = quoted_html;
        composer.reply = draft.reply;
        self.pending_focus = Some(if composer.rich {
            self.editor_focus.clone()
        } else {
            composer.lines[0].read(cx).focus_handle(cx)
        });
        self.compose = Some(composer);
        cx.notify();
    }

    /// Saves the composer's contents to Gmail's Drafts without sending anything.
    /// ⌘S: saves the draft now.
    pub(super) fn save_draft(&mut self, cx: &mut Context<Self>) {
        if let Some(composer) = &mut self.compose {
            composer.keep_draft = true;
        }
        if let Some(serial) = self.compose.as_ref().map(|c| c.serial) {
            self.save_composer(serial, true, cx);
        }
    }

    /// The composer with this serial: open (in any window's desk) or parked.
    pub(super) fn composer_mut(&mut self, serial: u64) -> Option<&mut Composer> {
        if self.compose.as_ref().is_some_and(|c| c.serial == serial) {
            return self.compose.as_mut();
        }
        if self.desks.iter().any(|d| d.has_serial(serial)) {
            return self.desk_composer_mut(serial);
        }
        self.parked
            .iter_mut()
            .find(|(_, c)| c.serial == serial)
            .map(|(_, c)| c)
    }

    /// Something in the composer changed: save the draft once typing pauses.
    fn composer_changed(&mut self, cx: &mut Context<Self>) {
        let Some(composer) = &mut self.compose else {
            return;
        };
        composer.edits += 1;
        composer.saved = false;
        let (serial, edits) = (composer.serial, composer.edits);
        // Attachments make every save an upload, so those wait longer.
        let pause = if composer.files.is_empty() && composer.kept.is_empty() {
            2500
        } else {
            10_000
        };
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(pause))
                .await;
            this.update(cx, |this, cx| {
                // Still open (in whichever window) with no edit since.
                if this
                    .composers()
                    .any(|c| c.serial == serial && c.edits == edits)
                {
                    this.save_composer(serial, false, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// Saves a composer's message as a Gmail draft (new, or over the one it has).
    /// `explicit` is ⌘S or a step that needs the draft (Send later); otherwise only unsaved
    /// edits with something in them are saved.
    pub(super) fn save_composer(&mut self, serial: u64, explicit: bool, cx: &mut Context<Self>) {
        let from = self.composer_mut(serial).and_then(|c| c.account.clone());
        let client = self.client_for(from.as_deref());
        let Some(client) = client else {
            if explicit && let Some(composer) = self.composer_mut(serial) {
                composer.error = Some(t!("compose-sample-mode-drafts"));
                cx.notify();
            }
            return;
        };
        // Saved on purpose (⌘S, or closed to keep): in Drafts at once.
        let closing = self
            .parked
            .iter()
            .any(|(kind, c)| c.serial == serial && matches!(kind, Parked::Closing));
        if (explicit || closing) && self.composer_mut(serial).is_some_and(|c| !c.sending) {
            self.show_in_drafts(serial, cx);
        }
        let Some(composer) = self.composer_mut(serial) else {
            return;
        };
        if composer.sending {
            return;
        }
        // Asked for while one runs: that one's answer saves again if it missed edits.
        if composer.saving {
            return;
        }
        if !explicit
            && composer.after_save.is_none()
            && (!composer.dirty() || !composer.has_content(cx))
        {
            return;
        }
        let outgoing = composer.outgoing(cx);
        let draft_id = composer.draft_id.clone();
        let edits = composer.edits;
        composer.saving = true;
        if explicit {
            composer.error = None;
        }
        let saved_as = composer.saved_as.clone();
        let thread = composer.draft_thread();
        let in_drafts_at = composer.in_drafts_at;
        // The account it saves to, should the composer's From change on the way.
        let saved_in = from.clone().unwrap_or_else(|| self.account_id.clone());
        let outgoing = sent_as(&self.settings.accounts, &saved_in, outgoing);
        let saving_client = client.clone();
        cx.notify();
        let working = self.saves.begin();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let _working = working;
                    let saved = save_or_redraft(
                        &*client,
                        draft_id.as_deref(),
                        thread.as_deref(),
                        in_drafts_at,
                        &outgoing,
                    );
                    if let Ok(saved) = &saved {
                        *saved_as.lock().unwrap() = Some((saved.id.clone(), edits));
                    }
                    saved
                })
                .await;
            this.update(cx, |this, cx| {
                this.composer_saved(
                    serial,
                    edits,
                    explicit,
                    result,
                    (saved_in, saving_client),
                    cx,
                )
            })
            .ok();
        })
        .detach();
    }

    fn composer_saved(
        &mut self,
        serial: u64,
        edits: u64,
        explicit: bool,
        result: anyhow::Result<mail::SavedDraft>,
        (saved_in, saved_with): (String, Arc<mail::Client>),
        cx: &mut Context<Self>,
    ) {
        let result = match result {
            Err(error) if self.shown_signed_out(&error) => {
                self.compose = None;
                self.composer_gone(cx);
                self.fail(error, cx);
                return;
            }
            other => other,
        };
        let kind = self
            .parked
            .iter()
            .find(|(_, c)| c.serial == serial)
            .map(|(k, _)| *k);
        let Some(composer) = self.composer_mut(serial) else {
            return;
        };
        composer.saving = false;
        let shown = self.account_id.clone();
        // Drafts' count asked for while it was saving may not have it yet.
        self.tally.touch(&saved_in);
        let Some(composer) = self.composer_mut(serial) else {
            return;
        };
        let now_from = composer.account.clone().unwrap_or(shown);
        let previous = composer.draft_id.clone();
        let mut resaved: Option<String> = None;
        let mut moved: Option<(String, String)> = None;
        let mut elsewhere = false;
        let ok = match result {
            // Its From changed while this was saving: that draft is in the wrong account's
            // Drafts. Delete it there and save again from the account chosen.
            Ok(saved) if now_from != saved_in => {
                std::thread::spawn(move || {
                    if let Err(error) = saved_with.delete_draft(&saved.id)
                        && !mail::is_gone(&error)
                    {
                        eprintln!("nimbra: a draft left in the account it was moved from");
                    }
                });
                elsewhere = true;
                true
            }
            Ok(saved) => {
                // Gmail may have put it in another thread (a draft that is not a reply gets
                // a new one at every save): its row is listed under that one from now on.
                if !saved.thread_id.is_empty() {
                    composer.saved_thread = Some(saved.thread_id.clone());
                    if !composer.listed_new
                        && let Some(old) = composer.listed_as.clone()
                        && old != saved.thread_id
                    {
                        moved = Some((old, saved.thread_id.clone()));
                    }
                }
                resaved = Some(saved.id.clone());
                composer.draft_id = Some(saved.id);
                composer.saved_edits = composer.saved_edits.max(edits);
                composer.saved = !composer.dirty();
                composer.in_drafts_at = now_ms();
                if std::mem::take(&mut composer.save_failed) {
                    composer.error = None;
                }
                true
            }
            // Sent from another device or Gmail on the web: never saved over again. What
            // is written from now on is a new draft.
            Err(error) if error.is::<SentElsewhere>() => {
                composer.draft_id = None;
                composer.saved_thread = None;
                composer.error = Some(SentElsewhere.to_string().into());
                composer.save_failed = true;
                composer.after_save = None;
                false
            }
            Err(error) => {
                composer.error = Some(t!("compose-not-saved", error = error.to_string()));
                composer.save_failed = true;
                composer.after_save = None;
                false
            }
        };
        let known = composer
            .saved_thread
            .clone()
            .zip(composer.draft_id.clone())
            .filter(|_| ok);
        if let Some((old, new)) = &moved {
            self.redraft_row(&now_from, old, new, cx);
        }
        if let Some((thread, draft_id)) = known {
            self.remember_saved_draft(&now_from, thread, draft_id);
        }
        if let Some(now) = &resaved {
            self.draft_resaved(&saved_in, previous.as_deref(), now, cx);
        }
        let Some(composer) = self.composer_mut(serial) else {
            return;
        };
        // Its row in Drafts opens again: on screen, it is read again as it is now.
        let row = composer.listed_as.clone();
        // Saved: its made-up row in Drafts goes with the next listing, which has the real
        // one (it shows until then).
        let made_up = if ok && composer.listed_new {
            composer.listed_as.clone().map(|id| (id, now_from.clone()))
        } else {
            None
        };
        // Saved again when there are edits this save did not have, or it went to the wrong
        // account (then whether or not it has edits: `explicit`). A save asked for while this one ran has nothing left to do
        // otherwise: asking for it would leave a composer closed meanwhile parked for good
        // (with nothing to save, `save_composer` saves nothing), its row in Drafts dimmed.
        let again = ok && (composer.dirty() || elsewhere);
        let after = if ok && !again {
            composer.after_save.take()
        } else {
            None
        };
        let mut refresh = explicit && ok;
        match (kind, after) {
            (Some(_), Some(After::Schedule(at))) => {
                if let Some(pos) = self.parked.iter().position(|(_, c)| c.serial == serial) {
                    let (_, composer) = self.parked.remove(pos);
                    if let Some(draft_id) = composer.draft_id.clone() {
                        let subject = composer.subject.read(cx).text();
                        let item = Scheduled {
                            draft_id,
                            at_ms: at,
                            subject,
                            account: composer.account.clone(),
                        };
                        self.add_scheduled(item, cx);
                    }
                    refresh = true;
                }
            }
            (Some(Parked::Closing), _) if !ok => self.unpark(serial, cx),
            (Some(Parked::Closing), _) if again => self.save_composer(serial, elsewhere, cx),
            (Some(Parked::Closing), _) => {
                if let Some(pos) = self.parked.iter().position(|(_, c)| c.serial == serial) {
                    let (_, composer) = self.parked.remove(pos);
                    // Its made-up row stays until Drafts is listed again: Edit draft there
                    // brings this composer back.
                    if let Some((id, _)) = &made_up {
                        self.closed_drafts.retain(|(i, _)| i != id);
                        self.closed_drafts.push((id.clone(), composer));
                        let excess = self.closed_drafts.len().saturating_sub(8);
                        self.closed_drafts.drain(..excess);
                    }
                }
                refresh = true;
            }
            (None, _) if again => self.save_composer(serial, elsewhere, cx),
            _ => {}
        }
        if let Some((id, account)) = made_up {
            self.pending.forget(View::Drafts, &account, &id);
        }
        // Drafts fetched ahead may be older than what was just saved.
        if ok {
            self.drafts_ready.clear();
        }
        if refresh && self.mailbox.base() == View::Drafts {
            self.refresh(cx);
        }
        // The row was open while it saved, so its content was not asked for: now it is.
        if let Some(id) = row
            && self.mailbox.base() == View::Drafts
            && self
                .mails
                .get(self.selected)
                .is_some_and(|m| m.id.as_deref() == Some(id.as_str()) && !self.draft_saving(m))
        {
            self.load_selected(cx);
        }
        cx.notify();
    }

    /// A draft saved here is listed under its thread `thread` now: opened by its id from
    /// then on (`prefetch_draft`).
    fn remember_saved_draft(&mut self, account: &str, thread: String, draft_id: String) {
        self.saved_drafts
            .retain(|(_, a), id| !(a == account && *id == draft_id));
        // A session's worth: an old one only means a lookup by thread again.
        if self.saved_drafts.len() >= SAVED_DRAFTS_KEPT {
            self.saved_drafts.clear();
        }
        self.saved_drafts
            .insert((thread, account.to_string()), draft_id);
    }

    /// A save put the draft listed in Drafts as thread `old` (of `account`) in thread `new`:
    /// everything that knows its row by `old` (the row on screen and in every list kept for
    /// a return, what is pending for Drafts, the composers, a hidden discard, a fetch asked
    /// for) knows it by `new` now, so opening it finds the draft.
    fn redraft_row(&mut self, account: &str, old: &str, new: &str, cx: &mut Context<Self>) {
        let shown = self.account_id.clone();
        let lists = self
            .mails
            .iter_mut()
            .chain(self.cache.values_mut().flatten());
        let listed = rethread(lists, &shown, account, old, new);
        // Lists shown later (from the store, or listed before Gmail caught up) have it
        // under `new` and not under `old` too, until a listing agrees.
        self.pending.rename(View::Drafts, account, old, new);
        self.pending.remove(View::Drafts, account, old);
        if let Some(mut mail) = listed {
            mail.account = (account != shown).then(|| account.to_string());
            self.pending.add(View::Drafts, account, &mail);
        }
        let point = |c: &mut Composer| {
            if c.listed_as.as_deref() == Some(old)
                && c.account.as_deref().unwrap_or(&shown) == account
            {
                c.listed_as = Some(new.to_string());
            }
        };
        if let Some(c) = &mut self.compose {
            point(c);
        }
        for (_, c) in &mut self.parked {
            point(c);
        }
        for (_, c) in &mut self.closed_drafts {
            point(c);
        }
        let (was, now) = (
            (old.to_string(), account.to_string()),
            (new.to_string(), account.to_string()),
        );
        if let Some(deleted) = self.hidden_drafts.remove(&was) {
            self.hidden_drafts.insert(now.clone(), deleted);
        }
        self.saved_drafts.remove(&was);
        self.drafts_ready.remove(&was);
        if let Some((key, _)) = &mut self.draft_wanted
            && *key == was
        {
            *key = now;
        }
        cx.notify();
    }

    /// Brings a parked composer back on screen (when nothing else is open there).
    pub(super) fn unpark(&mut self, serial: u64, cx: &mut Context<Self>) {
        let Some(pos) = self.parked.iter().position(|(_, c)| c.serial == serial) else {
            return;
        };
        // Back: its timer no longer finishes it.
        self.parked_due.remove(&serial);
        // Back in the message window it was discarded in, while that is still open.
        if let Some(home) = self.parked[pos].1.discarded_in.take()
            && self.desk_at != Some(home)
            && self
                .message_windows
                .iter()
                .any(|w| gpui::AnyWindowHandle::from(*w) == home && w.read(cx).is_ok())
        {
            self.on_desk(Some(home), cx, |this, cx| this.unpark(serial, cx));
            return;
        }
        if self.parked[pos].0 == Parked::Discarded
            && let Some(id) = self.parked[pos].1.listed_as.clone()
        {
            let account = self.parked[pos].1.account.clone();
            self.show_draft_row(account, &id, true, cx);
        }
        if self.compose.is_some() {
            let (_, composer) = self.parked.remove(pos);
            let subject = composer.subject.read(cx).text();
            self.notice = Some(t!(
                "compose-needs-attention",
                subject = short(&subject, 40),
                error = composer.error.clone().unwrap_or_default()
            ));
            return;
        }
        let (_, mut composer) = self.parked.remove(pos);
        composer.sending = false;
        if composer.rich {
            composer.focus_body = true;
            self.pending_focus = Some(self.editor_focus.clone());
        } else if let Some(first) = composer.lines.first() {
            self.pending_focus = Some(first.read(cx).focus_handle(cx));
        }
        self.compose = Some(composer);
        // Shown in the window whose composer it is now (`desk.rs`).
        if self.compose_host.is_none() {
            self.compose_host = self.desk_at;
            self.compose_detached = false;
        }
        cx.notify();
    }

    /// Esc, ⌘W or a window's close button on the composer: asks whether to keep what was
    /// written as a draft or throw it away. An empty composer just closes; asked again
    /// (Esc while asking), it goes back to writing.
    pub(super) fn request_close_compose(&mut self, cx: &mut Context<Self>) {
        let Some(composer) = &self.compose else {
            return;
        };
        if self.compose_ask {
            // Hiding the editor (a native view with the keyboard) for the question makes
            // macOS send a cancel (Esc) straight after the click that asked: not an answer.
            if self
                .compose_ask_at
                .is_some_and(|at| at.elapsed() < Duration::from_millis(400))
            {
                return;
            }
            self.compose_ask = false;
            // Back to writing where you were: the field that had the keyboard (the
            // message's text when it was the editor, or nothing else was).
            let back = self
                .ask_return
                .take()
                .unwrap_or_else(|| self.editor_focus.clone());
            if back == self.editor_focus
                && let Some(composer) = &mut self.compose
            {
                composer.focus_body = composer.rich;
            }
            self.pending_focus = Some(back);
        } else if composer.keep_draft {
            // A draft the user already chose to keep: closing saves it, no question.
            self.close_compose(cx);
            return;
        } else if composer.has_content(cx) {
            self.compose_ask = true;
            if let Some(composer) = &mut self.compose {
                composer.suggest = None;
            }
            self.sync_suggestions(cx);
            self.compose_ask_at = Some(std::time::Instant::now());
            self.pending_focus = Some(self.ask_focus.clone());
        } else {
            self.close_compose(cx);
            return;
        }
        cx.notify();
    }

    /// A window's close button or ⌘W: a composer with something in it, shown in that
    /// window, asks first (false keeps the window open).
    pub(super) fn may_close_window(
        &mut self,
        window: gpui::AnyWindowHandle,
        cx: &mut Context<Self>,
    ) -> bool {
        self.on_desk(Some(window), cx, |this, cx| this.may_close_here(window, cx))
    }

    fn may_close_here(&mut self, window: gpui::AnyWindowHandle, cx: &mut Context<Self>) -> bool {
        let here = self.compose.is_some() && self.compose_host == Some(window);
        if here && self.compose.as_ref().is_some_and(|c| c.keep_draft) {
            // Kept as a draft already: saved as the window closes, no question.
            self.close_compose(cx);
            return true;
        }
        if here && self.compose.as_ref().is_some_and(|c| c.has_content(cx)) {
            if !self.compose_ask {
                self.compose_ask = true;
                if let Some(composer) = &mut self.compose {
                    composer.suggest = None;
                }
                self.sync_suggestions(cx);
                self.compose_ask_at = Some(std::time::Instant::now());
                self.pending_focus = Some(self.ask_focus.clone());
                cx.notify();
            }
            return false;
        }
        if here {
            // Closed as the in-app button closes it: its editor, a native view inside this
            // window, goes first. Left in it, the window took it down underneath GTK, which
            // ended the app on Linux.
            self.close_compose(cx);
        }
        true
    }

    /// The answer to "Save this draft?".
    fn answer_close_compose(&mut self, save: bool, cx: &mut Context<Self>) {
        self.compose_ask = false;
        self.ask_return = None;
        if save {
            if let Some(composer) = &mut self.compose {
                composer.keep_draft = true;
            }
            self.close_compose(cx);
        } else {
            self.discard_compose(cx);
        }
    }

    /// Closes the composer. Its last edits are still saved to Drafts.
    pub(super) fn close_compose(&mut self, cx: &mut Context<Self>) {
        self.compose_ask = false;
        self.pending_focus = Some(self.focus.clone());
        let Some(mut composer) = self.compose.take() else {
            return;
        };
        self.composer_gone(cx);
        composer.suggest = None;
        let unsaved = composer.saving || (composer.dirty() && composer.has_content(cx));
        if self.connection.is_some() && unsaved {
            let serial = composer.serial;
            self.parked.push((Parked::Closing, composer));
            self.save_composer(serial, false, cx);
        } else if composer.draft_id.is_some() && composer.listed_as.is_none() {
            // Saved already (as typing paused): in Drafts now all the same, its composer
            // kept for Edit draft on that row until Drafts is listed again.
            let serial = composer.serial;
            self.parked.push((Parked::Closing, composer));
            self.show_in_drafts(serial, cx);
            if let Some(pos) = self.parked.iter().position(|(_, c)| c.serial == serial) {
                let (_, composer) = self.parked.remove(pos);
                if let Some(id) = composer.listed_as.clone() {
                    self.closed_drafts.retain(|(i, _)| *i != id);
                    self.closed_drafts.push((id, composer));
                    let excess = self.closed_drafts.len().saturating_sub(8);
                    self.closed_drafts.drain(..excess);
                }
            }
        } else if composer.draft_id.is_some()
            && composer.saved_edits > 0
            && !composer.listed_new
            && composer.listed_as.is_some()
        {
            // A draft from Drafts, its edits saved as typing paused: its row there still
            // has what it had when it was opened. Brought up to date, and read again.
            let serial = composer.serial;
            self.parked.push((Parked::Closing, composer));
            self.show_in_drafts(serial, cx);
            self.parked.retain(|(_, c)| c.serial != serial);
            if self.mailbox.base() == View::Drafts {
                self.load_selected(cx);
                self.refresh(cx);
            }
        }
        cx.notify();
    }

    /// The Discard button: closes the composer and deletes its draft, unless undone.
    fn discard_compose(&mut self, cx: &mut Context<Self>) {
        self.compose_ask = false;
        self.pending_focus = Some(self.focus.clone());
        // A reply in a message window comes back there on Undo (not one in a window of its
        // own, which closes with it).
        let host = self.compose_host.filter(|_| !self.compose_detached);
        let Some(mut composer) = self.compose.take() else {
            return;
        };
        composer.discarded_in = host;
        self.composer_gone(cx);
        composer.suggest = None;
        if !composer.has_content(cx) && composer.draft_id.is_none() && !composer.saving {
            cx.notify();
            return;
        }
        let serial = composer.serial;
        // Its row, when it is not the one the composer knows (a made-up row replaced by
        // Gmail's own since, or a draft saved as typing paused and listed after).
        let account = composer
            .account
            .clone()
            .unwrap_or_else(|| self.account_id.clone());
        let known = composer.listed_as.as_deref().is_some_and(|id| {
            self.mails
                .iter()
                .any(|m| m.id.as_deref() == Some(id) && self.account_of(m) == account)
        });
        if !known && composer.draft_id.is_some() {
            let out = composer.outgoing(cx);
            if let Some(id) = self.draft_row_like(&account, &out) {
                composer.listed_new = false;
                composer.listed_as = Some(id);
            }
        }
        // Out of Drafts now; Undo puts it back.
        if let Some(id) = composer.listed_as.clone() {
            let account = composer.account.clone();
            if composer.listed_new {
                let account = account.clone().unwrap_or_else(|| self.account_id.clone());
                self.pending.forget(View::Drafts, &account, &id);
            }
            self.show_draft_row(account, &id, false, cx);
        }
        self.parked.push((Parked::Discarded, composer));
        self.offer_undo(t!("compose-draft-discarded"), cx);
        self.finish_parked_later(serial, UNDO_DELAY, cx);
        cx.notify();
    }

    pub(super) fn finish_parked_later(
        &mut self,
        serial: u64,
        delay: Duration,
        cx: &mut Context<Self>,
    ) {
        // Only the latest timer of a composer finishes it: one brought back with Undo and
        // parked again (sent again) keeps its full delay, whatever the first timer says.
        self.parked_timer += 1;
        let timer = self.parked_timer;
        self.parked_due.insert(serial, timer);
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(delay).await;
            this.update(cx, |this, cx| {
                if this.parked_due.get(&serial) == Some(&timer) {
                    this.parked_due.remove(&serial);
                    this.finish_parked(serial, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// The undo delay of a sent or discarded message is over: send it, or delete its draft.
    pub(super) fn finish_parked(&mut self, serial: u64, cx: &mut Context<Self>) {
        let Some(pos) = self.parked.iter().position(|(_, c)| c.serial == serial) else {
            return; // undone
        };
        if self.parked[pos].1.saving {
            // Wait for the draft save that is running, so nothing is left behind.
            self.finish_parked_later(serial, Duration::from_millis(400), cx);
            return;
        }
        match self.parked[pos].0 {
            Parked::Sending => {
                let (_, composer) = self.parked.remove(pos);
                // Sent now: a schedule it had is over.
                if let Some(id) = composer.draft_id.clone() {
                    let account = composer.account.clone().unwrap_or(self.account_id.clone());
                    self.draft_used(&account, &id, cx);
                }
                // On its way: Undo can't stop it any more, and the pill waits for "Sent".
                self.update_sending_toast(|toast| toast.can_undo = false, cx);
                self.dispatch(composer, cx);
            }
            Parked::Discarded => {
                let (_, composer) = self.parked.remove(pos);
                // Deleted: nothing is left to send at its time.
                if let Some(id) = composer.draft_id.clone() {
                    let account = composer.account.clone().unwrap_or(self.account_id.clone());
                    self.draft_used(&account, &id, cx);
                }
                let (listed, account) = (composer.listed_as.clone(), composer.account.clone());
                if let (Some(id), Some(client)) = (
                    composer.draft_id.clone(),
                    self.client_for(composer.account.as_deref()),
                ) {
                    let working = self.writes.begin();
                    cx.spawn(async move |this, cx| {
                        let result = cx
                            .background_executor()
                            .spawn(async move {
                                let _working = working;
                                client.delete_draft(&id)
                            })
                            .await;
                        this.update(cx, |this, cx| {
                            // A count asked for while it was on its way may still have it.
                            let whose = account.clone().unwrap_or_else(|| this.account_id.clone());
                            this.tally.touch(&whose);
                            // Already gone from the server: deleted all the same.
                            let result = match result {
                                Err(error) if mail::is_gone(&error) => Ok(()),
                                other => other,
                            };
                            match result {
                                Err(error) => {
                                    this.notice =
                                        Some(t!("compose-not-deleted", error = error.to_string()));
                                    // Back in Drafts.
                                    if let Some(id) = &listed {
                                        this.show_draft_row(account.clone(), id, true, cx);
                                    }
                                }
                                Ok(()) => {
                                    // Gone from Gmail: hidden until a listing agrees.
                                    if let Some(id) = &listed {
                                        let account = account
                                            .clone()
                                            .unwrap_or_else(|| this.account_id.clone());
                                        if let Some(deleted) =
                                            this.hidden_drafts.get_mut(&(id.clone(), account))
                                        {
                                            *deleted = true;
                                        }
                                    }
                                    if let Some(id) = &listed {
                                        for list in this.cache.values_mut() {
                                            list.retain(|m| m.id.as_deref() != Some(id.as_str()));
                                        }
                                    }
                                }
                            }
                            if this.mailbox.base() == View::Drafts {
                                this.refresh(cx);
                            }
                            cx.notify();
                        })
                        .ok();
                    })
                    .detach();
                }
            }
            Parked::Closing | Parked::InFlight => {}
        }
        // Inbox Zero offers Z only until now.
        cx.notify();
    }

    /// A recipient field or the message changed.
    pub(super) fn field_changed(&mut self, field: Field, cx: &mut Context<Self>) {
        // A comma (or semicolon) finishes an address: it becomes a pill.
        if let Some(composer) = &mut self.compose
            && Composer::slot(field).is_some()
            && composer
                .input(field)
                .is_some_and(|input| input.read(cx).text().contains([',', ';']))
        {
            composer.chipify(field, false, cx);
        }
        let mut directory_query: Option<(String, Vec<String>)> = None;
        let suggest = match field {
            Field::To | Field::Cc | Field::Bcc => self
                .compose
                .as_ref()
                .and_then(|c| c.input(field))
                .and_then(|input| {
                    let text = input.read(cx).text();
                    let token = text
                        .rsplit([',', ';'])
                        .next()
                        .unwrap_or("")
                        .trim()
                        .to_lowercase();
                    if token.is_empty() {
                        return None;
                    }
                    // Typed in the field, or already a pill in To, Cc or Bcc.
                    let present: Vec<String> = text
                        .split([',', ';'])
                        .map(|p| p.trim().to_lowercase())
                        .chain(
                            self.compose
                                .iter()
                                .flat_map(|c| c.chips.iter().flatten())
                                .map(|chip| mail::address_of(chip).to_lowercase()),
                        )
                        .collect();
                    if token.chars().count() >= 2 {
                        directory_query = Some((token.clone(), present.clone()));
                    }
                    let people = self.match_contacts(&token, &present);
                    (!people.is_empty()).then_some(Suggest {
                        field,
                        people,
                        selected: 0,
                    })
                }),
            _ => None,
        };
        let mut dir_lookup: Option<(u64, Arc<mail::Client>, String, Vec<String>)> = None;
        if let Some(composer) = &mut self.compose {
            composer.suggest = suggest;
            composer.directory_serial = composer.directory_serial.wrapping_add(1);
            let serial = composer.directory_serial;
            if let Some((token, present)) = directory_query {
                let acct_id = composer
                    .account
                    .clone()
                    .unwrap_or_else(|| self.account_id.clone());
                if self.kind_of(&acct_id) == Some(AccountKind::Ews)
                    && let Some(client) = self.client_for(Some(&acct_id))
                {
                    dir_lookup = Some((serial, client, token, present));
                }
            }
        }
        if let Some((serial, client, token, present)) = dir_lookup {
            cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(200))
                    .await;
                let still_current = this
                    .read_with(cx, |this, _| {
                        this.compose
                            .as_ref()
                            .is_some_and(|c| c.directory_serial == serial)
                    })
                    .unwrap_or(false);
                if !still_current {
                    return;
                }
                let found = cx
                    .background_executor()
                    .spawn(async move { client.resolve_names(&token).unwrap_or_default() })
                    .await;
                if found.is_empty() {
                    return;
                }
                let _ = this.update(cx, |this, cx| {
                    let Some(composer) = &mut this.compose else {
                        return;
                    };
                    if composer.directory_serial != serial {
                        return;
                    }
                    let entry = composer.suggest.get_or_insert_with(|| Suggest {
                        field,
                        people: Vec::new(),
                        selected: 0,
                    });
                    if entry.field != field {
                        return;
                    }
                    for person in found {
                        let lower = person.address.to_lowercase();
                        if present.iter().any(|p| p == &lower)
                            || entry
                                .people
                                .iter()
                                .any(|p| p.address.eq_ignore_ascii_case(&person.address))
                        {
                            continue;
                        }
                        if entry.people.len() >= 8 {
                            break;
                        }
                        entry.people.push(person);
                    }
                    if entry.people.is_empty() {
                        composer.suggest = None;
                    }
                    this.composer_changed(cx);
                    cx.notify();
                });
            })
            .detach();
        }
        self.composer_changed(cx);
        cx.notify();
    }

    /// The people whose name, address or domain starts with `token`, best first: from
    /// what each account's connection learnt of the people it writes with (`contacts.rs`),
    /// the account the message is written from counting double, from Apple Contacts while
    /// it is on (first, with the name saved there), and from the mail open on screen. Never
    /// the user's own addresses, nor anyone already in the field. Memory only.
    pub(super) fn match_contacts(&self, token: &str, present: &[String]) -> Vec<mail::Person> {
        let from = self
            .compose
            .as_ref()
            .and_then(|c| c.account.clone())
            .unwrap_or_else(|| self.account_id.clone());
        let mine: Vec<String> = self
            .settings
            .accounts
            .iter()
            .flat_map(|a| a.addresses())
            .map(str::to_lowercase)
            .chain(std::iter::once(self.account.to_lowercase()))
            .filter(|a| !a.is_empty())
            .collect();
        let connections = self
            .connection
            .iter()
            .map(|c| (self.account_id.as_str(), c))
            .chain(self.others.iter().map(|(id, c)| (id.as_str(), c)));
        let books = connections
            .filter_map(|(account, client)| client.contacts().map(|book| (account, book.as_ref())));
        // The mail on screen (and the sample mail, which no connection has).
        let seen = self
            .mails
            .iter()
            .chain(self.cache.values().flatten())
            .flat_map(|mail| {
                std::iter::once(&mail.header).chain(mail.earlier.iter().map(|e| &e.header))
            })
            .flat_map(|header| {
                std::iter::once(&header.from)
                    .chain(&header.to)
                    .chain(&header.cc)
            });
        // Apple Contacts, while it is on: they count for more and give the name shown.
        let saved = crate::system_contacts::matches(token, crate::contacts::SHOWN * 4);
        crate::contacts::rank_with(token, &from, saved, books, seen, &mine, present)
    }

    /// Puts the chosen suggestion in place of what was being typed.
    pub(super) fn accept_suggestion(&mut self, index: Option<usize>, cx: &mut Context<Self>) {
        let Some(composer) = &mut self.compose else {
            return;
        };
        let Some(suggest) = composer.suggest.take() else {
            return;
        };
        let (Some(person), Some(input)) = (
            suggest
                .people
                .get(index.unwrap_or(suggest.selected))
                .cloned(),
            composer.input(suggest.field),
        ) else {
            return;
        };
        let text = input.read(cx).text();
        let cut = text.rfind([',', ';']).unwrap_or(0);
        let head = text[..cut].trim().to_string();
        input.update(cx, |input, cx| input.set(head, usize::MAX, cx));
        if let Some(slot) = Composer::slot(suggest.field)
            && !composer.chips[slot]
                .iter()
                .any(|c| c.eq_ignore_ascii_case(&person.address))
        {
            composer.chips[slot].push(person.address.clone());
        }
        composer.sync_placeholder(suggest.field, cx);
        self.pending_focus = Some(input.read(cx).focus_handle(cx));
        self.composer_changed(cx);
        cx.notify();
    }

    fn move_suggestion(&mut self, delta: isize, cx: &mut Context<Self>) {
        if let Some(suggest) = self.compose.as_mut().and_then(|c| c.suggest.as_mut()) {
            let len = suggest.people.len() as isize;
            suggest.selected = (suggest.selected as isize + delta).rem_euclid(len) as usize;
            cx.notify();
        }
    }

    /// Opens the file picker to attach files.
    pub(super) fn pick_files(&mut self, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some(t!("compose-attach")),
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = picked.await {
                this.update(cx, |this, cx| this.attach_files(paths, cx))
                    .ok();
            }
        })
        .detach();
    }

    /// Reads picked or dropped files into the composer, within Gmail's 25 MB limit.
    fn attach_files(&mut self, paths: Vec<std::path::PathBuf>, cx: &mut Context<Self>) {
        let Some(composer) = &self.compose else {
            return;
        };
        let serial = composer.serial;
        let used = composer
            .files
            .iter()
            .map(|f| f.bytes.len() as u64)
            .sum::<u64>()
            + composer.kept.iter().map(|a| a.size).sum::<u64>();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let mut files = Vec::new();
                    let mut total = used;
                    for path in paths.into_iter().take(20) {
                        let meta = std::fs::metadata(&path)?;
                        if !meta.is_file() {
                            anyhow::bail!("{}", t!("compose-no-folders"));
                        }
                        total += meta.len();
                        if total > mail::ATTACHMENT_LIMIT {
                            anyhow::bail!("{}", t!("compose-too-large"));
                        }
                        let name = path
                            .file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_default();
                        let bytes = std::fs::read(&path)?;
                        files.push(mail::OutgoingFile {
                            mime: mail::mime_for(&name).into(),
                            name: mail::safe_file_name(&name),
                            bytes,
                        });
                    }
                    anyhow::Ok(files)
                })
                .await;
            this.update(cx, |this, cx| {
                let Some(composer) = this.composer_mut(serial) else {
                    return;
                };
                match result {
                    Ok(files) => {
                        composer.files.extend(files);
                        composer.error = None;
                    }
                    Err(error) => composer.error = Some(error.to_string().into()),
                }
                this.on_serial(serial, cx, |this, cx| this.composer_changed(cx));
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn focus_field(&mut self, field: Field, cursor: Option<usize>, cx: &mut Context<Self>) {
        let Some(composer) = &self.compose else {
            return;
        };
        if composer.rich && matches!(field, Field::Line(_)) {
            if let Some(editor) = &self.editor {
                editor.focus();
            }
            self.pending_focus = Some(self.editor_focus.clone());
            cx.notify();
            return;
        }
        if let Some(editor) = &self.editor {
            editor.blur();
        }
        let Some(input) = composer.input(field) else {
            return;
        };
        if let Some(composer) = &mut self.compose
            && composer.suggest.as_ref().is_some_and(|s| s.field != field)
        {
            composer.suggest = None;
        }
        if let Some(cursor) = cursor {
            input.update(cx, |input, cx| {
                let text = input.text();
                input.set(text, cursor, cx)
            });
        }
        self.pending_focus = Some(input.read(cx).focus_handle(cx));
        cx.notify();
    }

    /// The keyboard to `stop`: a field, the body, From or the "Cc Bcc" button.
    pub(super) fn focus_stop(&mut self, stop: Stop, cx: &mut Context<Self>) {
        let field = match stop {
            Stop::To => Field::To,
            Stop::Cc => Field::Cc,
            Stop::Bcc => Field::Bcc,
            Stop::Subject => Field::Subject,
            Stop::Body => Field::Line(0),
            Stop::From | Stop::ShowCc => {
                if let Some(editor) = &self.editor {
                    editor.blur();
                }
                let Some(composer) = &mut self.compose else {
                    return;
                };
                composer.suggest = None;
                let button = if stop == Stop::From {
                    &composer.from_focus
                } else {
                    &composer.cc_pill
                };
                self.pending_focus = Some(button.clone());
                cx.notify();
                return;
            }
        };
        self.focus_field(field, None, cx)
    }

    /// From `from`, `by` places along the composer's Tab order (1 next, -1 before);
    /// `buttons` false skips From and the "Cc Bcc" button, for Return and the arrows.
    pub(super) fn step_stop(
        &mut self,
        from: Stop,
        by: isize,
        buttons: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(composer) = &self.compose else {
            return;
        };
        let places = Places {
            from: self.can_change_from(),
            cc: composer.show_cc,
        };
        self.focus_stop(from.step(places, buttons, by), cx)
    }

    /// Send later's menu, as its button opens it (the keys only open it: nothing is sent
    /// until a time in it is picked).
    pub(super) fn open_send_later(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.compose.is_some() && self.snooze_window.is_none() {
            self.open_send_later_menu(window, cx)
        }
    }

    /// "Cc Bcc" pressed: the two fields show, with the keyboard in Cc.
    pub(super) fn open_cc(&mut self, cx: &mut Context<Self>) {
        let Some(composer) = &mut self.compose else {
            return;
        };
        composer.show_cc = true;
        self.focus_field(Field::Cc, None, cx)
    }

    /// Enter, arrows, Tab and Backspace-at-start make the separate fields behave like one
    /// form with a multi-line body. Tab and Shift-Tab walk every place in order (`Stop`),
    /// the "Cc" and "Bcc" buttons too; Return and the arrows go field to field.
    fn field_event(&mut self, field: Field, event: &InputEvent, cx: &mut Context<Self>) {
        let Some(line_count) = self.compose.as_ref().map(|c| c.lines.len()) else {
            return;
        };
        let suggesting = self
            .compose
            .as_ref()
            .and_then(|c| c.suggest.as_ref())
            .is_some_and(|s| s.field == field);
        let stop = Stop::of(field);
        match (field, event) {
            (_, InputEvent::Enter | InputEvent::Tab) if suggesting => {
                self.accept_suggestion(None, cx)
            }
            (_, InputEvent::Down) if suggesting => self.move_suggestion(1, cx),
            (_, InputEvent::Up) if suggesting => self.move_suggestion(-1, cx),
            // Backspace in an empty recipient field takes the last pill back as text.
            (Field::To | Field::Cc | Field::Bcc, InputEvent::BackspaceAtStart) => {
                if let Some(composer) = &mut self.compose
                    && let (Some(slot), Some(input)) =
                        (Composer::slot(field), composer.input(field))
                    && input.read(cx).text().is_empty()
                    && let Some(address) = composer.chips[slot].pop()
                {
                    input.update(cx, |input, cx| input.set(address, usize::MAX, cx));
                    composer.sync_placeholder(field, cx);
                    self.composer_changed(cx);
                    cx.notify();
                }
            }
            // Leaving a recipient field, what was typed there becomes a pill.
            (
                Field::To | Field::Cc | Field::Bcc,
                InputEvent::Enter | InputEvent::Tab | InputEvent::BackTab | InputEvent::Down,
            ) => {
                if let Some(composer) = &mut self.compose {
                    composer.chipify(field, true, cx);
                }
                match event {
                    InputEvent::Tab => self.step_stop(stop, 1, true, cx),
                    InputEvent::BackTab => self.step_stop(stop, -1, true, cx),
                    _ => self.step_stop(stop, 1, false, cx),
                }
            }
            (Field::Cc | Field::Bcc | Field::Subject, InputEvent::Up) => {
                self.step_stop(stop, -1, false, cx)
            }
            (Field::Subject, InputEvent::Enter | InputEvent::Down) => {
                self.step_stop(stop, 1, false, cx)
            }
            (Field::Subject, InputEvent::Tab) => self.step_stop(stop, 1, true, cx),
            (_, InputEvent::BackTab) => self.step_stop(stop, -1, true, cx),
            (Field::Line(0), InputEvent::Up) => self.focus_field(Field::Subject, None, cx),
            (Field::Line(index), InputEvent::Up) => {
                let cursor = self
                    .compose
                    .as_ref()
                    .map(|c| c.lines[index].read(cx).cursor());
                self.focus_field(Field::Line(index - 1), cursor, cx)
            }
            (Field::Line(index), InputEvent::Down) if index + 1 < line_count => {
                let cursor = self
                    .compose
                    .as_ref()
                    .map(|c| c.lines[index].read(cx).cursor());
                self.focus_field(Field::Line(index + 1), cursor, cx)
            }
            // Enter splits the line at the cursor.
            (Field::Line(index), InputEvent::Enter) => {
                let (new_line, subscription) = self.new_field(Field::Line(index + 1), "", cx);
                let Some(composer) = &mut self.compose else {
                    return;
                };
                let current = composer.lines[index].clone();
                let (text, cursor) = {
                    let input = current.read(cx);
                    (input.text(), input.cursor())
                };
                let tail = text[cursor..].to_string();
                current.update(cx, |input, cx| {
                    input.set(text[..cursor].to_string(), cursor, cx)
                });
                new_line.update(cx, |input, cx| input.set(tail, 0, cx));
                composer.lines.insert(index + 1, new_line);
                composer._subscriptions.push(subscription);
                self.focus_field(Field::Line(index + 1), None, cx);
            }
            // Backspace at the start joins the line onto the one above.
            (Field::Line(index), InputEvent::BackspaceAtStart) if index > 0 => {
                let Some(composer) = &mut self.compose else {
                    return;
                };
                let removed = composer.lines.remove(index);
                let tail = removed.read(cx).text();
                let previous = composer.lines[index - 1].clone();
                let head = previous.read(cx).text();
                let join = head.len();
                previous.update(cx, |input, cx| input.set(format!("{head}{tail}"), join, cx));
                self.focus_field(Field::Line(index - 1), None, cx);
            }
            _ => {}
        }
    }

    /// The account the open composer writes from.
    pub(super) fn compose_from(&self) -> Option<String> {
        let composer = self.compose.as_ref()?;
        Some(
            composer
                .account
                .clone()
                .unwrap_or_else(|| self.account_id.clone()),
        )
    }

    /// The composer's From can change: with more than one account, or an account with
    /// other addresses (aliases). A reply too: it goes from its thread's account unless
    /// changed (see `Composer::reply_home`).
    fn can_change_from(&self) -> bool {
        !self.is_demo() && self.compose.is_some() && several_addresses(&self.settings.accounts)
    }

    /// The account `id` as Settings keep it.
    pub(super) fn account_ref(&self, id: &str) -> Option<&crate::settings::AccountRef> {
        self.settings.accounts.iter().find(|a| a.id == id)
    }

    /// Every address the account `id` sends from: its own, then its aliases. The address
    /// shown alone for an account Settings do not have (the sample's).
    pub(super) fn own_addresses(&self, id: &str) -> Vec<String> {
        match self.account_ref(id) {
            Some(account) => account
                .addresses()
                .into_iter()
                .map(str::to_string)
                .collect(),
            None => vec![self.account.to_string()],
        }
    }

    /// The alias of the account `id` with this address, as From says it (its name too);
    /// `None` for its own address or one it does not have.
    pub(super) fn alias_from(&self, id: &str, address: &str) -> Option<mail::Person> {
        self.account_ref(id)?.alias(address).map(alias_person)
    }

    /// Whether `address` is one of the shown account's: its own or an alias.
    pub(super) fn shown_owns(&self, address: &str) -> bool {
        let address = address.trim();
        (!address.is_empty() && address.eq_ignore_ascii_case(self.account.trim()))
            || self
                .account_ref(&self.account_id)
                .is_some_and(|a| a.owns(address))
    }

    /// The address the open composer sends from: its alias, or its account's own.
    pub(super) fn compose_address(&self) -> Option<String> {
        let composer = self.compose.as_ref()?;
        if let Some(from) = &composer.from {
            return Some(from.address.clone());
        }
        let id = self.compose_from()?;
        self.signature_accounts()
            .into_iter()
            .find(|(account, _)| *account == id)
            .map(|(_, email)| email)
    }

    /// The From row shows whenever there is a message: who it is from, always; a menu to
    /// change it only where there is another account to change to (`can_change_from`).
    fn shows_from(&self) -> bool {
        self.compose.is_some()
    }

    /// The composer's From changes. A draft it already saved is deleted from the old
    /// account's Drafts and saved again in the new one's.
    ///
    /// Files it has from Gmail (a forward's, a draft's) are in the old account, which the
    /// new one cannot read: they are read first, and From changes once the message holds
    /// them itself.
    ///
    /// `alias` is the account's other address picked, if one was: within the same account
    /// only that and its signature change (the draft stays where it is).
    pub(super) fn set_compose_account(
        &mut self,
        id: String,
        alias: Option<mail::Person>,
        cx: &mut Context<Self>,
    ) {
        if !self.can_change_from() {
            return;
        }
        let from = self.compose_from();
        let Some(composer) = &mut self.compose else {
            return;
        };
        if from.as_deref() == Some(id.as_str()) {
            // Back to the account it is in: a change under way is called off.
            let called_off = composer.moving_to.take().is_some();
            if composer.from != alias {
                composer.from = alias;
                self.change_signature_to_from(&id);
                self.composer_changed(cx);
            }
            if called_off {
                cx.notify();
            }
            return;
        }
        if self.client_for(Some(&id)).is_none() {
            self.notice = Some(t!("compose-not-connected"));
            cx.notify();
            return;
        }
        let old_client = self.client_for(from.as_deref());
        let Some(composer) = &mut self.compose else {
            return;
        };
        if composer.kept.is_empty() {
            self.switch_compose_account(id, alias, cx);
            return;
        }
        let Some(client) = old_client else {
            return;
        };
        // Already reading them (another account was picked a moment ago): only the
        // account to change to is new.
        if composer.moving_to.replace((id, alias)).is_some() {
            cx.notify();
            return;
        }
        let (serial, kept) = (composer.serial, composer.kept.clone());
        cx.notify();
        cx.spawn(async move |this, cx| {
            let read = cx
                .background_executor()
                .spawn(async move {
                    kept.into_iter()
                        .map(|att| {
                            let bytes = client.download(&att.message_id, &att.attachment_id)?;
                            let file = mail::OutgoingFile {
                                name: att.name.clone(),
                                mime: att.mime.clone(),
                                bytes,
                            };
                            Ok((att, file))
                        })
                        .collect::<anyhow::Result<Vec<_>>>()
                })
                .await;
            this.update(cx, |this, cx| this.attachments_read(serial, read, cx))
                .ok();
        })
        .detach();
    }

    /// The files a composer had in Gmail were read (or not) so that its From can change.
    fn attachments_read(
        &mut self,
        serial: u64,
        read: anyhow::Result<Vec<(mail::Attachment, mail::OutgoingFile)>>,
        cx: &mut Context<Self>,
    ) {
        // Closed or sent meanwhile: it stays in the account it was in.
        let Some(composer) = self.compose.as_mut().filter(|c| c.serial == serial) else {
            return;
        };
        match read {
            Ok(read) => {
                take_over(&mut composer.kept, &mut composer.files, read);
                // Called off meanwhile: the files are the message's own now, which is as good.
                if composer.kept.is_empty()
                    && let Some((id, alias)) = composer.moving_to.take()
                {
                    self.switch_compose_account(id, alias, cx);
                }
            }
            Err(error) => {
                composer.moving_to = None;
                self.notice = Some(t!("compose-from-not-changed", error = error.to_string()));
            }
        }
        cx.notify();
    }

    /// Puts the signature of the address the composer is now from (`account`, and its
    /// alias in `from`) in place of the one it had, when that is another.
    fn change_signature_to_from(&mut self, account: &str) {
        let from = self.compose.as_ref().and_then(|c| c.from.clone());
        let signature = self.default_signature_for(account, from.as_ref());
        // One edited for this message stays: only choosing another signature replaces it.
        if self.compose_signature_edited() {
            return;
        }
        let Some(composer) = &mut self.compose else {
            return;
        };
        if composer.signature != signature {
            composer.signature = signature;
            composer.show_signature = true;
            composer.edits += 1;
            composer.saved = false;
        }
    }

    /// The message's signature was edited for it alone: it is no longer the saved one it
    /// came from.
    pub(super) fn compose_signature_edited(&self) -> bool {
        self.compose
            .as_ref()
            .and_then(|c| c.signature.as_ref())
            .is_some_and(|(id, html)| {
                self.settings
                    .signature(id)
                    .is_some_and(|saved| &saved.html != html)
            })
    }

    /// From changes to `id` (to its `alias`, if one was picked), for a composer with
    /// nothing left in the old account but its saved draft.
    fn switch_compose_account(
        &mut self,
        id: String,
        alias: Option<mail::Person>,
        cx: &mut Context<Self>,
    ) {
        if self.client_for(Some(&id)).is_none() {
            self.notice = Some(t!("compose-not-connected"));
            cx.notify();
            return;
        }
        let old = self.compose_from();
        let old_client = self.client_for(old.as_deref());
        let Some(composer) = &mut self.compose else {
            return;
        };
        composer.account = Some(id.clone());
        if composer.from != alias {
            composer.from = alias;
            composer.edits += 1;
            composer.saved = false;
        }
        // A reply's thread is its own account's: from another, it goes without it (its
        // reply headers still thread it for whoever gets it), and back home it has it again.
        if let Some(reply) = &mut composer.reply {
            if composer.reply_home.is_none()
                && let Some(home) = old.clone()
                && !reply.thread_id.is_empty()
            {
                composer.reply_home = Some((home, reply.thread_id.clone()));
            }
            reply.thread_id = match &composer.reply_home {
                Some((home, thread)) if *home == id => thread.clone(),
                Some(_) => String::new(),
                None => reply.thread_id.clone(),
            };
        }
        // A message from another account has that account's signature.
        self.change_signature_to_from(&id);
        let Some(composer) = &mut self.compose else {
            return;
        };
        // What quitting would keep belongs to the old account: start afresh.
        composer.saved_as = SavedAs::default();
        let serial = composer.serial;
        let moved = composer.draft_id.take();
        if let (Some(draft), Some(client)) = (moved.clone(), old_client) {
            std::thread::spawn(move || {
                if let Err(error) = client.delete_draft(&draft)
                    && !mail::is_gone(&error)
                {
                    eprintln!("nimbra: a draft left in the account it was moved from");
                }
            });
        }
        if moved.is_some() || composer.saving {
            // Unsaved in the new account: it counts as an edit, so it is saved there.
            composer.edits += 1;
            composer.saved = false;
            self.save_composer(serial, false, cx);
        }
        cx.notify();
    }

    /// Who a new message is from: the account on screen, or in a view of every account
    /// (All inboxes and the like) the default account.
    fn new_message_account(&self) -> Option<String> {
        if self.is_demo() || self.settings.accounts.len() < 2 {
            return None;
        }
        let id = if matches!(self.mailbox, View::Every(_)) {
            self.settings.default_account()?.to_string()
        } else {
            self.account_id.clone()
        };
        self.client_for(Some(&id)).map(|_| id)
    }

    /// `dock`: docked under a conversation, the width of its column and its side padding,
    /// so the fields, the text and the footer line up with the messages above.
    pub(super) fn compose_view(
        &self,
        t: &Theme,
        viewport: (f32, f32),
        dock: Option<(f32, f32)>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let Some(composer) = &self.compose else {
            return div().into_any_element();
        };
        let full = composer.full;
        let pointing = composer.pointing;
        let docked = self.compose_docked();
        let (width, height) = composer.size;
        let height = if docked {
            dock_height(height, viewport.1)
        } else {
            height
        };
        let (left, top) = composer
            .position
            .unwrap_or((((viewport.0 - width) / 2.).max(0.), 96.));
        // Its own window keeps the text in a readable column instead of stretching it edge to
        // edge; docked, it keeps to the conversation's.
        let dock = dock.filter(|_| docked);
        // The editor's text keeps to the same column, from the next frame.
        if dock.is_some() && composer.dock_column.replace(dock) != dock {
            cx.notify();
        }
        let column = |d: Div| match dock {
            _ if full => d.w_full().max_w(dp(860.)),
            Some((width, _)) => d.w_full().max_w(dp(width)),
            None => d.w_full(),
        };
        // How far in the rows start: the labels and the text, and the icons (whose buttons
        // pad their glyphs by 6 more).
        let side = dock.map_or(20., |(_, side)| side);
        let dock_foot = Some(self.sidebar_foot.get()).filter(|foot| {
            dock.is_some()
                && self.compose_host.is_none()
                && *foot > 0.
                && self.sidebar_open
                && !self.sidebar_sliding()
        });
        let icons = side - 6.;
        let field = |label: &str,
                     input: &Entity<TextInput>,
                     lead: Vec<AnyElement>,
                     trailing: Option<AnyElement>,
                     below: Option<AnyElement>| {
            div()
                .flex()
                .justify_center()
                .border_b_1()
                .border_color(t.border)
                .child(
                    column(div())
                        .relative()
                        .flex()
                        .items_center()
                        .gap(dp(12.))
                        .px(dp(side))
                        .py(dp(10.))
                        .child(
                            div()
                                .w(dp(56.))
                                .flex_none()
                                .text_color(t.text3)
                                .child(label.to_string()),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w(dp(0.))
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap(dp(6.))
                                .text_size(dp(14.))
                                .children(lead)
                                .child(div().flex_1().min_w(dp(120.)).child(input.clone())),
                        )
                        .children(trailing)
                        .children(below),
                )
        };
        // Each finished address is a pill with a button to take it off.
        let pills = |field: Field, cx: &mut Context<Self>| -> Vec<AnyElement> {
            let Some(slot) = Composer::slot(field) else {
                return Vec::new();
            };
            composer.chips[slot]
                .iter()
                .enumerate()
                .map(|(i, address)| {
                    let hover = t.hover;
                    let person = mail::address_of(address);
                    div()
                        .flex()
                        .items_center()
                        .gap(dp(4.))
                        .pl(dp(2.))
                        .pr(dp(3.))
                        .py(dp(1.))
                        .rounded_full()
                        .bg(t.hover)
                        .border_1()
                        .border_color(t.border_strong)
                        .text_size(dp(13.))
                        // Typed here by the user: their own address wears their picture.
                        .child(div().mr(dp(1.)).child(self.face_held(
                            &person,
                            nimbra_core::accounts::Held::OwnCopy,
                            crate::data::tone_for(&person),
                            &crate::data::initials(&person),
                            16.,
                        )))
                        .child(short(address, 34))
                        .child(
                            div()
                                .id(("remove-recipient", slot * 1000 + i))
                                .flex()
                                .items_center()
                                .justify_center()
                                .size(dp(16.))
                                .rounded_full()
                                .cursor_pointer()
                                .text_color(t.text3)
                                .hover(move |s| s.bg(hover))
                                .child("×")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if let Some(composer) = &mut this.compose
                                        && i < composer.chips[slot].len()
                                    {
                                        composer.chips[slot].remove(i);
                                        composer.sync_placeholder(field, cx);
                                        this.composer_changed(cx);
                                        cx.notify();
                                    }
                                })),
                        )
                        .into_any_element()
                })
                .collect()
        };
        // "Cc Bcc" opens the two extra recipient fields: a small pill the keyboard stops on
        // (Tab), pressed with Space or Return; gone once they show.
        let cc_toggle = (!composer.show_cc).then(|| {
            let (hover, ring, bright, held) = (t.hover, t.border_strong, t.text, t.selected);
            let accent = t.violet;
            div()
                .id("show-cc")
                .key_context("ComposePill")
                .track_focus(&composer.cc_pill)
                .flex_none()
                .px(dp(8.))
                .py(dp(1.))
                .rounded_full()
                .border_1()
                .border_color(t.border)
                .text_size(dp(12.))
                .text_color(t.text3)
                .cursor_pointer()
                .hover(move |s| s.bg(hover).border_color(ring).text_color(bright))
                .active(move |s| s.bg(held))
                .focus(move |s| s.border_color(accent).text_color(bright))
                .tooltip(tip(t.dark, t!("compose-add-cc-bcc"), ""))
                .child(t!("compose-cc-bcc"))
                .on_action(cx.listener(|this, _: &PillOpen, _, cx| this.open_cc(cx)))
                .on_action(cx.listener(|this, _: &PillNext, _, cx| {
                    this.step_stop(Stop::ShowCc, 1, true, cx)
                }))
                .on_action(cx.listener(|this, _: &PillPrev, _, cx| {
                    this.step_stop(Stop::ShowCc, -1, true, cx)
                }))
                .on_click(cx.listener(|this, _, _, cx| this.open_cc(cx)))
                .into_any_element()
        });
        // An arrow on the line between Cc and Bcc folds the two away again; only while both
        // are empty, so no recipient is ever hidden.
        let cc_empty = composer.chips[1].is_empty()
            && composer.chips[2].is_empty()
            && composer.cc.read(cx).text().trim().is_empty()
            && composer.bcc.read(cx).text().trim().is_empty();
        let cc_fold = (composer.show_cc && cc_empty).then(|| {
            let (hover, ring, bright) = (t.hover, t.border_strong, t.text);
            let card = t.raised;
            // Solid, so the line under it does not show through; the hover tint is a layer
            // inside it, as the app's other icon buttons have theirs (`ui::icon_button`).
            div()
                .id("hide-cc")
                .group("hide-cc")
                .absolute()
                .top(dp(-12.))
                // The footer's side space, so it ends in line with Send (and the attachment
                // row's arrow).
                .right(dp(14.))
                .size(dp(22.))
                .rounded_full()
                .bg(card)
                .border_1()
                .border_color(t.border)
                .cursor_pointer()
                .hover(move |s| s.border_color(ring))
                .tooltip(tip(t.dark, t!("compose-hide-cc-bcc"), ""))
                .child(
                    div()
                        .size_full()
                        .rounded_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .group_hover("hide-cc", move |s| s.bg(hover))
                        .child(
                            icon("up", 12., t.text3)
                                .group_hover("hide-cc", move |s| s.text_color(bright)),
                        ),
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    if let Some(composer) = &mut this.compose {
                        composer.show_cc = false;
                        let to = composer.to.clone();
                        this.pending_focus = Some(to.read(cx).focus_handle(cx));
                        cx.notify();
                    }
                }))
                .into_any_element()
        });
        // Address suggestions float over the fields below, in a window of their own (see
        // `suggest_popup`). Under the field, only an anchor that tells it where to be.
        let mut dropdown: Option<(Field, AnyElement)> = composer.suggest.as_ref().map(|s| {
            let owner = cx.weak_entity();
            let anchor = gpui::canvas(
                move |bounds, window, cx| {
                    let at = suggest_popup::anchor_at(window, bounds.origin);
                    let composer_window = window.window_handle();
                    if let Some(at) = at {
                        cx.defer(move |cx| {
                            owner
                                .update(cx, |this, cx| {
                                    this.place_suggestions(at, composer_window, cx)
                                })
                                .ok();
                        });
                    }
                },
                |_, _, _, _| {},
            )
            .w(dp(suggest_popup::SUGGEST_WIDTH))
            .h(dp(1.));
            // Takes no room: the fields below stay where they are.
            let strip = div()
                .h(dp(0.))
                .flex()
                .justify_center()
                .child(column(div()).pl(dp(side + 64.)).pr(dp(side)).child(anchor));
            (s.field, strip.into_any_element())
        });
        let mut drop_for = |f: Field| -> Option<AnyElement> {
            if dropdown.as_ref().is_some_and(|(field, _)| *field == f) {
                dropdown.take().map(|(_, el)| el)
            } else {
                None
            }
        };
        // Attached files, each with an eye to preview it and a × to take it off.
        let chip = |id: usize, name: &str, size: u64, preview: OnClick, remove: OnClick| {
            let hover = t.hover;
            // Each button is a square as tall as the chip, with a line on its left in the
            // chip's border colour.
            let button = |key: &'static str, label: SharedString| {
                div()
                    .id((key, id))
                    .flex()
                    .items_center()
                    .justify_center()
                    .h_full()
                    .w(dp(28.))
                    .border_l_1()
                    .border_color(t.border)
                    .cursor_pointer()
                    .text_color(t.text3)
                    .hover(move |s| s.bg(hover))
                    .tooltip(tip(t.dark, label, ""))
            };
            div()
                .flex()
                .items_center()
                .gap(dp(6.))
                .h(dp(28.))
                .pl(dp(10.))
                .rounded(dp(8.))
                .overflow_hidden()
                .bg(t.hover)
                .border_1()
                .border_color(t.border)
                .child(icon("clip", 13., t.text3))
                .child(short(name, 32))
                // A forwarded message's size is not known until it is read.
                .when(size > 0, |d| d.child(meta(file_size(size), t.text3)))
                .child(
                    div()
                        .flex()
                        .h_full()
                        .ml(dp(4.))
                        // Quick Look is the Mac's: elsewhere a file being attached is one the
                        // user picked on this computer, or one already in the account.
                        .when(cfg!(target_os = "macos"), |d| {
                            d.child(
                                button("preview-file", t!("compose-preview-file"))
                                    .child(icon("eye", 13., t.text3))
                                    .on_click(preview),
                            )
                        })
                        .child(
                            button("remove-file", t!("compose-remove-file"))
                                .child(icon("x", 13., t.text3))
                                .on_click(remove),
                        ),
                )
        };
        let attached = !composer.files.is_empty() || !composer.kept.is_empty();
        let chips: Vec<AnyElement> = composer
            .files
            .iter()
            .enumerate()
            .map(|(i, f)| {
                chip(
                    i,
                    &f.name,
                    f.bytes.len() as u64,
                    // Read at the click, not on every frame: a file can be 25 MB.
                    Box::new(cx.listener(move |this, _, _, cx| {
                        let file = this
                            .compose
                            .as_ref()
                            .and_then(|c| c.files.get(i))
                            .map(|f| (f.name.clone(), f.bytes.clone()));
                        if let Some((name, bytes)) = file {
                            this.preview_file(name, bytes, cx)
                        }
                    })),
                    Box::new(cx.listener(move |this, _, _, cx| {
                        if let Some(composer) = &mut this.compose
                            && i < composer.files.len()
                        {
                            composer.files.remove(i);
                            this.composer_changed(cx);
                            cx.notify();
                        }
                    })),
                )
                .into_any_element()
            })
            .chain(composer.kept.iter().enumerate().map(|(i, att)| {
                let att_for_preview = att.clone();
                chip(
                    1000 + i,
                    &att.name,
                    att.size,
                    // Already in the account: downloaded first, as one in received mail.
                    Box::new(cx.listener(move |this, _, _, cx| {
                        let account = this.compose_from();
                        this.fetch_attachment(
                            att_for_preview.clone(),
                            account.as_deref(),
                            reading::Fetch::Preview,
                            cx,
                        )
                    })),
                    Box::new(cx.listener(move |this, _, _, cx| {
                        if let Some(composer) = &mut this.compose
                            && i < composer.kept.len()
                        {
                            composer.kept.remove(i);
                            this.composer_changed(cx);
                            cx.notify();
                        }
                    })),
                )
                .into_any_element()
            }))
            .collect();
        let accent = t.violet;
        let title = if composer.draft_id.is_some() {
            Some(t!("compose-pill-draft"))
        } else if composer.reply.is_some() {
            Some(t!("compose-reply"))
        } else {
            None
        };
        // What it is, and the buttons for the card. Floating, they end its header row; in
        // its own window they sit in the top right corner, level with the traffic lights.
        let controls = div()
            .flex()
            .items_center()
            .gap(dp(8.))
            // What it is (a draft being edited, or a reply), as a pill before
            // the buttons. A new message has none.
            .children(title.map(|title| pill(t, &title, accent).mr(dp(4.))))
            // A reply: out from under its conversation to float, or back under it.
            .when(self.dock_here(), |d| {
                d.child(
                    icon_button(t, if docked { "pop-out" } else { "dock" })
                        .id("compose-dock")
                        .press(t)
                        .tooltip(tip(
                            t.dark,
                            if docked {
                                t!("compose-pop-out")
                            } else {
                                t!("compose-dock")
                            },
                            "",
                        ))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                this.toggle_dock(cx)
                            }),
                        ),
                )
            })
            .when(!self.compose_detached, |d| {
                d.child(
                    icon_button(t, "detach")
                        .id("compose-detach")
                        .press(t)
                        .tooltip(tip(
                            t.dark,
                            t!("compose-open-window"),
                            crate::shortcuts::label("full-compose"),
                        ))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                this.detach_compose(cx)
                            }),
                        ),
                )
            })
            // Close (asks about the draft if there is one). A window of
            // its own has its close button in the title bar instead.
            .when(!self.compose_detached, |d| {
                d.child(
                    icon_button(t, "x")
                        .id("compose-close")
                        .press(t)
                        .tooltip(tip(t.dark, t!("compose-close"), "esc"))
                        // On press, not release: a press that takes the
                        // keyboard from the editor (a native view) can lose
                        // its release, which made a click need doing twice.
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                this.request_close_compose(cx)
                            }),
                        ),
                )
            })
            .when(self.compose_detached, |d| {
                d.child(
                    icon_button(t, "attach")
                        .id("compose-attach")
                        .press(t)
                        .tooltip(tip(
                            t.dark,
                            t!("compose-back-into-window"),
                            crate::shortcuts::label("full-compose"),
                        ))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                this.attach_compose(cx)
                            }),
                        ),
                )
                .child(kbd(t, "esc"))
            });
        // In its own window on the Mac they sit in the top corner, level with the traffic
        // lights. Windows and Linux draw the window's buttons in their own title bar: there
        // the composer starts with From, its buttons on that line, as in the floating card.
        let lights = full && cfg!(target_os = "macos");
        let (inline_controls, corner_controls) = if lights {
            (None, Some(controls))
        } else {
            (Some(controls), None)
        };
        let card = div()
            .id("compose-card")
            .flex()
            .flex_col()
            .bg(t.raised)
            .on_drop(cx.listener(|this, paths: &gpui::ExternalPaths, _, cx| {
                this.attach_files(paths.paths().to_vec(), cx)
            }))
            .drag_over::<gpui::ExternalPaths>(move |style, _, _, _| style.border_color(accent))
            .when(full, |d| d.relative().size_full())
            // Under the conversation, across the whole pane, divided from it by a line like its own.
            .when(docked, |d| {
                d.relative()
                    .w_full()
                    .h(dp(height))
                    .border_t_1()
                    .border_color(t.border)
                    .child(
                        gpui::canvas(
                            {
                                let at = composer.dock_rect.clone();
                                move |bounds, _, _| {
                                    at.set(Some((
                                        from_screen(bounds.origin.x),
                                        from_screen(bounds.origin.y),
                                        from_screen(bounds.size.width),
                                        from_screen(bounds.size.height),
                                    )))
                                }
                            },
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .size_full(),
                    )
            })
            .when(!full && !docked, |d| {
                d.absolute()
                    .left(dp(left))
                    .top(dp(top))
                    .w(dp(width))
                    .h(dp(height))
                    .rounded(dp(18.))
                    .border_1()
                    // The app's own faint line: its shadow sets it apart from the mail.
                    .border_color(t.border)
                    // A plain shadow: no coloured glow spilling over the mail behind.
                    .shadow(vec![shadow(
                        c(0x000000, if t.dark { 0.6 } else { 0.2 }),
                        30.,
                        80.,
                        -10.,
                    )])
            })
            .child(
                div()
                    .flex()
                    .justify_center()
                    // In its own window on the Mac the header also clears the traffic lights
                    // and is the strip you drag or double-click (elsewhere the title bar is).
                    .when(lights, |d| {
                        d.pt(dp(36.)).on_mouse_down(MouseButton::Left, drag_or_zoom)
                    })
                    .when(!full && !docked, |d| {
                        d.cursor(gpui::CursorStyle::OpenHand).on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, event, _, cx| {
                                this.grab_composer(Grab::Move, event, cx)
                            }),
                        )
                    })
                    // A field of its own when From shows, divided from To as the fields are.
                    .when(self.shows_from(), |d| d.border_b_1().border_color(t.border))
                    .child(
                        column(div())
                            .flex()
                            .items_center()
                            .gap(dp(8.))
                            .px(dp(side))
                            // The same above and below, so the buttons sit in the middle,
                            // level with From.
                            .py(dp(8.))
                            // A new message: who it is from, and a menu to change it.
                            .when(self.shows_from(), |d| {
                                // The account it is changing to shows at once, with what
                                // it is waiting for.
                                let moving = composer.moving_to.is_some();
                                let email = match &composer.moving_to {
                                    Some((_, Some(alias))) => Some(alias.address.clone()),
                                    Some((id, None)) => self
                                        .signature_accounts()
                                        .into_iter()
                                        .find(|(account, _)| account == id)
                                        .map(|(_, email)| email),
                                    None => self.compose_address(),
                                }
                                .unwrap_or_default();
                                // An alias wears its account's photo (or initial).
                                let account = composer
                                    .moving_to
                                    .as_ref()
                                    .map(|(id, _)| id.clone())
                                    .or_else(|| self.compose_from());
                                let photo =
                                    account.as_ref().and_then(|id| self.photos.get(id).cloned());
                                let account_email = account
                                    .and_then(|id| {
                                        self.signature_accounts()
                                            .into_iter()
                                            .find(|(account, _)| *account == id)
                                    })
                                    .map_or_else(|| email.clone(), |(_, email)| email);
                                // As big as the recipients' pictures in their chips below.
                                let face = menus::account_face(&account_email, photo.as_ref(), 16.);
                                let anchor = self.from_anchor.clone();
                                let hover = t.hover;
                                let (ring, from_focus) = (t.violet, composer.from_focus.clone());
                                let changes = self.can_change_from();
                                // The label is the fields' label column (56 wide, 12 to the
                                // value) and only the photo and address are the button. This
                                // row's gap is 8, and the button's padding takes the other 4
                                // and 3 more: the photo and the address sit as a recipient's
                                // do in their chip below.
                                d.child(
                                    div()
                                        .w(dp(56.))
                                        .flex_none()
                                        .text_color(t.text3)
                                        .child(t!("compose-from")),
                                )
                                .child(
                                    div()
                                        .id("compose-from")
                                        .flex()
                                        .items_center()
                                        .relative()
                                        // A chip's: its gap and its photo's margin.
                                        .gap(dp(5.))
                                        .min_w(dp(0.))
                                        // A clear border, for the focus ring; the padding is
                                        // 1 less to keep the photo where it was.
                                        .pl(dp(menus::FROM_PHOTO_INSET - 1.))
                                        .pr(dp(7.))
                                        .py(dp(2.))
                                        .rounded(dp(7.))
                                        .border_1()
                                        .border_color(gpui::transparent_black())
                                        .child(face)
                                        .child(
                                            div()
                                                .min_w(dp(0.))
                                                .truncate()
                                                .text_size(dp(14.))
                                                .text_color(t.text2)
                                                .child(email),
                                        )
                                        // One account: the address only, nothing to open.
                                        .when(changes, |d| {
                                            // A Tab stop: Space, Return, ↑ or ↓ opens the menu.
                                            d.key_context("ComposeFrom")
                                                .track_focus(&from_focus)
                                                .focus(move |s| s.border_color(ring))
                                                .on_action(cx.listener(
                                                    |this, _: &PillOpen, window, cx| {
                                                        if !this.menu_open() {
                                                            this.toggle_menu(Menu::From, window, cx)
                                                        }
                                                    },
                                                ))
                                                .on_action(cx.listener(
                                                    |this, _: &PillNext, _, cx| {
                                                        this.step_stop(Stop::From, 1, true, cx)
                                                    },
                                                ))
                                                .on_action(cx.listener(
                                                    |this, _: &PillPrev, _, cx| {
                                                        this.step_stop(Stop::From, -1, true, cx)
                                                    },
                                                ))
                                                .cursor_pointer()
                                                .hover(move |s| s.bg(hover))
                                                .when(self.menu == Some(Menu::From), |d| {
                                                    d.bg(t.selected)
                                                })
                                                .tooltip(tip(t.dark, t!("compose-from-tip"), ""))
                                                .child(icon("down", 12., t.text3))
                                                // Where it is, for its menu to open under it.
                                                .child(
                                                    gpui::canvas(
                                                        move |bounds, _, _| {
                                                            anchor.set((
                                                                from_screen(bounds.origin.x),
                                                                from_screen(
                                                                    bounds.origin.y
                                                                        + bounds.size.height,
                                                                ),
                                                            ));
                                                        },
                                                        |_, _, _, _| {},
                                                    )
                                                    // Over the border too: the button's
                                                    // outer edge, as before it had one.
                                                    .absolute()
                                                    .top(dp(-1.))
                                                    .left(dp(-1.))
                                                    .right(dp(-1.))
                                                    .bottom(dp(-1.)),
                                                )
                                                // On press, as the header's other buttons (it
                                                // is also where the card is dragged from).
                                                .on_mouse_down(
                                                    MouseButton::Left,
                                                    cx.listener(|this, _, window, cx| {
                                                        cx.stop_propagation();
                                                        this.toggle_menu(Menu::From, window, cx)
                                                    }),
                                                )
                                        }),
                                )
                                .when(moving, |d| {
                                    d.child(meta(t!("compose-moving-attachments"), t.text3))
                                })
                            })
                            .child(div().flex_1())
                            // They end where the fields' text does (Cc Bcc): an icon button's
                            // box reaches 7 past its icon (30 around 16). In a window of its own
                            // the last is the Esc key, which ends at its own edge.
                            .children(
                                inline_controls.map(|c| {
                                    c.mr(dp(if self.compose_detached { 0. } else { -7. }))
                                }),
                            ),
                    ),
            )
            .child(field(
                &t!("compose-to"),
                &composer.to,
                pills(Field::To, cx),
                cc_toggle,
                None,
            ))
            .children(drop_for(Field::To))
            .when(composer.show_cc, |d| {
                d.child(field(
                    &t!("compose-cc"),
                    &composer.cc,
                    pills(Field::Cc, cx),
                    None,
                    None,
                ))
                .children(drop_for(Field::Cc))
                // The arrow is the Bcc row's, drawn over the line above it, so it is on
                // top of both rows.
                .child(field(
                    &t!("compose-bcc"),
                    &composer.bcc,
                    pills(Field::Bcc, cx),
                    cc_fold,
                    None,
                ))
                .children(drop_for(Field::Bcc))
            })
            .child(field(
                &t!("compose-subject"),
                &composer.subject,
                Vec::new(),
                None,
                None,
            ))
            .when(composer.rich, |d| {
                let editor = self.editor.clone();
                let origin = self.editor_origin.clone();
                // While the card moves or is resized, the editor's picture in its place
                // (`lift_editor`).
                let picture = self
                    .editor_picture
                    .clone()
                    .filter(|_| composer.grab.is_some());
                // The notices the main window draws over it (window points), cut out of it.
                let zoom = crate::ui::zoom();
                // On a message window's desk, the menu drawn in that window.
                let notches: Vec<_> = match self.desk_at {
                    None => self.notches(viewport),
                    Some(desk) => self.inline_menu_in(desk).into_iter().collect(),
                }
                .into_iter()
                .map(|(x, y, w, h)| (x * zoom, y * zoom, w * zoom, h * zoom))
                .collect();
                let tool = |id: usize,
                            name: &'static str,
                            label: &'static str,
                            key: &'static str,
                            command: &'static str,
                            active: bool| {
                    let hover = t.hover;
                    div()
                        .id(("format", id))
                        .press(t)
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_center()
                        .size(dp(28.))
                        .rounded(dp(7.))
                        .cursor_pointer()
                        .hover(move |s| s.bg(hover))
                        .when(active, |d| d.bg(t.hover).border_1().border_color(t.border))
                        .child(icon(name, 15., if active { t.text } else { t.text2 }))
                        .on_hover(cx.listener(move |this, hovered: &bool, window, cx| {
                            // Hovered in a window without the keyboard too: its own hint.
                            let desk = desk_key_of(window);
                            this.on_desk(desk, cx, |this, cx| {
                                if *hovered {
                                    this.format_hint = Some((label, key));
                                } else if this.format_hint.is_some_and(|(l, _)| l == label) {
                                    this.format_hint = None;
                                }
                                cx.notify();
                            });
                        }))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(editor) = &this.editor {
                                editor.exec(command);
                            }
                            this.pending_focus = Some(this.editor_focus.clone());
                            cx.notify();
                        }))
                };
                let f = composer.format;
                let gap = || div().w(dp(1.)).h(dp(16.)).mx(dp(4.)).bg(t.border);
                d.child(
                    div()
                        .flex()
                        .justify_center()
                        .border_b_1()
                        .border_color(t.border)
                        .child(
                            column(div())
                                .flex()
                                .items_center()
                                .gap(dp(2.))
                                .px(dp(icons))
                                .py(dp(5.))
                                .child(tool(0, "bold", "compose-format-bold", "⌘B", "bold", f[0]))
                                .child(tool(
                                    1,
                                    "italic",
                                    "compose-format-italic",
                                    "⌘I",
                                    "italic",
                                    f[1],
                                ))
                                .child(tool(
                                    2,
                                    "underline",
                                    "compose-format-underline",
                                    "⌘U",
                                    "underline",
                                    f[2],
                                ))
                                .child(gap())
                                .child(tool(3, "link", "compose-format-link", "⌘K", "link", false))
                                .child(gap())
                                .child(tool(
                                    4,
                                    "bullets",
                                    "compose-format-bullets",
                                    "⇧⌘8",
                                    "insertUnorderedList",
                                    f[3],
                                ))
                                .child(tool(
                                    5,
                                    "numbers",
                                    "compose-format-numbers",
                                    "⇧⌘7",
                                    "insertOrderedList",
                                    f[4],
                                ))
                                .child(tool(
                                    6,
                                    "quote",
                                    "compose-format-quote",
                                    "",
                                    "blockquote",
                                    false,
                                ))
                                .child(gap())
                                .child(tool(
                                    7,
                                    "clear-format",
                                    "compose-format-clear",
                                    "",
                                    "removeFormat",
                                    false,
                                ))
                                .child(div().flex_1())
                                .when_some(self.format_hint, |d, (label, key)| {
                                    d.child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(dp(8.))
                                            .text_size(dp(12.))
                                            .text_color(t.text2)
                                            // The hint keeps the message's key.
                                            .child(crate::i18n::lookup(label, None))
                                            .when(!key.is_empty(), |d| d.child(kbd(t, key))),
                                    )
                                }),
                        ),
                )
                // The editor is a native web view: this element only reserves its space and
                // tells it where that space is each frame.
                .child(
                    div()
                        .id("compose-body")
                        .relative()
                        .flex_1()
                        .min_h(dp(0.))
                        .when(pointing, |d| d.cursor(gpui::CursorStyle::PointingHand))
                        // Where the editor is set (`set_bounds` below, in window points).
                        // At the size it was taken at, from the top left, cut to the body
                        // as the card is resized: stretched, its text would warp.
                        .when_some(picture, |d, (picture, (width, height))| {
                            let inset = gpui::px(if full { 0. } else { 6. });
                            d.child(
                                div()
                                    .absolute()
                                    .top_0()
                                    .bottom_0()
                                    .left(inset)
                                    .right(inset)
                                    .overflow_hidden()
                                    .child(
                                        gpui::img(picture).w(gpui::px(width)).h(gpui::px(height)),
                                    ),
                            )
                        })
                        .key_context("Editor")
                        .track_focus(&self.editor_focus)
                        .child(
                            gpui::canvas(
                                move |bounds, window, _| {
                                    // Floating, the editor (a native view) leaves the card's
                                    // side edges free for resizing.
                                    let inset = if full { 0. } else { 6. };
                                    origin.set((
                                        f32::from(bounds.origin.x) + inset,
                                        f32::from(bounds.origin.y),
                                    ));
                                    if let Some(editor) = &editor {
                                        editor.set_scale(window.scale_factor());
                                        // In whole points, rounded inward: resizing leaves
                                        // the space a fraction (the edge follows the
                                        // mouse), and a native view rounded outward covers
                                        // the line under it.
                                        let top = f32::from(bounds.origin.y).ceil();
                                        let bottom = f32::from(bounds.bottom()).floor();
                                        editor.set_bounds(
                                            f32::from(bounds.origin.x) + inset,
                                            top,
                                            f32::from(bounds.size.width) - 2. * inset,
                                            (bottom - top).max(1.),
                                        );
                                        editor.set_notches(&notches);
                                    }
                                },
                                |_, _, _, _| {},
                            )
                            .size_full(),
                        ),
                )
            })
            .when(!composer.rich, |d| {
                d.child(
                    div()
                        .id("compose-body")
                        .flex()
                        .justify_center()
                        .flex_1()
                        .min_h(dp(0.))
                        .overflow_y_scroll()
                        .child(
                            column(div())
                                .flex()
                                .flex_col()
                                .px(dp(side))
                                .py(dp(if full { 24. } else { 14. }))
                                .text_size(dp(15.))
                                .children(composer.lines.iter().cloned())
                                // The quoted earlier message stays folded behind "…".
                                .when_some(composer.quoted.clone(), |d, quoted| {
                                    d.child(
                                        div().flex().pt(dp(10.)).child(
                                            div()
                                                .id("toggle-quoted")
                                                .px(dp(8.))
                                                .rounded(dp(6.))
                                                .bg(t.hover)
                                                .border_1()
                                                .border_color(t.border)
                                                .text_color(t.text3)
                                                .cursor_pointer()
                                                // As the formatted editor's (`editor.html`).
                                                .hover(|s| {
                                                    s.text_color(t.text)
                                                        .border_color(t.border_strong)
                                                })
                                                .child("•••")
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    if let Some(composer) = &mut this.compose {
                                                        composer.show_quoted =
                                                            !composer.show_quoted;
                                                        cx.notify();
                                                    }
                                                })),
                                        ),
                                    )
                                    .when(
                                        composer.show_quoted,
                                        |d| {
                                            d.child(
                                                div()
                                                    .mt(dp(10.))
                                                    .pl(dp(14.))
                                                    .border_l_2()
                                                    .border_color(t.border_strong)
                                                    .text_size(dp(14.))
                                                    .line_height(dp(22.))
                                                    .text_color(t.text3)
                                                    .child(short(&quoted, 6000)),
                                            )
                                        },
                                    )
                                }),
                        ),
                )
            })
            // The attached files, in a row over the footer with the paperclip that adds them
            // and Send: they are the last thing seen before sending. None, no row. More
            // than one line of them folds to the first, with an arrow to open the rest, as
            // a conversation's messages do (same time, curve and arrow); open, the row is
            // never taller than `FILES_MAX` and scrolls, so the message and Send always
            // keep their room.
            .when(attached, |d| {
                let fold = composer.files_fold.clone();
                let open = composer.files_open;
                let full = fold.full.get().max(FILES_LINE);
                let more = full > FILES_LINE + 0.5;
                let target = if open {
                    full.min(FILES_MAX)
                } else {
                    FILES_LINE
                };
                let (shown, turn, moving, from) = match fold.moving.get() {
                    Some((from, start, closing)) => {
                        let t = (start.elapsed().as_secs_f32() / FOLD_TIME).clamp(0., 1.);
                        let eased = ease_in_out(t);
                        if t >= 1. {
                            fold.moving.set(None);
                        }
                        if closing {
                            fold.scroll.set_offset(gpui::point(
                                px(0.),
                                px(fold.scroll_from.get() * (1. - eased)),
                            ));
                        }
                        (
                            from + (target - from) * eased,
                            if closing { 1. - eased } else { eased },
                            t < 1.,
                            from,
                        )
                    }
                    None => (target, if open { 1. } else { 0. }, false, target),
                };
                // The room the row takes stays at its larger height while it moves, so the
                // message above (a web view, which follows a frame late) is resized once,
                // not every frame: the row slides within it, against the footer.
                let room = if moving { from.max(target) } else { target };
                let scrolls = open && !moving && full > FILES_MAX + 0.5;
                let noted = fold.clone();
                let hover = t.hover;
                let lines = div()
                    .relative()
                    .flex_none()
                    .flex()
                    .flex_wrap()
                    .gap(dp(8.))
                    // Inside what scrolls, so the chips pass under the lines over and
                    // under the row rather than stopping short of them.
                    .py(dp(FILES_PAD))
                    .children(chips)
                    // Notes how tall every line is, for the fold.
                    .child(
                        gpui::canvas(
                            move |bounds, window, _| {
                                // Without the room over and under the chips.
                                let height = from_screen(bounds.size.height) - FILES_PAD * 2.;
                                // A new height can bring or take away the arrow: draw again.
                                if (noted.full.get() - height).abs() > 0.5 {
                                    noted.full.set(height);
                                    window.refresh();
                                }
                                if moving {
                                    window.request_animation_frame();
                                }
                            },
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full(),
                    );
                // The edges fade into the card where there is more of the list to see, by
                // how much more (so they come and go with the scroll, never at once): at the
                // top once scrolled down, at the bottom until its end. Folded, the bottom one
                // also hides the top of the next line. Solid for the outer part, so nothing
                // shows through right at the line.
                let scrolled = -from_screen(fold.scroll.offset().y);
                let end = from_screen(fold.scroll.max_offset().y);
                let top = (scrolled / FILES_PAD).clamp(0., 1.);
                // Not scrolling, the bottom one is always there: it is the card's colour over
                // empty space, and it must not wait for the chips to be measured, or a line
                // dropped in shows for a frame before it.
                let bottom = if scrolls {
                    ((end - scrolled) / FILES_PAD).clamp(0., 1.)
                } else {
                    1.
                };
                // The colour the composer is drawn on, in every place it is.
                let card = t.raised;
                let clear = Hsla { a: 0., ..card };
                let edge = |angle: f32| {
                    gpui::linear_gradient(
                        angle,
                        gpui::linear_color_stop(card, 0.4),
                        gpui::linear_color_stop(clear, 1.),
                    )
                };
                // The same size whether it scrolls or not, so nothing jumps when the row
                // starts to fold: from the line over the row to the line under it.
                let clip = div()
                    .relative()
                    .flex_1()
                    .min_w(dp(0.))
                    .h(dp(shown + FILES_PAD * 2.))
                    .child(
                        div()
                            .id("files-lines")
                            .size_full()
                            .flex()
                            .flex_col()
                            .track_scroll(&fold.scroll)
                            .map(|d| {
                                if scrolls {
                                    d.overflow_y_scroll()
                                } else {
                                    d.overflow_hidden()
                                }
                            })
                            // The fades follow the scroll.
                            .on_scroll(cx.listener(|_, _, _, cx| cx.notify()))
                            .child(lines),
                    )
                    .when(top > 0., |d| {
                        d.child(
                            div()
                                .absolute()
                                .top_0()
                                .left_0()
                                .right_0()
                                .h(dp(FILES_PAD))
                                .opacity(top)
                                .bg(edge(180.)),
                        )
                    })
                    .when(bottom > 0., |d| {
                        d.child(
                            div()
                                .absolute()
                                .bottom_0()
                                .left_0()
                                .right_0()
                                .h(dp(FILES_PAD))
                                .opacity(bottom)
                                .bg(edge(0.)),
                        )
                    });
                let arrow = div()
                    .id("files-fold")
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .size(dp(FILES_LINE))
                    .rounded(dp(8.))
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover))
                    .tooltip(tip(
                        t.dark,
                        if open {
                            t!("compose-files-fold")
                        } else {
                            t!("compose-files-unfold")
                        },
                        "",
                    ))
                    .child(fold_arrow(turn, t.text3))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(c) = &mut this.compose {
                            let closing = c.files_open;
                            c.files_open = !closing;
                            // Folding scrolls back to the top as it goes; opening starts there.
                            let at = if closing {
                                f32::from(c.files_fold.scroll.offset().y)
                            } else {
                                0.
                            };
                            c.files_fold.scroll_from.set(at);
                            if !closing {
                                c.files_fold.scroll.set_offset(gpui::point(px(0.), px(0.)));
                            }
                            c.files_fold.moving.set(Some((
                                shown,
                                std::time::Instant::now(),
                                closing,
                            )));
                            cx.notify();
                        }
                    }));
                d.child(
                    div()
                        .flex()
                        .flex_col()
                        .justify_end()
                        // Gives way when the composer is short (resized, Cc and Bcc open),
                        // down to one line, so the footer always stays in the card.
                        .flex_shrink_1()
                        .min_h(dp(FILES_LINE + FILES_PAD * 2. + 1.))
                        .overflow_hidden()
                        .h(dp(room + FILES_PAD * 2. + 1.))
                        .child(
                            div()
                                .flex_none()
                                .flex()
                                .justify_center()
                                .border_t_1()
                                .border_color(t.border)
                                .child(
                                    column(div())
                                        .flex()
                                        .items_start()
                                        .gap(dp(8.))
                                        .pl(dp(side))
                                        // The footer's, so the arrow ends in line with Send.
                                        .pr(dp(side))
                                        .child(clip)
                                        .when(more || open, |d| d.child(arrow.mt(dp(FILES_PAD)))),
                                ),
                        ),
                )
            })
            // What went wrong, across the composer above its buttons.
            .when_some(composer.error.clone(), |d, error| {
                d.child(
                    div()
                        .flex()
                        .justify_center()
                        .border_t_1()
                        .border_color(t.border)
                        .child(
                            column(div())
                                .px(dp(icons))
                                .pt(dp(12.))
                                .child(crate::ui::error_callout(t, &error, None)),
                        ),
                )
            })
            .child(
                div()
                    .flex()
                    .justify_center()
                    .items_center()
                    .when(composer.error.is_none(), |d| {
                        d.border_t_1().border_color(t.border)
                    })
                    // Docked beside the open sidebar, as tall as its footer, so the two lines
                    // above them meet.
                    .when_some(dock_foot, |d, foot| d.min_h(dp(foot)))
                    .child(
                        column(div())
                            .flex()
                            .items_center()
                            .gap(dp(8.))
                            // The paperclip's glyph in line with the text; Send's edge with
                            // Cc Bcc's and the header's buttons.
                            .pl(dp(icons))
                            .pr(dp(side))
                            .py(dp(12.))
                            .child(
                                icon_button(t, "clip")
                                    .id("attach")
                                    .press(t)
                                    .tooltip(tip(
                                        t.dark,
                                        t!("compose-attach-files"),
                                        crate::shortcuts::label("attach-files"),
                                    ))
                                    .on_click(cx.listener(|this, _, _, cx| this.pick_files(cx))),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(dp(0.))
                                    .pl(dp(4.))
                                    .text_color(t.text3)
                                    // One line, cut with "…" where the buttons leave too
                                    // little room (a longer language, a narrow composer).
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    // What went wrong is in the callout above.
                                    .child(if composer.sending {
                                        t!("compose-status-sending")
                                    } else if composer.saving {
                                        t!("compose-status-saving")
                                    } else if composer.saved {
                                        t!("compose-status-saved")
                                    } else if self.connection.is_none() {
                                        t!("compose-status-sample")
                                    } else if attached {
                                        // The row above says what is attached.
                                        SharedString::default()
                                    } else {
                                        t!("compose-status-drop")
                                    }),
                            )
                            .child(
                                icon_button(t, "trash")
                                    .id("discard")
                                    .press(t)
                                    .tooltip(tip(t.dark, t!("compose-discard-draft"), ""))
                                    .on_click(
                                        cx.listener(|this, _, _, cx| this.discard_compose(cx)),
                                    ),
                            )
                            .child(
                                button(
                                    t,
                                    ButtonKind::Secondary,
                                    &t!("compose-send-later"),
                                    Some(crate::shortcuts::label("send-later").as_str())
                                        .filter(|k| !k.is_empty()),
                                )
                                .id("send-later")
                                .press_soft()
                                .tooltip(tip(t.dark, t!("compose-send-later-tip"), ""))
                                .on_click(cx.listener(
                                    |this, _, window, cx| this.open_send_later_menu(window, cx),
                                )),
                            )
                            .child(crate::ui::glow(
                                button(t, ButtonKind::Primary, &t!("compose-send"), Some("⌘↵"))
                                    .id("send")
                                    .press_soft()
                                    .when(composer.sending, |d| d.opacity(0.5))
                                    .on_click(cx.listener(|this, _, _, cx| this.send_mail(cx))),
                                "send",
                                true,
                            )),
                    ),
            )
            // Last, so they are above the header strip that moves the window. The traffic
            // lights' middle is 25 pt down (18 to their top, 14 tall); the 30 pt buttons are
            // centred on it.
            .children(
                corner_controls.map(|controls| controls.absolute().top(dp(10.)).right(dp(16.))),
            )
            // Docked, its top edge sets how tall it is.
            .when(docked, |d| {
                d.child(
                    div()
                        .absolute()
                        .top(dp(-8.))
                        .left(dp(16.))
                        .right(dp(16.))
                        .h(dp(14.))
                        .cursor(gpui::CursorStyle::ResizeUpDown)
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, event, _, cx| {
                                cx.stop_propagation();
                                this.grab_composer(Grab::Resize(0, -1), event, cx)
                            }),
                        ),
                )
            })
            // Every edge and corner resizes the floating card (no visible grip).
            .when(!full && !docked, |d| {
                use gpui::CursorStyle as C;
                // Each handle reaches a little past the card (where the mouse also comes to
                // the app over a message window's email) and a little inside it.
                const EDGE: f32 = 6.;
                const CORNER: f32 = 16.;
                const OUT: f32 = 8.;
                let handles: [(i8, i8, C); 8] = [
                    (-1, -1, C::ResizeUpLeftDownRight),
                    (1, 1, C::ResizeUpLeftDownRight),
                    (1, -1, C::ResizeUpRightDownLeft),
                    (-1, 1, C::ResizeUpRightDownLeft),
                    (0, -1, C::ResizeUpDown),
                    (0, 1, C::ResizeUpDown),
                    (-1, 0, C::ResizeLeftRight),
                    (1, 0, C::ResizeLeftRight),
                ];
                // Edges first, so the corners sit on top of them.
                d.children(handles.into_iter().rev().map(|(hx, hy, cursor)| {
                    let corner = hx != 0 && hy != 0;
                    let mut h = div().absolute().cursor(cursor);
                    h = match hx {
                        -1 => h.left(dp(-OUT)),
                        1 => h.right(dp(-OUT)),
                        _ => h.left(dp(CORNER)).right(dp(CORNER)),
                    };
                    h = match hy {
                        -1 => h.top(dp(-OUT)),
                        1 => h.bottom(dp(-OUT)),
                        _ => h.top(dp(CORNER)).bottom(dp(CORNER)),
                    };
                    if corner {
                        h = h.size(dp(CORNER + OUT));
                    } else if hx == 0 {
                        h = h.h(dp(EDGE + OUT));
                    } else {
                        h = h.w(dp(EDGE + OUT));
                    }
                    h.on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, event, _, cx| {
                            cx.stop_propagation();
                            this.grab_composer(Grab::Resize(hx, hy), event, cx)
                        }),
                    )
                }))
            })
            // "Save this draft?" over the composer.
            .when(self.compose_ask, |d| {
                d.child(
                    div()
                        .id("compose-ask")
                        // The keyboard is here while the question shows: Esc cancels (back
                        // to writing), Return saves the draft and ⌘⌫ discards it, as the
                        // buttons say.
                        .track_focus(&self.ask_focus)
                        .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                            let keys = &event.keystroke;
                            let m = keys.modifiers;
                            // ⌘⌫ on a Mac, Ctrl+Backspace elsewhere.
                            let command = if cfg!(target_os = "macos") {
                                m.platform && !m.control
                            } else {
                                m.control && !m.platform
                            };
                            if keys.key == "backspace"
                                && command
                                && !(m.alt || m.shift || m.function)
                            {
                                cx.stop_propagation();
                                this.answer_close_compose(false, cx);
                                return;
                            }
                            if keys.modifiers.modified() {
                                return;
                            }
                            match keys.key.as_str() {
                                "escape" => {
                                    cx.stop_propagation();
                                    this.request_close_compose(cx);
                                }
                                "enter" => {
                                    cx.stop_propagation();
                                    this.answer_close_compose(true, cx);
                                }
                                _ => {}
                            }
                        }))
                        .absolute()
                        // Over the composer's border too, which would stay bright around the
                        // dimmed composer otherwise (docked, it only has one on top).
                        .top(dp(-1.))
                        .left(dp(if docked { 0. } else { -1. }))
                        .right(dp(if docked { 0. } else { -1. }))
                        .bottom(dp(if docked { 0. } else { -1. }))
                        .flex()
                        .items_center()
                        .justify_center()
                        .when(!full && !docked, |d| d.rounded(dp(18.)))
                        // Clear of the composer's edges, however narrow it is.
                        .px(dp(16.))
                        .bg(t.scrim)
                        .occlude()
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(dp(14.))
                                // As wide as its buttons in a row (Ctrl+Backspace on
                                // Windows is longer than ⌘⌫), at most the composer's
                                // width: narrower, they wrap (below).
                                .max_w_full()
                                .p(dp(22.))
                                .rounded(dp(16.))
                                .bg(t.raised)
                                .border_1()
                                .border_color(t.border)
                                .shadow(vec![shadow(c(0x000000, 0.35), 18., 50., -8.)])
                                .child(serif(&t!("compose-save-title"), 24., t.text))
                                .child(meta(t!("compose-save-detail"), t.text2))
                                .child(
                                    crate::ui::dialog_buttons(
                                        Some(
                                            button(
                                                t,
                                                ButtonKind::Ghost,
                                                &t!("compose-discard"),
                                                Some("⌘⌫"),
                                            )
                                            .id("ask-discard")
                                            .press_soft()
                                            .text_color(t.rose)
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.answer_close_compose(false, cx)
                                            }))
                                            .into_any_element(),
                                        ),
                                        [
                                            button(
                                                t,
                                                ButtonKind::Secondary,
                                                &t!("compose-cancel"),
                                                Some("esc"),
                                            )
                                            .id("ask-cancel")
                                            .press_soft()
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.request_close_compose(cx)
                                            }))
                                            .into_any_element(),
                                            crate::ui::glow(
                                                button(
                                                    t,
                                                    ButtonKind::Primary,
                                                    &t!("compose-save-draft"),
                                                    Some("↵"),
                                                )
                                                .id("ask-save")
                                                .press_soft()
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.answer_close_compose(true, cx)
                                                })),
                                                "ask-save",
                                                true,
                                            )
                                            .into_any_element(),
                                        ],
                                    )
                                    .pt(dp(4.)),
                                ),
                        ),
                )
            });
        if docked {
            return card.into_any_element();
        }
        div()
            .id("compose-scrim")
            .absolute()
            .inset_0()
            .flex()
            .items_start()
            .justify_center()
            // A grabbed composer follows the mouse anywhere in the window.
            .on_mouse_move(
                cx.listener(move |this, event, _, cx| this.drag_composer(event, viewport, cx)),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.release_composer(cx)),
            )
            // The mail behind stays readable and scrolls, as over a message window; in the
            // main window nothing else there is clicked meanwhile.
            .when(self.compose_host.is_none(), |d| {
                d.block_mouse_except_scroll()
            })
            .child(card)
            .into_any_element()
    }
}

/// A window holding only the composer (the composer's detach button).
pub(super) struct ComposeWindow {
    pub(super) owner: Entity<Nimbra>,
    /// Has shown the composer (until then it may not be registered as its window yet).
    pub(super) shown: bool,
    pub(super) _observe: gpui::Subscription,
}

impl Render for ComposeWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Every window draws at the interface zoom.
        crate::ui::apply_zoom(window);
        let owner = self.owner.clone();
        let content = owner.update(cx, |n, cx| n.hosted_compose(window, cx));
        let t = owner.read(cx).theme();
        if content.is_some() && !self.shown {
            self.shown = true;
            // Drawn with its composer at last: it has the keyboard, so typing goes on here.
            // The window was made active as it opened, but a desktop whose focus follows
            // the mouse (Hyprland's default) gave it back to the window clicked in.
            window.defer(cx, |window, _| window.activate_window());
        }
        if content.is_none() && self.shown {
            // Sent, closed or discarded: the window goes with it.
            window.defer(cx, |window, _| window.remove_window());
        } else if let Some(title) = owner.update(cx, |n, cx| n.hosted_title(window, cx)) {
            window.set_window_title(&title);
        }
        div()
            .relative()
            .size_full()
            // The pop-up's colour, so it looks the same in a window of its own.
            .bg(t.raised)
            .font_family(crate::theme::SANS)
            .text_size(dp(13.))
            .line_height(dp(18.))
            .text_color(t.text)
            // ⌘W: asks about the draft (the window closes with the composer).
            .on_action(cx.listener(|this, _: &HideWindow, window, cx| {
                let handle = window.window_handle();
                this.owner.update(cx, |n, cx| {
                    if n.may_close_window(handle, cx) {
                        n.on_desk(Some(handle), cx, |n, cx| n.close_compose(cx));
                    }
                });
            }))
            .children(content)
            // On Linux the composer's menus (Signature, From) are drawn in this window, over
            // everything else; the editor leaves a hole for them (`notches`).
            .children(owner.update(cx, |n, cx| n.inline_menu_view(window.window_handle(), cx)))
    }
}

/// Files read from Gmail become the message's own: each one still in `kept` (not taken off
/// while it was read) moves to `files`.
fn take_over(
    kept: &mut Vec<mail::Attachment>,
    files: &mut Vec<mail::OutgoingFile>,
    read: Vec<(mail::Attachment, mail::OutgoingFile)>,
) {
    for (attachment, file) in read {
        if let Some(at) = kept.iter().position(|k| *k == attachment) {
            kept.remove(at);
            files.push(file);
        }
    }
}

/// Whether there is another address to send from: a second account, or an account's
/// alias.
fn several_addresses(accounts: &[crate::settings::AccountRef]) -> bool {
    accounts.len() >= 2 || accounts.iter().any(|a| !a.aliases.is_empty())
}

/// `out` as it goes from `account` (an id): an alias keeps its name, and the account's own
/// address takes the name set for it in Settings (`AccountRef::sent_from`; never Gmail's,
/// which adds its own). Mail from an alias with a reply-to address carries it as Reply-To.
pub(super) fn sent_as(
    accounts: &[crate::settings::AccountRef],
    account: &str,
    mut out: mail::Outgoing,
) -> mail::Outgoing {
    if let Some(entry) = accounts.iter().find(|a| a.id == account) {
        // Replies to an alias go where Gmail says they should.
        out.reply_to = entry.reply_to(out.from.as_ref());
        out.from = entry.sent_from(out.from.as_ref());
    }
    out
}

/// An alias as From says it: its address and the name it is sent with.
pub(super) fn alias_person(alias: &crate::settings::Alias) -> mail::Person {
    mail::Person {
        name: alias.name.clone(),
        address: alias.address.clone(),
    }
}

/// The From a saved draft opens with: the alias of `account` it was saved from (with the
/// name it was saved with, else the alias's), or `None` for the account's own address and
/// for one the account no longer has.
fn draft_alias(
    account: Option<&crate::settings::AccountRef>,
    from: &mail::Person,
) -> Option<mail::Person> {
    let alias = account?.alias(&from.address)?;
    let name = from.name.trim();
    Some(mail::Person {
        name: if name.is_empty() {
            alias.name.clone()
        } else {
            name.to_string()
        },
        address: alias.address.clone(),
    })
}

/// How often an open draft is asked after, at most, when Nimbra comes back to the front.
const RECHECK_MS: i64 = 15_000;

/// Send found its draft gone: sent or deleted elsewhere.
pub(super) fn draft_gone_on_send() -> SharedString {
    t!("compose-draft-gone-on-send")
}

/// A save over a draft that is no longer in Drafts found it was sent elsewhere (another
/// device, Gmail on the web) after it was last there.
#[derive(Debug)]
struct SentElsewhere;

impl std::fmt::Display for SentElsewhere {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&t!("compose-sent-elsewhere"))
    }
}

impl std::error::Error for SentElsewhere {}

/// Saves over `draft_id`. Should that draft be gone (sent or discarded elsewhere), it fails
/// with [`SentElsewhere`] when a message in its thread was sent since `in_drafts_at`, and
/// is saved as a new draft otherwise, so no edit is lost. Blocking (network).
fn save_or_redraft(
    client: &mail::Client,
    draft_id: Option<&str>,
    thread: Option<&str>,
    in_drafts_at: i64,
    outgoing: &mail::Outgoing,
) -> anyhow::Result<mail::SavedDraft> {
    match client.save_draft(draft_id, outgoing) {
        Err(error) if draft_id.is_some() && error.is::<mail::DraftGone>() => {
            let sent = thread
                .is_some_and(|thread| client.sent_since(thread, in_drafts_at).unwrap_or(false));
            if sent {
                Err(SentElsewhere.into())
            } else {
                client.save_draft(None, outgoing)
            }
        }
        saved => saved,
    }
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

/// An edited quote's HTML, still marked as the quote block (`editor::draft_parts` finds it
/// there when the draft is opened again), even once the editor took its outer block away.
fn quote_block(html: String) -> String {
    if ["class=\"gmail_quote", "class=\"nimbra-quote"]
        .iter()
        .any(|m| html.contains(m))
    {
        html
    } else {
        format!("<div class=\"nimbra-quote\">{html}</div>")
    }
}

/// The quote's text as edited in the editor (its lines without "> "), for the plain part:
/// the lines under a reply's "… wrote:" get theirs back. `None` once all of it is deleted.
fn edited_quote(text: &str) -> Option<String> {
    let text = text.trim_end();
    if text.trim().is_empty() {
        return None;
    }
    let lines: Vec<&str> = text.lines().collect();
    let Some(intro) = lines
        .iter()
        .take(2)
        .position(|l| l.trim_end().ends_with("wrote:"))
    else {
        return Some(text.to_string());
    };
    let mut quoted = lines[..=intro].join("\n");
    for line in &lines[intro + 1..] {
        quoted.push_str(if line.is_empty() { "\n>" } else { "\n> " });
        quoted.push_str(line);
    }
    Some(quoted)
}

/// A signature edited in the editor, as it is kept and sent: each picture the page shows
/// from its downloaded copy (a `data:` address) is its web address again, as in `kept`, the
/// signature it was edited from, and the whole is cleaned as any signature is.
fn edited_signature(shown: &str, kept: &str) -> String {
    edited_signature_with(shown, kept, nimbra_core::signature_images::data_uri)
}

/// `edited_signature`, with `copy` giving a picture's downloaded copy by its address.
fn edited_signature_with(shown: &str, kept: &str, copy: impl Fn(&str) -> Option<String>) -> String {
    let mut html = shown.to_string();
    for url in crate::signature::image_sources(kept) {
        if let Some(data) = copy(&url) {
            let url = url.replace('&', "&amp;").replace('"', "&quot;");
            html = html.replace(&data, &url);
        }
    }
    crate::signature::clean(&html)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_edited_quote_stays_quoted() {
        // A line taken out of a reply's quote, as the editor shows it (no "> ").
        let edited = edited_quote("On 1 Dec, Kristina wrote:\nLunch?\n\nRoom 4\n").unwrap();
        assert_eq!(edited, "On 1 Dec, Kristina wrote:\n> Lunch?\n>\n> Room 4");
        // Its HTML, whatever the editor left of it, is still found as the quote.
        let sent =
            crate::editor::message_html_quoting("Yes.", None, &quote_block("<b>Lunch?</b>".into()));
        assert_eq!(
            crate::editor::draft_parts(&sent)
                .map(|(own, _)| own)
                .as_deref(),
            Some("Yes.")
        );
        // A forward has no "wrote:" and stays as it is; all of it deleted leaves none.
        let forward = "---------- Forwarded message ---------\nFrom: Kristina";
        assert_eq!(edited_quote(forward).as_deref(), Some(forward));
        assert_eq!(edited_quote(" \n\n"), None);
    }

    #[test]
    fn an_edited_signature_keeps_its_links() {
        let kept = r#"<div>👋<br><strong>Luan Gjokaj</strong><br>UX Engineer &amp; Designer<br>🇲🇪 +382 69 660 777<br><a href="https://ch.linkedin.com/in/luangjokaj">LinkedIN</a><br> </div><div><strong>Riangle</strong> - <a href="https://riangle.com/">riangle.com</a></div>"#;
        let shown = crate::signature::for_display(kept);
        // The phone number taken out, as WebKit leaves the rest.
        let edited =
            edited_signature_with(&shown.replace("🇲🇪 +382 69 660 777<br>", ""), kept, |_| None);
        assert!(!edited.contains("660 777"));
        assert!(edited.contains(r#"<a href="https://ch.linkedin.com/in/luangjokaj">LinkedIN</a>"#));
        assert!(edited.contains(r#"<a href="https://riangle.com/">riangle.com</a>"#));
    }

    #[test]
    fn a_draft_keeps_its_signature_links() {
        let kept = r#"<div>👋<br><strong>Luan Gjokaj</strong><br><a href="https://ch.linkedin.com/in/luangjokaj">LinkedIN</a><br> </div><div><strong>Riangle</strong> - <a href="https://riangle.com/">riangle.com</a></div>"#;
        let saved = crate::editor::message_html("<p>Hi</p>", Some(kept), None);
        let (_, signature) = crate::editor::split_signature(&saved);
        let signature = crate::signature::clean(&signature.unwrap_or_default());
        assert!(signature.contains(r#"<a href="https://riangle.com/">riangle.com</a>"#));
    }

    #[test]
    fn an_edited_signature_sends_its_pictures_from_their_addresses() {
        let kept = r#"<p>Luan</p><p>+382 69 660 777</p><img src="https://riangle.com/logo.png?a=1&amp;b=2" width="80">"#;
        let copy = |url: &str| {
            (url == "https://riangle.com/logo.png?a=1&b=2")
                .then(|| "data:image/png;base64,AAAA".to_string())
        };
        // The phone number taken out; the logo as the page showed it, from its copy.
        let shown = r#"<p>Luan</p><img class="nimbra-picture" src="data:image/png;base64,AAAA" alt="" width="80">"#;
        let edited = edited_signature_with(shown, kept, copy);
        assert!(!edited.contains("660 777"));
        assert!(edited.contains("Luan"));
        assert!(edited.contains(r#"src="https://riangle.com/logo.png?a=1&amp;b=2""#));
        assert!(!edited.contains("data:"));
        // Nothing the page could add survives cleaning.
        let sneaky =
            edited_signature_with(r#"<p onclick="x()">Hi</p><script>x()</script>"#, kept, copy);
        assert!(!sneaky.contains("onclick") && !sneaky.contains("script"));
    }

    #[test]
    fn a_draft_gone_elsewhere_is_saved_again_as_a_new_one() {
        use mail::Provider as _;
        let fake = nimbra_core::testing::Fake::new("me@example.com");
        let outgoing = mail::Outgoing {
            to: "you@example.com".into(),
            subject: "Hello".into(),
            body: "Edits".into(),
            ..Default::default()
        };
        let first = fake.save_draft(None, &outgoing).unwrap();
        // Discarded on another device: the edits go to a new draft, not nowhere.
        fake.delete_draft(&first.id).unwrap();
        let saved = save_or_redraft(&*fake, Some(&first.id), Some("t"), 0, &outgoing).unwrap();
        assert_ne!(saved.id, first.id);
        assert!(fake.draft(&saved.id).is_ok());
        // A draft that is there is saved over as before.
        let again = save_or_redraft(&*fake, Some(&saved.id), Some("t"), 0, &outgoing).unwrap();
        assert_eq!(again.id, saved.id);
        // Asked after, as Nimbra comes back to the front: there, then gone.
        assert!(fake.draft_exists(&saved.id).unwrap());
        fake.delete_draft(&saved.id).unwrap();
        assert!(!fake.draft_exists(&saved.id).unwrap());
        // Sending it fails as gone and sends nothing, so it is never sent twice.
        let sent = fake.send_draft(&saved.id, &outgoing).unwrap_err();
        assert!(mail::is_gone(&sent));
    }

    fn account_with(email: &str, aliases: &[(&str, &str)]) -> crate::settings::AccountRef {
        let mut account = crate::settings::AccountRef {
            nickname: String::new(),
            color: None,
            id: email.into(),
            email: email.into(),
            name: String::new(),
            servers: None,
            oauth: None,
            aliases: Vec::new(),
            jmap: None,
            ews: None,
            own: Default::default(),
        };
        for (address, name) in aliases {
            account.add_alias(address, name).unwrap();
        }
        account
    }

    fn person(name: &str, address: &str) -> mail::Person {
        mail::Person {
            name: name.into(),
            address: address.into(),
        }
    }

    #[test]
    fn from_changes_with_a_second_account_or_an_alias() {
        let one = account_with("me@example.com", &[]);
        assert!(!several_addresses(std::slice::from_ref(&one)));
        assert!(several_addresses(&[
            one.clone(),
            account_with("you@example.com", &[])
        ]));
        let aliased = account_with("me@example.com", &[("hi@example.com", "Hi")]);
        assert!(several_addresses(&[aliased]));
        assert!(!several_addresses(&[]));
    }

    #[test]
    fn mail_from_an_alias_carries_its_reply_to() {
        let mut account = account_with("me@example.com", &[]);
        account.set_gmail_aliases(&[crate::settings::Alias {
            address: "team@example.com".into(),
            name: "Team".into(),
            reply_to: "desk@example.com".into(),
            ..crate::settings::Alias::default()
        }]);
        let accounts = [account];
        let from_alias = sent_as(
            &accounts,
            "me@example.com",
            mail::Outgoing {
                from: Some(person("Team", "team@example.com")),
                ..Default::default()
            },
        );
        assert_eq!(from_alias.reply_to, Some(person("", "desk@example.com")));
        assert_eq!(from_alias.from, Some(person("Team", "team@example.com")));
        let from_own = sent_as(&accounts, "me@example.com", mail::Outgoing::default());
        assert_eq!(from_own.reply_to, None);
    }

    #[test]
    fn a_draft_reopens_from_its_alias_only_while_the_account_has_it() {
        let account = account_with("me@example.com", &[("Hi@Example.com", "Hello Team")]);
        // Saved from the alias with a name: kept as saved, spelt as Settings spell it.
        assert_eq!(
            draft_alias(Some(&account), &person("Luan", "hi@example.com")),
            Some(person("Luan", "Hi@Example.com"))
        );
        // Without a name: the alias's.
        assert_eq!(
            draft_alias(Some(&account), &person(" ", "HI@example.com")),
            Some(person("Hello Team", "Hi@Example.com"))
        );
        // The account's own address, an address it no longer has, or no account.
        assert_eq!(
            draft_alias(Some(&account), &person("", "me@example.com")),
            None
        );
        assert_eq!(
            draft_alias(Some(&account), &person("", "old@example.com")),
            None
        );
        assert_eq!(draft_alias(None, &person("", "hi@example.com")), None);
        assert_eq!(
            alias_person(&account.aliases[0]),
            person("Hello Team", "Hi@Example.com")
        );
    }

    #[test]
    fn a_docked_composer_leaves_the_conversation_room() {
        // As asked for, while it fits.
        assert_eq!(dock_height(400., 920.), 400.);
        // Never so tall the conversation above has no room, nor shorter than its fields.
        assert_eq!(dock_height(900., 920.), 680.);
        assert_eq!(dock_height(100., 920.), 300.);
        assert_eq!(dock_height(400., 500.), 300.);
    }

    /// Every place Tab reaches from To, in order, back to To.
    fn tab_walk(from: bool, cc: bool, by: isize) -> Vec<Stop> {
        let places = Places { from, cc };
        let mut walk = vec![Stop::To];
        loop {
            let next = walk[walk.len() - 1].step(places, true, by);
            if next == Stop::To {
                return walk;
            }
            walk.push(next);
        }
    }

    #[test]
    fn tab_walks_every_place_in_order() {
        use Stop::*;
        assert_eq!(tab_walk(false, false, 1), [To, ShowCc, Subject, Body]);
        assert_eq!(tab_walk(false, true, 1), [To, Cc, Bcc, Subject, Body]);
        assert_eq!(tab_walk(true, false, 1), [To, ShowCc, Subject, Body, From]);
        assert_eq!(tab_walk(true, true, 1), [To, Cc, Bcc, Subject, Body, From]);
        // Shift-Tab is the same order backwards: From before To, round to the body.
        assert_eq!(tab_walk(true, false, -1), [To, From, Body, Subject, ShowCc]);
        let (one, several) = (
            Places {
                from: false,
                cc: false,
            },
            Places {
                from: true,
                cc: true,
            },
        );
        assert_eq!(To.step(one, true, -1), Body);
        assert_eq!(Body.step(several, true, -1), Subject);
        assert_eq!(Subject.step(one, true, -1), ShowCc);
        assert_eq!(Subject.step(several, true, -1), Bcc);
        assert_eq!(From.step(several, true, 1), To);
    }

    #[test]
    fn return_and_arrows_skip_the_buttons() {
        use Stop::*;
        let hidden = Places {
            from: true,
            cc: false,
        };
        let shown = Places {
            from: true,
            cc: true,
        };
        assert_eq!(To.step(hidden, false, 1), Subject);
        assert_eq!(To.step(shown, false, 1), Cc);
        assert_eq!(Subject.step(shown, false, -1), Bcc);
        assert_eq!(Subject.step(hidden, false, -1), To);
        // The button that just went away (the fields shown) counts from To.
        assert_eq!(ShowCc.step(shown, true, 1), Cc);
    }

    #[derive(Debug)]
    struct NotFound;
    impl std::fmt::Display for NotFound {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("Gmail error 404: Requested entity was not found.")
        }
    }
    impl std::error::Error for NotFound {}

    fn gone(error: &anyhow::Error) -> bool {
        error.is::<NotFound>()
    }

    #[test]
    fn a_draft_saved_into_another_thread_moves_its_rows_there() {
        let row = |id: &str, account: Option<&str>| Mail {
            row: crate::data::Row {
                id: Some(id.into()),
                account: account.map(String::from),
                ..Default::default()
            },
            ..Default::default()
        };
        // On screen (the account shown), kept for every account's Drafts, and another
        // account's row with the same id.
        let mut shown = vec![row("t1", None), row("t9", None)];
        let mut every = vec![row("t1", Some("a")), row("t1", Some("b"))];
        let rows = shown.iter_mut().chain(every.iter_mut());
        let moved = rethread(rows, "a", "a", "t1", "t2").unwrap();
        assert_eq!(moved.id.as_deref(), Some("t2"));
        let ids =
            |list: &[Mail]| -> Vec<String> { list.iter().filter_map(|m| m.id.clone()).collect() };
        assert_eq!(ids(&shown), ["t2", "t9"]);
        assert_eq!(ids(&every), ["t2", "t1"]);
        assert_eq!(every[1].account.as_deref(), Some("b"));
        // Another account's draft: only its own rows.
        let mut rows = vec![row("t1", None), row("t1", Some("b"))];
        rethread(rows.iter_mut(), "a", "b", "t1", "t3").unwrap();
        assert_eq!(ids(&rows), ["t1", "t3"]);
        // Nothing listed under it: nothing moves.
        assert!(rethread(rows.iter_mut(), "a", "a", "t7", "t8").is_none());
    }

    #[test]
    fn a_draft_not_found_just_after_a_save_is_asked_for_once_more() {
        // Found the second time: that answer, after one wait.
        let mut calls = 0;
        let mut waited = 0;
        let found = once_more(
            || {
                calls += 1;
                if calls == 1 {
                    Err(NotFound.into())
                } else {
                    Ok(7)
                }
            },
            gone,
            || waited += 1,
        );
        assert_eq!(found.unwrap(), 7);
        assert_eq!((calls, waited), (2, 1));
        // Not found twice: said plainly, not in Gmail's words.
        let still = once_more(
            || -> anyhow::Result<()> { Err(NotFound.into()) },
            gone,
            || {},
        );
        let error = still.unwrap_err();
        assert!(error.is::<StillSaving>());
        assert_eq!(
            error.to_string(),
            "That draft is still saving. Try again in a moment."
        );
        // Another failure is not tried again, and found at once needs no wait.
        let mut calls = 0;
        let other = once_more(
            || -> anyhow::Result<()> {
                calls += 1;
                Err(anyhow::anyhow!("offline"))
            },
            gone,
            || panic!("no wait"),
        );
        assert_eq!(
            (other.unwrap_err().to_string(), calls),
            ("offline".to_string(), 1)
        );
        assert_eq!(once_more(|| Ok(1), gone, || panic!("no wait")).unwrap(), 1);
    }

    fn attachment(name: &str) -> mail::Attachment {
        mail::Attachment {
            message_id: "m1".into(),
            attachment_id: format!("a-{name}"),
            name: name.into(),
            mime: "text/plain".into(),
            size: 3,
        }
    }

    fn read(name: &str) -> (mail::Attachment, mail::OutgoingFile) {
        let file = mail::OutgoingFile {
            name: name.into(),
            mime: "text/plain".into(),
            bytes: name.as_bytes().to_vec(),
        };
        (attachment(name), file)
    }

    #[test]
    fn files_read_from_gmail_become_the_messages_own() {
        let mut kept = vec![attachment("a"), attachment("b")];
        let mut files = Vec::new();
        take_over(&mut kept, &mut files, vec![read("a"), read("b")]);
        assert!(kept.is_empty());
        let names: Vec<&str> = files.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, ["a", "b"]);
    }

    #[test]
    fn a_file_taken_off_while_it_was_read_stays_off() {
        let mut kept = vec![attachment("b")];
        let mut files = Vec::new();
        take_over(&mut kept, &mut files, vec![read("a"), read("b")]);
        assert!(kept.is_empty());
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].name, "b");
    }

    #[test]
    fn reading_them_twice_attaches_them_once() {
        let mut kept = vec![attachment("a")];
        let mut files = Vec::new();
        take_over(&mut kept, &mut files, vec![read("a")]);
        take_over(&mut kept, &mut files, vec![read("a")]);
        assert_eq!(files.len(), 1);
    }
}
