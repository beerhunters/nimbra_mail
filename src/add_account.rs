//! Adding an account with a password (Zoho, iCloud, a company's own server, or Gmail with
//! an app password): the sheet that asks for the address and password, finds the servers,
//! checks that both take the password, and only then keeps the account. The same sheet asks
//! for the password again when a server stops taking it. Microsoft accounts (Outlook.com,
//! Microsoft 365) sign in with Microsoft in the browser instead, from its card or when the
//! address is found to be one; so does Google, from its card or for a Google address with
//! no password typed. Fastmail, and any server with JMAP, signs in with an API token in
//! the same form: once the address is typed (it leaves its field) and found to have JMAP,
//! the password field takes a token instead, with "Use a password instead" to go on over
//! IMAP. A new account starts at the cards (Google, Microsoft, another address); the
//! forms are behind them.

use super::*;
use crate::discover::Found;
use crate::imap_mail::Credential;
use crate::mail::AppPasswordProvider;
use crate::servers::{Secret, Security, Server, Servers};
use crate::settings::AccountRef;
use crate::ui::{error_callout, primary_fill, warning_callout};

#[path = "add_account/convert.rs"]
mod convert;
pub(super) use convert::{finish_interrupted_switch, upgrade_domain};

fn next_attempt() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// Google’s "G", in its colours, for the Add account cards. A PNG made from
/// `assets/google.svg` (`rsvg-convert -h 64 assets/google.svg -o assets/google.png`): GPUI
/// draws an SVG image with its red and blue swapped.
static GOOGLE_LOGO: std::sync::LazyLock<Arc<gpui::Image>> = std::sync::LazyLock::new(|| {
    Arc::new(gpui::Image::from_bytes(
        gpui::ImageFormat::Png,
        include_bytes!("../assets/google.png").to_vec(),
    ))
});

/// Whether a new Gmail account signs in with Google in the browser. Off while Google
/// reviews Nimbra: until then Google lets at most 100 people ever grant it access, and
/// that cap is nearly used up, so new Gmail accounts are added with an app password
/// instead (`docs/accounts.md`, Gmail while Google reviews Nimbra). Accounts that signed
/// in with Google before keep doing so, and can still choose it. Turn it on once Google
/// has verified Nimbra.
pub(super) const GOOGLE_SIGN_IN_FOR_NEW: bool = false;

/// Fastmail's page for making an API token.
const FASTMAIL_TOKENS: &str = "https://app.fastmail.com/settings/security/tokens";

/// The API token field's hint.
fn token_hint() -> SharedString {
    t!("accounts-token-hint")
}

/// The secret field's hint for a JMAP server other than Fastmail's.
fn secret_hint() -> SharedString {
    t!("accounts-secret-hint")
}

/// The open Add account sheet.
pub(super) struct AccountSheet {
    /// Asking again for an account that is already here (its password stopped working).
    pub(super) for_account: Option<String>,
    /// Shown in the Settings window (Accounts) rather than over the main window.
    pub(super) in_settings: bool,
    /// The first-run screen's: its cards are on that screen, and the sheet comes up over
    /// it only for a form.
    pub(super) on_welcome: bool,
    /// The field to put the keyboard in, for the window it is shown in to take.
    pub(super) focus: Option<FocusHandle>,
    /// The first step, for a new account: Google, Microsoft or another address, as cards.
    /// Another address shows the form, with Back.
    choosing: bool,
    /// The cards' Tab stops (Google, Microsoft, Exchange, another address).
    choices: [FocusHandle; 4],
    /// The form is for Gmail with an app password (the Google card, while Google's own
    /// sign-in is closed to new accounts).
    gmail: bool,
    /// The form is for an on-premise Exchange (EWS) account.
    ews: bool,
    /// The form is for a JMAP account: an address found to have JMAP, or signing in again to
    /// a JMAP account. Fastmail's takes an API token in the password field; any other
    /// server's takes the password, or an API key where the server makes them.
    jmap: bool,
    conversion: Option<convert::Conversion>,
    /// The JMAP form is Fastmail's: its title, the button to its page for a token, and a
    /// token, not a password. Kept after "Use a password instead", for the link back.
    fastmail: bool,
    /// The address last asked about for JMAP (lowercased), so leaving the field again
    /// with the same one asks no more.
    looked_up: Option<String>,
    /// The address whose JMAP server was turned down for a password ("Use a password
    /// instead"): it stays on the password form.
    chose_password: Option<String>,
    email: Entity<TextInput>,
    password: Entity<TextInput>,
    /// The server fields are shown: nothing was found, or the ones found did not work.
    manual: bool,
    username: Entity<TextInput>,
    imap_host: Entity<TextInput>,
    imap_port: Entity<TextInput>,
    imap_security: Security,
    smtp_host: Entity<TextInput>,
    smtp_port: Entity<TextInput>,
    smtp_security: Security,
    /// The certificates the user trusted for servers on this computer (incoming,
    /// outgoing), by fingerprint: `Server::certificate`.
    certificates: (Option<String>, Option<String>),
    /// Finding servers or checking the password.
    busy: bool,
    /// The security switches (incoming, outgoing): when each last changed, and how many
    /// times, so the highlight slides once per change.
    slid: [(Option<std::time::Instant>, u64); 2],
    /// Waiting for Microsoft's sign-in in the browser (with `busy`).
    microsoft: bool,
    error: Option<Problem>,
    /// The button that opens the page for making an app password: a Tab stop.
    how: FocusHandle,
    /// The Gmail callout's "Step by step" link to the help page: a Tab stop after `how`.
    steps: FocusHandle,
    /// The link under the form (Use a password instead, Use Google sign-in): the last Tab
    /// stop, when it shows.
    other_way: FocusHandle,
    /// Tells a finished check apart from one for an older attempt.
    attempt: u64,
    _subscriptions: Vec<gpui::Subscription>,
}

impl Nimbra {
    /// Opens the sheet over the main window: empty for a new account, or for `account`'s
    /// password.
    pub(super) fn open_account_sheet(
        &mut self,
        for_account: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.open_account_form(for_account, false, cx);
    }

    /// The sheet is open over the main window (not in Settings, nor the first-run
    /// screen's cards on that screen).
    pub(super) fn account_sheet_over_main(&self) -> bool {
        self.account_sheet
            .as_ref()
            .is_some_and(|s| !s.in_settings && !(s.on_welcome && s.choosing))
    }

    /// The first-run screen (signed out, no account yet) shows the providers' cards itself:
    /// they are an Add account sheet's, kept while that screen is up. Called as the main
    /// window draws.
    pub(super) fn keep_welcome_choices(&mut self, cx: &mut Context<Self>) {
        let welcome = self.status == Status::SignedOut && self.settings.accounts.is_empty();
        match &self.account_sheet {
            None if welcome => {
                self.open_account_form(None, false, cx);
                if let Some(sheet) = &mut self.account_sheet {
                    sheet.on_welcome = true;
                }
            }
            // A form opened over it some other way (Stuck on Google's page?): Back leads
            // to the screen's cards.
            Some(sheet)
                if welcome
                    && !sheet.on_welcome
                    && !sheet.in_settings
                    && sheet.for_account.is_none() =>
            {
                if let Some(sheet) = &mut self.account_sheet {
                    sheet.on_welcome = true;
                }
            }
            // Past the first run (an account came in): the cards go with the screen.
            Some(sheet) if sheet.on_welcome && sheet.choosing && !welcome => {
                self.account_sheet = None;
            }
            _ => {}
        }
    }

    /// The first-run screen's cards, and whatever is happening with them (Microsoft's
    /// sign-in, or what went wrong).
    pub(super) fn welcome_choices(&self, t: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.account_sheet.as_ref().filter(|s| s.on_welcome)?;
        Some(
            div()
                .w(dp(560.))
                .flex()
                .flex_col()
                .gap(dp(14.))
                .child(self.account_choice_cards(t, t.raised, cx))
                .child(
                    div()
                        .flex()
                        .justify_center()
                        .items_center()
                        .gap(dp(6.))
                        .child(icon("lock", 12., t.text3))
                        .child(meta(t!("accounts-private"), t.text3)),
                )
                .into_any_element(),
        )
    }

    /// The form shown in Settings, if it is, and the field to focus there (once).
    pub(super) fn account_form_in_settings(&mut self) -> Option<Option<FocusHandle>> {
        self.account_sheet
            .as_mut()
            .filter(|s| s.in_settings)
            .map(|s| s.focus.take())
    }

    /// Opens the form in the Settings window's Accounts section.
    pub(super) fn open_account_form_in_settings(&mut self, cx: &mut Context<Self>) {
        self.open_account_form(None, true, cx);
    }

    /// Opens the form for an existing account in the Settings window's Accounts section:
    /// a JMAP account's new API token, or an account's servers and password.
    pub(super) fn open_token_form_in_settings(&mut self, account: String, cx: &mut Context<Self>) {
        self.open_account_form(Some(account), true, cx);
    }

    fn open_account_form(
        &mut self,
        for_account: Option<String>,
        in_settings: bool,
        cx: &mut Context<Self>,
    ) {
        self.menu = None;
        let t = self.theme();
        // Stops in a window's Tab order (Settings' reaches the form from its back link), the
        // form keeping its own order between them.
        let field = |cx: &mut Context<Self>, hint: &str| {
            cx.new(|cx| {
                let mut input = TextInput::new(cx, hint, t.faint, t.violet);
                input.make_tab_stop();
                input
            })
        };
        let email = field(cx, "you@example.com");
        let password = field(cx, &t!("accounts-password-hint"));
        password.update(cx, |input, _| input.set_secret(true));
        let username = field(cx, &t!("accounts-username-hint"));
        let imap_host = field(cx, "imap.example.com");
        let imap_port = field(cx, "993");
        let smtp_host = field(cx, "smtp.example.com");
        let smtp_port = field(cx, "465");
        let mut manual = false;
        let mut security = (Security::Tls, Security::Tls);
        let mut certificates = (None, None);
        let (mut jmap, mut fastmail, mut ews) = (false, false, false);
        if let Some(account) = for_account
            .as_deref()
            .and_then(|id| self.settings.accounts.iter().find(|a| a.id == id))
        {
            let address = account.email.clone();
            email.update(cx, |input, cx| input.set(address, usize::MAX, cx));
            if let Some(server) = &account.ews {
                ews = true;
                imap_host.update(cx, |input, cx| input.set(server.host.clone(), usize::MAX, cx));
                username.update(cx, |input, cx| input.set(server.username.clone(), usize::MAX, cx));
            }
            if let Some(server) = &account.jmap {
                (jmap, fastmail) = (true, server.is_fastmail());
                let hint = if fastmail {
                    token_hint()
                } else {
                    secret_hint()
                };
                password.update(cx, |input, cx| input.set_placeholder(&hint, cx));
            }
            if let Some(servers) = &account.servers {
                manual = true;
                security = (servers.imap.security, servers.smtp.security);
                certificates = (
                    servers.imap.certificate.clone(),
                    servers.smtp.certificate.clone(),
                );
                for (input, text) in [
                    (&username, servers.username.clone()),
                    (&imap_host, servers.imap.host.clone()),
                    (&imap_port, servers.imap.port.to_string()),
                    (&smtp_host, servers.smtp.host.clone()),
                    (&smtp_port, servers.smtp.port.to_string()),
                ] {
                    input.update(cx, |input, cx| input.set(text, usize::MAX, cx));
                }
            }
        }
        let enter = |this: &mut Self,
                     input: Entity<TextInput>,
                     event: &InputEvent,
                     cx: &mut Context<Self>| {
            match event {
                InputEvent::Enter => this.account_sheet_continue(cx),
                InputEvent::Tab => {
                    let from = input.read(cx).focus_handle(cx);
                    this.account_sheet_tab(&from, false, cx)
                }
                InputEvent::BackTab => {
                    let from = input.read(cx).focus_handle(cx);
                    this.account_sheet_tab(&from, true, cx)
                }
                InputEvent::Changed => this.account_sheet_edited(cx),
                InputEvent::Blur => {
                    let email = this
                        .account_sheet
                        .as_ref()
                        .is_some_and(|sheet| sheet.email == input && !sheet.ews);
                    if email {
                        this.look_up_jmap(cx);
                    }
                }
                _ => {}
            }
        };
        let subscriptions = [
            &email, &password, &username, &imap_host, &imap_port, &smtp_host, &smtp_port,
        ]
        .into_iter()
        .map(|input| cx.subscribe(input, enter))
        .collect();
        let choices = [
            cx.focus_handle().tab_stop(true),
            cx.focus_handle().tab_stop(true),
            cx.focus_handle().tab_stop(true),
            cx.focus_handle().tab_stop(true),
        ];
        // A new account starts at the cards, the first of them taking the keyboard.
        let choosing = for_account.is_none();
        let focus = if for_account.is_some() {
            password.read(cx).focus_handle(cx)
        } else {
            choices[0].clone()
        };
        if !in_settings {
            self.pending_focus = Some(focus.clone());
        }
        self.account_sheet = Some(AccountSheet {
            for_account,
            in_settings,
            on_welcome: false,
            focus: in_settings.then_some(focus),
            choosing,
            choices,
            gmail: false,
            ews,
            jmap,
            conversion: None,
            fastmail,
            looked_up: None,
            chose_password: None,
            email,
            password,
            manual,
            username,
            imap_host,
            imap_port,
            imap_security: security.0,
            smtp_host,
            smtp_port,
            smtp_security: security.1,
            certificates,
            busy: false,
            slid: [(None, 0); 2],
            microsoft: false,
            error: None,
            how: cx.focus_handle(),
            steps: cx.focus_handle(),
            other_way: cx.focus_handle(),
            attempt: 0,
            _subscriptions: subscriptions,
        });
        cx.notify();
    }

    /// Shows the server fields with an example filled in (screenshots).
    pub(super) fn show_account_servers(&mut self, cx: &mut Context<Self>) {
        let Some(sheet) = &mut self.account_sheet else {
            return;
        };
        sheet.email.update(cx, |input, cx| {
            input.set("ana@example.com".into(), usize::MAX, cx)
        });
        sheet.password.update(cx, |input, cx| {
            input.set("app-password".into(), usize::MAX, cx)
        });
        fill(sheet, &guess("ana@example.com"), cx);
        sheet.manual = true;
        sheet.choosing = false;
        sheet.error = Some(t!("accounts-servers-not-found").into());
        cx.notify();
    }

    /// Tab: the keyboard goes to the next field shown, then the app-password links when
    /// they are shown (from the last, back to the first).
    fn account_sheet_tab(&mut self, from: &FocusHandle, back: bool, cx: &mut Context<Self>) {
        let footer = self.footer_link_shown(cx);
        let Some(sheet) = &mut self.account_sheet else {
            return;
        };
        let mut inputs = vec![&sheet.password];
        if sheet.conversion.is_none() {
            inputs.insert(0, &sheet.email);
        }
        if sheet.manual {
            inputs.extend([
                &sheet.username,
                &sheet.imap_host,
                &sheet.imap_port,
                &sheet.smtp_host,
                &sheet.smtp_port,
            ]);
        }
        let mut order: Vec<FocusHandle> = inputs
            .into_iter()
            .map(|input| input.read(cx).focus_handle(cx))
            .collect();
        if sheet.gmail {
            order.extend([sheet.how.clone(), sheet.steps.clone()]);
        } else if (sheet.jmap && sheet.fastmail)
            || sheet.app_password().is_some()
            || sheet.certificate_fix().is_some()
        {
            order.push(sheet.how.clone());
        }
        if footer {
            order.push(sheet.other_way.clone());
        }
        let Some(at) = order.iter().position(|focus| focus == from) else {
            return;
        };
        // Shift-Tab (`back`) goes to the field before, round from the first to the last.
        let step = if back { order.len() - 1 } else { 1 };
        let next = order[(at + step) % order.len()].clone();
        // The window the form is in takes it (see `focus`).
        if sheet.in_settings {
            sheet.focus = Some(next);
        } else {
            self.pending_focus = Some(next);
        }
        cx.notify();
    }

    /// Typing while the form is checked: the answer would be for what was there before, so
    /// it is dropped and the form can be sent again.
    fn account_sheet_edited(&mut self, cx: &mut Context<Self>) {
        let Some(sheet) = &mut self.account_sheet else {
            return;
        };
        if sheet.busy && !sheet.microsoft {
            sheet.busy = false;
            sheet.attempt = next_attempt();
            cx.notify();
        }
    }

    pub(super) fn close_account_sheet(&mut self, cx: &mut Context<Self>) {
        if self.conversion_pending {
            self.save_settings(cx);
        }
        let in_settings = self
            .account_sheet
            .take()
            .is_some_and(|sheet| sheet.in_settings);
        if !in_settings {
            self.pending_focus = Some(self.focus.clone());
        }
        cx.notify();
    }

    /// Continue: finds the servers (unless they are typed in), checks the password with
    /// both, and keeps the account.
    /// The certificate fix shown is picked: the server's name put in its field, or its
    /// certificate trusted, and the account checked again.
    fn apply_certificate_fix(&mut self, cx: &mut Context<Self>) {
        let Some(sheet) = &mut self.account_sheet else {
            return;
        };
        let Some(fix) = sheet.error.as_mut().and_then(|error| error.fix.take()) else {
            return;
        };
        match fix {
            CertificateFix::UseHost { incoming, host } => {
                let field = if incoming {
                    &sheet.imap_host
                } else {
                    &sheet.smtp_host
                };
                field.update(cx, |input, cx| input.set(host, usize::MAX, cx));
            }
            CertificateFix::Trust {
                incoming,
                fingerprint,
                ..
            } => {
                if incoming {
                    sheet.certificates.0 = Some(fingerprint);
                } else {
                    sheet.certificates.1 = Some(fingerprint);
                }
            }
        }
        sheet.error = None;
        self.account_sheet_continue(cx);
    }

    fn account_sheet_continue(&mut self, cx: &mut Context<Self>) {
        // Signing in again to a JMAP account: its session, as it was found when it was added.
        let session = self
            .account_sheet
            .as_ref()
            .and_then(|sheet| sheet.jmap_session(&self.settings.accounts));
        let Some(sheet) = &mut self.account_sheet else {
            return;
        };
        if sheet.busy {
            return;
        }
        let email = sheet.email.read(cx).text().trim().to_string();
        let password = sheet.password.read(cx).text();
        if !mail::is_address(&email) {
            sheet.error = Some(t!("accounts-whole-address").into());
            cx.notify();
            return;
        }
        if sheet.for_account.is_none()
            && let Some(why) = already_here(&self.settings.accounts, &email)
        {
            sheet.error = Some(why.into());
            cx.notify();
            return;
        }
        if sheet.ews {
            let host = sheet.imap_host.read(cx).text().trim().to_string();
            let user = sheet.username.read(cx).text().trim().to_string();
            let user = if user.is_empty() { email.clone() } else { user };
            let server = nimbra_core::ews::Server::new(&host, &user);
            if let Err(error) = server.check() {
                sheet.error = Some(error_text(&error).into());
                cx.notify();
                return;
            }
            if password.trim().is_empty() {
                sheet.error = Some(t!("accounts-type-password").into());
                sheet.retype_password(&mut self.pending_focus, cx);
                cx.notify();
                return;
            }
            sheet.busy = true;
            sheet.microsoft = false;
            sheet.error = None;
            sheet.attempt = next_attempt();
            let attempt = sheet.attempt;
            cx.notify();
            cx.spawn(async move |this, cx| {
                let check_server = server.clone();
                let check_password = password.clone();
                let res = cx
                    .background_executor()
                    .spawn(async move {
                        nimbra_core::ews::check_login(&check_server, &check_password)
                    })
                    .await;
                this.update(cx, |this, cx| {
                    this.ews_checked(attempt, email, server, password, res, cx);
                })
                .ok();
            })
            .detach();
            return;
        }
        if sheet.jmap {
            let token = password;
            let fastmail = sheet.fastmail;
            if token.trim().is_empty() {
                sheet.error = Some(
                    if fastmail {
                        t!("accounts-paste-token")
                    } else {
                        t!("accounts-type-password")
                    }
                    .into(),
                );
                sheet.retype_password(&mut self.pending_focus, cx);
                cx.notify();
                return;
            }
            sheet.busy = true;
            sheet.microsoft = false;
            sheet.error = None;
            sheet.attempt = next_attempt();
            let attempt = sheet.attempt;
            cx.notify();
            cx.spawn(async move |this, cx| {
                let address = email.clone();
                let outcome = cx
                    .background_executor()
                    .spawn(async move { check_jmap(&address, session, fastmail, &token) })
                    .await;
                this.update(cx, |this, cx| {
                    this.jmap_checked(attempt, email, outcome, cx)
                })
                .ok();
            })
            .detach();
            return;
        }
        // Without a password, what the address is decides (Google and Microsoft sign in
        // in the browser, and an address with JMAP takes an API token); typed servers
        // always need one.
        let chose_password = sheet.chose_password.as_deref() == Some(&email.to_lowercase());
        if password.is_empty() && (sheet.manual || chose_password) {
            sheet.error = Some(t!("accounts-type-password").into());
            sheet.retype_password(&mut self.pending_focus, cx);
            cx.notify();
            return;
        }
        let typed = if sheet.manual {
            match typed_servers(sheet, cx) {
                Ok(servers) => Some(servers),
                Err(error) => {
                    sheet.error = Some(error_text(&error).into());
                    cx.notify();
                    return;
                }
            }
        } else {
            None
        };
        sheet.busy = true;
        sheet.microsoft = false;
        sheet.error = None;
        sheet.attempt = next_attempt();
        let attempt = sheet.attempt;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let address = email.clone();
            let outcome = cx
                .background_executor()
                .spawn(async move { find_and_check(&address, &password, typed) })
                .await;
            this.update(cx, |this, cx| {
                this.account_checked(attempt, email, outcome, cx)
            })
            .ok();
        })
        .detach();
    }

    fn account_checked(
        &mut self,
        attempt: u64,
        email: String,
        outcome: Checked,
        cx: &mut Context<Self>,
    ) {
        let Some(sheet) = self.account_sheet.as_mut().filter(|s| s.attempt == attempt) else {
            return;
        };
        sheet.busy = false;
        match outcome {
            Checked::Google => {
                match google_without_password(GOOGLE_SIGN_IN_FOR_NEW, self.config.is_some()) {
                    Ok(()) => {
                        self.close_account_sheet(cx);
                        self.add_google_account(cx);
                    }
                    Err(problem) => {
                        sheet.error = Some(problem);
                        sheet.retype_password(&mut self.pending_focus, cx);
                        cx.notify();
                    }
                }
            }
            Checked::Jmap { fastmail } => {
                sheet.use_jmap(fastmail, cx);
                // A password typed for a server that takes one goes on over JMAP at once.
                if !fastmail && !sheet.password.read(cx).text().is_empty() {
                    self.account_sheet_continue(cx);
                    return;
                }
                sheet.retype_password(&mut self.pending_focus, cx);
                cx.notify();
            }
            Checked::NoPassword => {
                sheet.error = Some(t!("accounts-type-password").into());
                sheet.retype_password(&mut self.pending_focus, cx);
                cx.notify();
            }
            Checked::OAuth("Microsoft") if self.microsoft.is_some() => {
                self.continue_with_microsoft(cx);
            }
            Checked::OAuth(provider) => {
                sheet.error = Some(t!("accounts-oauth-missing", provider = provider).into());
                cx.notify();
            }
            // Nothing found, or the servers found did not take it: shown, to fix.
            Checked::Unknown(servers) => {
                if !sheet.manual {
                    fill(sheet, &servers, cx);
                    sheet.manual = true;
                }
                sheet.error = Some(t!("accounts-servers-not-found").into());
                cx.notify();
            }
            Checked::Failed {
                servers,
                why,
                refused,
                app_password,
                ask_username,
                fix,
            } => {
                // Gmail's servers are right whatever the password, and so are those of a
                // provider that wants an app password: only the password is asked. But an
                // iCloud custom domain needs its iCloud address as the user name: the
                // fields open on it, emptied, to type it.
                if ask_username {
                    if !sheet.manual {
                        fill(sheet, &servers, cx);
                        sheet.manual = true;
                    }
                    sheet.username.update(cx, |input, cx| {
                        input.set(String::new(), 0, cx);
                        input.set_placeholder("you@icloud.com", cx);
                    });
                } else if !sheet.manual
                    && !(refused && (servers.is_gmail() || app_password.is_some()))
                {
                    fill(sheet, &servers, cx);
                    sheet.manual = true;
                }
                sheet.error = Some(Problem {
                    text: why,
                    app_password,
                    fix,
                });
                if ask_username {
                    sheet.type_username(&mut self.pending_focus, cx);
                } else if refused {
                    sheet.retype_password(&mut self.pending_focus, cx);
                }
                cx.notify();
            }
            Checked::Works(servers, password) => {
                let for_account = sheet.for_account.clone();
                let credential = Credential::Password(password);
                if let Err(error) =
                    self.keep_imap_account(for_account, email, credential, servers, true, cx)
                    && let Some(sheet) = &mut self.account_sheet
                {
                    sheet.error = Some(error.into());
                    cx.notify();
                }
            }
        }
    }

    /// Continue with Microsoft: signs in in the browser (to the address typed, if any),
    /// checks that the mailbox lets Nimbra in over IMAP, and keeps the account. The sheet
    /// stays open, saying what it waits for; closing it drops the sign-in.
    pub(super) fn continue_with_microsoft(&mut self, cx: &mut Context<Self>) {
        let Some(config) = self.microsoft.clone() else {
            return;
        };
        let Some(sheet) = &mut self.account_sheet else {
            return;
        };
        if config.is_placeholder() {
            sheet.error = Some(t!("accounts-microsoft-off").into());
            cx.notify();
            return;
        }
        let typed = sheet.email.read(cx).text().trim().to_string();
        let hint = mail::is_address(&typed).then_some(typed);
        let (pending, url) = match crate::microsoft::SignIn::start(&config, hint.as_deref()) {
            Ok(started) => started,
            Err(error) => {
                sheet.error = Some(error_text(&error).into());
                cx.notify();
                return;
            }
        };
        cx.open_url(&url);
        sheet.busy = true;
        sheet.microsoft = true;
        sheet.error = None;
        sheet.attempt = next_attempt();
        let attempt = sheet.attempt;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move {
                    let (email, tokens) = pending.finish(&config)?;
                    let tokens = Arc::new(tokens);
                    let servers = crate::microsoft::servers(&email);
                    crate::imap_mail::check_login(&servers, Credential::Microsoft(tokens.clone()))
                        .map_err(|error| {
                            if error.is::<mail::Offline>() {
                                anyhow::anyhow!(t!("accounts-microsoft-unreachable").to_string())
                            } else {
                                error
                            }
                        })?;
                    anyhow::Ok((email, tokens, servers))
                })
                .await;
            this.update(cx, |this, cx| {
                // Closed, or started again, meanwhile: nothing is kept.
                let Some(sheet) = this.account_sheet.as_mut().filter(|s| s.attempt == attempt)
                else {
                    return;
                };
                sheet.busy = false;
                sheet.microsoft = false;
                let kept = match outcome {
                    Ok((email, tokens, servers)) => {
                        let for_account = sheet.for_account.clone();
                        let credential = Credential::Microsoft(tokens);
                        this.keep_imap_account(for_account, email, credential, servers, true, cx)
                    }
                    Err(error) => Err(error_text(&error).into()),
                };
                if let Err(error) = kept
                    && let Some(sheet) = &mut this.account_sheet
                {
                    sheet.error = Some(error.into());
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Keeps an account whose servers took its password or Microsoft sign-in: that in the
    /// keychain (off the main thread, as macOS may ask about it; the sheet says it is busy
    /// meanwhile), the servers in the settings, and the account shown. Why not, if it is
    /// not: at once, or where it was asked from once the keychain has answered.
    pub(super) fn keep_imap_account(
        &mut self,
        for_account: Option<String>,
        email: String,
        credential: Credential,
        servers: Servers,
        from_sheet: bool,
        cx: &mut Context<Self>,
    ) -> Result<(), SharedString> {
        if for_account.is_none()
            && let Some(why) = already_here(&self.settings.accounts, &email)
        {
            return Err(why);
        }
        let new = for_account.is_none();
        let id = match for_account {
            Some(id) => id,
            None => mail::new_account_id().map_err(|error| error_text(&error))?,
        };
        let asked_in = self
            .account_sheet
            .as_mut()
            .filter(|_| from_sheet)
            .map(|sheet| {
                sheet.busy = true;
                sheet.error = None;
                sheet.attempt = next_attempt();
                sheet.attempt
            });
        let generation = self.account_gen;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let key = id.clone();
            let saved = cx
                .background_executor()
                .spawn(async move { save_credential(&key, credential) })
                .await;
            this.update(cx, |this, cx| {
                // Closed or started again (the sheet), or another account shown meanwhile:
                // nothing is kept.
                let wanted = match asked_in {
                    Some(attempt) => this
                        .account_sheet
                        .as_ref()
                        .is_some_and(|sheet| sheet.attempt == attempt),
                    None => this.account_gen == generation,
                };
                if !wanted {
                    if new && saved.is_ok() {
                        std::thread::spawn(move || {
                            crate::servers::forget_password(&id);
                            crate::microsoft::forget_refresh_token(&id);
                        });
                    }
                    return;
                }
                match saved {
                    Ok((credential, oauth)) => {
                        this.imap_account_kept(id, email, credential, oauth, servers, cx)
                    }
                    Err(error) => {
                        match &mut this.account_sheet {
                            Some(sheet) if asked_in.is_some() => {
                                sheet.busy = false;
                                sheet.error = Some(error.into());
                            }
                            _ => {
                                this.status = Status::SignedOut;
                                this.notice = Some(error);
                            }
                        }
                        cx.notify();
                    }
                }
            })
            .ok();
        })
        .detach();
        Ok(())
    }

    fn imap_account_kept(
        &mut self,
        id: String,
        email: String,
        credential: Credential,
        oauth: Option<String>,
        servers: Servers,
        cx: &mut Context<Self>,
    ) {
        match self.settings.accounts.iter_mut().find(|a| a.id == id) {
            Some(entry) => {
                entry.email = email.clone();
                entry.servers = Some(servers.clone());
                entry.oauth = oauth;
            }
            None => {
                self.settings.accounts.push(crate::settings::AccountRef {
                    nickname: String::new(),
                    color: None,
                    id: id.clone(),
                    email: email.clone(),
                    name: String::new(),
                    servers: Some(servers.clone()),
                    oauth,
                    aliases: Vec::new(),
                    jmap: None,
                    ews: None,
                    own: Default::default(),
                });
                self.start_first_sync(&id, cx);
            }
        }
        self.settings.active = id.clone();
        self.save_settings(cx);
        self.close_account_sheet(cx);
        // A connection to it from before (the old password or sign-in) goes.
        self.others.remove(&id);
        if self.account_id != id
            || self.connection.is_none()
            || matches!(self.status, Status::SignedOut | Status::SigningIn)
        {
            self.reset_account(id.clone(), cx);
            self.connection = Some(crate::contacts::wrap(
                crate::imap_mail::Client::new(id, email.clone(), servers, credential),
                &email,
            ));
            self.status = Status::Loading;
            self.open_store(cx);
        }
        cx.notify();
    }

    /// What checking a JMAP sign-in came to: the account kept (its token in the keychain
    /// first), or why not, shown in the form.
    fn jmap_checked(
        &mut self,
        attempt: u64,
        email: String,
        outcome: JmapChecked,
        cx: &mut Context<Self>,
    ) {
        let Some(sheet) = self.account_sheet.as_mut().filter(|s| s.attempt == attempt) else {
            return;
        };
        sheet.busy = false;
        match outcome {
            JmapChecked::Works(server, token) => {
                let for_account = sheet.for_account.clone();
                if sheet.conversion.is_some() {
                    self.convert_imap(attempt, email, server, token, cx);
                    return;
                }
                if let Err(error) = self.keep_jmap_account(for_account, email, server, token, cx)
                    && let Some(sheet) = &mut self.account_sheet
                {
                    sheet.error = Some(error.into());
                }
            }
            JmapChecked::NotFound => {
                sheet.error = Some(t!("accounts-no-jmap").into());
            }
            JmapChecked::Failed(why) => {
                sheet.error = Some(why.into());
                sheet.retype_password(&mut self.pending_focus, cx);
            }
        }
        cx.notify();
    }

    /// Keeps a JMAP account whose token was taken: the token in the keychain (off the main
    /// thread, as macOS may ask about it; the sheet says it is busy meanwhile), the session
    /// in the settings, and the account shown. Why not, if it is not.
    fn keep_jmap_account(
        &mut self,
        for_account: Option<String>,
        email: String,
        server: crate::jmap::Server,
        token: String,
        cx: &mut Context<Self>,
    ) -> Result<(), SharedString> {
        if for_account.is_none()
            && let Some(why) = already_here(&self.settings.accounts, &email)
        {
            return Err(why);
        }
        let new = for_account.is_none();
        let id = match for_account {
            Some(id) => id,
            None => mail::new_account_id().map_err(|error| error_text(&error))?,
        };
        let Some(sheet) = &mut self.account_sheet else {
            return Ok(());
        };
        sheet.busy = true;
        sheet.error = None;
        sheet.attempt = next_attempt();
        let attempt = sheet.attempt;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let key = id.clone();
            let saved = cx
                .background_executor()
                .spawn(async move {
                    crate::jmap::store_token(&key, &token)
                        .map(|()| token)
                        .map_err(|error| SharedString::from(format!("{error:#}")))
                })
                .await;
            this.update(cx, |this, cx| {
                // Closed or started again meanwhile: nothing is kept.
                if !this
                    .account_sheet
                    .as_ref()
                    .is_some_and(|sheet| sheet.attempt == attempt)
                {
                    if new && saved.is_ok() {
                        std::thread::spawn(move || crate::jmap::forget_token(&id));
                    }
                    return;
                }
                match saved {
                    Ok(token) => this.jmap_account_kept(id, email, server, token, cx),
                    Err(error) => {
                        if let Some(sheet) = &mut this.account_sheet {
                            sheet.busy = false;
                            sheet.error = Some(error.into());
                        }
                        cx.notify();
                    }
                }
            })
            .ok();
        })
        .detach();
        Ok(())
    }

    fn jmap_account_kept(
        &mut self,
        id: String,
        email: String,
        server: crate::jmap::Server,
        token: String,
        cx: &mut Context<Self>,
    ) {
        let account = match self.settings.accounts.iter_mut().find(|a| a.id == id) {
            Some(entry) => {
                entry.email = email;
                entry.jmap = Some(server);
                entry.clone()
            }
            None => {
                let account = AccountRef {
                    nickname: String::new(),
                    color: None,
                    id: id.clone(),
                    email,
                    name: String::new(),
                    servers: None,
                    oauth: None,
                    aliases: Vec::new(),
                    jmap: Some(server),
                    ews: None,
                    own: Default::default(),
                };
                self.settings.accounts.push(account.clone());
                self.start_first_sync(&id, cx);
                account
            }
        };
        self.settings.active = id.clone();
        self.save_settings(cx);
        self.close_account_sheet(cx);
        // A connection with the old token (refused, or about to be) goes, shown or not.
        self.others.remove(&id);
        self.reset_account(id, cx);
        self.connection = nimbra_core::accounts::jmap_connection(&account, Some(token));
        self.status = Status::Loading;
        self.open_store(cx);
        cx.notify();
    }

    fn ews_checked(
        &mut self,
        attempt: u64,
        email: String,
        server: nimbra_core::ews::Server,
        password: String,
        result: anyhow::Result<()>,
        cx: &mut Context<Self>,
    ) {
        let Some(sheet) = self.account_sheet.as_mut().filter(|s| s.attempt == attempt) else {
            return;
        };
        if let Err(error) = result {
            sheet.busy = false;
            sheet.error = Some(error_text(&error).into());
            sheet.retype_password(&mut self.pending_focus, cx);
            cx.notify();
            return;
        }
        let id = match sheet.for_account.clone() {
            Some(id) => id,
            None => match mail::new_account_id() {
                Ok(id) => id,
                Err(error) => {
                    sheet.busy = false;
                    sheet.error = Some(error_text(&error).into());
                    cx.notify();
                    return;
                }
            },
        };
        let save_id = id.clone();
        let save_password = password.clone();
        cx.spawn(async move |this, cx| {
            let saved = cx
                .background_executor()
                .spawn(async move { nimbra_core::ews::save_password(&save_id, &save_password) })
                .await;
            this.update(cx, |this, cx| match saved {
                Ok(()) => this.ews_account_kept(id, email, server, password, cx),
                Err(error) => {
                    if let Some(sheet) = this
                        .account_sheet
                        .as_mut()
                        .filter(|s| s.attempt == attempt)
                    {
                        sheet.busy = false;
                        sheet.error = Some(error_text(&error).into());
                    }
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    fn ews_account_kept(
        &mut self,
        id: String,
        email: String,
        server: nimbra_core::ews::Server,
        password: String,
        cx: &mut Context<Self>,
    ) {
        let account = match self.settings.accounts.iter_mut().find(|a| a.id == id) {
            Some(entry) => {
                entry.email = email;
                entry.ews = Some(server);
                entry.clone()
            }
            None => {
                let account = AccountRef {
                    nickname: String::new(),
                    color: None,
                    id: id.clone(),
                    email,
                    name: String::new(),
                    servers: None,
                    oauth: None,
                    aliases: Vec::new(),
                    jmap: None,
                    ews: Some(server),
                    own: Default::default(),
                };
                self.settings.accounts.push(account.clone());
                self.start_first_sync(&id, cx);
                account
            }
        };
        self.settings.active = id.clone();
        self.save_settings(cx);
        self.close_account_sheet(cx);
        self.others.remove(&id);
        self.reset_account(id, cx);
        self.connection = nimbra_core::accounts::ews_connection(&account, Some(password));
        self.status = Status::Loading;
        self.open_store(cx);
        cx.notify();
    }

    /// The sheet over the main window. A new account starts at the cards under a welcome
    /// in Welcome's voice (the fan of providers over its glow, the serif title); another
    /// address shows the form, with Back. Signing in again shows only the form.
    pub(super) fn account_sheet_view(&self, t: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(sheet) = self
            .account_sheet
            .as_ref()
            .filter(|_| self.account_sheet_over_main())
        else {
            return div().into_any_element();
        };
        let asking_again = sheet.for_account.is_some();
        let body = if sheet.choosing {
            let title = if self.settings.accounts.is_empty() {
                t!("accounts-add-inbox")
            } else {
                t!("accounts-add-another-inbox")
            };
            div()
                .flex()
                .flex_col()
                .gap(dp(24.))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap(dp(12.))
                        .pt(dp(10.))
                        .child(div().pb(dp(12.)).child(provider_fan(t)))
                        .child(serif(&title, 32., t.text))
                        .child(
                            div()
                                .max_w(dp(330.))
                                .text_center()
                                .text_size(dp(13.5))
                                .line_height(dp(19.))
                                .text_color(t.text2)
                                .child(t!("app-welcome-private")),
                        ),
                )
                .child(self.account_choice_cards(t, t.hover, cx))
                .child(
                    div()
                        .flex()
                        .justify_center()
                        .items_center()
                        .gap(dp(6.))
                        .child(icon("lock", 12., t.text3))
                        .child(meta(t!("accounts-private"), t.text3)),
                )
        } else {
            div()
                .flex()
                .flex_col()
                .gap(dp(14.))
                .child(serif(
                    &match () {
                        _ if asking_again => t!("app-status-sign-in-again"),
                        _ if sheet.gmail => "Gmail".into(),
                        _ if sheet.ews => "Exchange (EWS)".into(),
                        _ if sheet.jmap && sheet.fastmail => "Fastmail".into(),
                        _ if sheet.jmap => "JMAP".into(),
                        _ => t!("accounts-another-address"),
                    },
                    28.,
                    t.text,
                ))
                // Signing in again to a JMAP account still says where a new token is made.
                .when(!asking_again || sheet.jmap, |d| {
                    d.child(self.account_form_lede(t, cx))
                })
                .child(self.account_fields(t, cx))
                .children(self.google_sign_in_link(t, cx))
                .children(self.sign_in_switch_link(t, cx))
        };
        div()
            .id("account-scrim")
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(t.scrim)
            .occlude()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.close_account_sheet(cx)),
            )
            .child(
                div()
                    .id("account-sheet")
                    .relative()
                    .w(dp(480.))
                    .p(dp(if sheet.choosing { 28. } else { 22. }))
                    .rounded(dp(20.))
                    .bg(t.raised)
                    .border_1()
                    .border_color(t.border_strong)
                    .shadow(vec![shadow(
                        c(0x000000, if t.dark { 0.6 } else { 0.2 }),
                        30.,
                        80.,
                        -10.,
                    )])
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(body)
                    .when(sheet.choosing, |d| {
                        d.child(
                            icon_button(t, "x")
                                .id("account-close")
                                .absolute()
                                .top(dp(12.))
                                .right(dp(12.))
                                .press(t)
                                .tooltip(tip(t.dark, t!("accounts-close"), "esc"))
                                .on_click(
                                    cx.listener(|this, _, _, cx| this.close_account_sheet(cx)),
                                ),
                        )
                    }),
            )
            .into_any_element()
    }

    /// The same steps as Settings shows them, in its own cards: the providers, then the
    /// form for another address.
    pub(super) fn account_settings_page(
        &self,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let Some(sheet) = &self.account_sheet else {
            return Vec::new();
        };
        if sheet.choosing {
            // Settings' page title says what it is, and its back link leaves it.
            let private = div()
                .flex()
                .items_center()
                .gap(dp(6.))
                .pl(dp(4.))
                .child(icon("lock", 12., t.text3))
                .child(meta(t!("accounts-private"), t.text3));
            return vec![
                self.account_choice_cards(t, t.raised, cx)
                    .into_any_element(),
                private.into_any_element(),
            ];
        }
        vec![
            div()
                .flex()
                .flex_col()
                .gap(dp(14.))
                .p(dp(16.))
                .rounded(dp(14.))
                .bg(t.raised)
                .border_1()
                .border_color(t.border)
                .child(self.account_form_lede(t, cx))
                .child(self.account_fields(t, cx))
                .children(self.google_sign_in_link(t, cx))
                .children(self.sign_in_switch_link(t, cx))
                .into_any_element(),
        ]
    }

    /// The Settings page the form is on, while it is there: the back link's label (the
    /// page it goes back to) and the page's title.
    pub(super) fn account_settings_title(&self) -> Option<(SharedString, SharedString)> {
        let sheet = self.account_sheet.as_ref().filter(|s| s.in_settings)?;
        let (accounts, add) = (t!("accounts-accounts"), t!("accounts-add-account"));
        Some(match () {
            _ if sheet.conversion.is_some() => (accounts, t!("accounts-convert-jmap")),
            _ if sheet.for_account.is_some() => (accounts, t!("app-status-sign-in-again")),
            _ if sheet.choosing => (accounts, add),
            _ if sheet.gmail => (add, "Gmail".into()),
            _ if sheet.jmap && sheet.fastmail => (add, "Fastmail".into()),
            _ if sheet.jmap => (add, "JMAP".into()),
            _ => (add, t!("accounts-another-address")),
        })
    }

    /// Back from the Settings page the form is on (its back link, or Escape): from a form
    /// to the providers, and from the providers out to the accounts.
    pub(super) fn account_settings_back(&mut self, cx: &mut Context<Self>) {
        match &self.account_sheet {
            // Signing in again started at the accounts: back there.
            Some(sheet) if sheet.in_settings && sheet.for_account.is_some() => {
                self.close_account_sheet(cx)
            }
            Some(sheet) if sheet.in_settings && !sheet.choosing => self.back_to_account_choices(cx),
            Some(sheet) if sheet.in_settings => self.close_account_sheet(cx),
            _ => {}
        }
    }

    /// Email, password, the servers when they are shown, what is happening, and the
    /// buttons: the same wherever the form is.
    fn account_fields(&self, t: &Theme, cx: &mut Context<Self>) -> Div {
        let Some(sheet) = &self.account_sheet else {
            return div();
        };
        let asking_again = sheet.for_account.is_some();
        // Every box in the form is this tall: fields and the security switch line up.
        const BOX_H: f32 = 40.;
        const SWITCH_W: f32 = 176.;
        let field = |label: &str, input: &Entity<TextInput>| {
            div()
                .flex()
                .flex_col()
                .gap(dp(6.))
                .child(meta(label.to_string(), t.text3))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .h(dp(BOX_H))
                        .px(dp(12.))
                        .rounded(dp(10.))
                        .bg(t.hover)
                        .border_1()
                        .border_color(t.border)
                        .text_size(dp(14.))
                        .child(div().w_full().child(input.clone())),
                )
        };
        // How the connection is secured: the list's All / Unread switch, with its sliding
        // highlight.
        let slid = sheet.slid;
        let security = |id: &'static str, value: Security, imap: bool, cx: &mut Context<Self>| {
            // The switch's border and padding, two options and the 2 between them.
            let option_w = (SWITCH_W - 2. - 6. - 2.) / 2.;
            let option =
                |index: usize, choice: Security, label: &'static str, cx: &mut Context<Self>| {
                    div()
                        .id((id, index))
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_center()
                        .w(dp(option_w))
                        .h_full()
                        .rounded(dp(7.))
                        .text_size(dp(13.))
                        .font_weight(FontWeight::MEDIUM)
                        .cursor_pointer()
                        .text_color(if value == choice { t.text } else { t.text3 })
                        .child(label)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let Some(sheet) = &mut this.account_sheet else {
                                return;
                            };
                            let which = usize::from(!imap);
                            let (slot, port, defaults) = if imap {
                                (&mut sheet.imap_security, &sheet.imap_port, ("993", "143"))
                            } else {
                                (&mut sheet.smtp_security, &sheet.smtp_port, ("465", "587"))
                            };
                            if *slot == choice {
                                return;
                            }
                            *slot = choice;
                            sheet.slid[which] =
                                (Some(std::time::Instant::now()), sheet.slid[which].1 + 1);
                            // The usual port follows, unless one of the others was typed.
                            let typed = port.read(cx).text();
                            if typed.is_empty() || typed == defaults.0 || typed == defaults.1 {
                                let next = if choice == Security::Tls {
                                    defaults.0
                                } else {
                                    defaults.1
                                };
                                port.update(cx, |input, cx| {
                                    input.set(next.to_string(), usize::MAX, cx)
                                });
                            }
                            cx.notify();
                        }))
                };
            // The highlight: under the option chosen, sliding there right after a change.
            let x = |security: Security| {
                if security == Security::Tls {
                    0.
                } else {
                    option_w + 2.
                }
            };
            let other = if value == Security::Tls {
                Security::StartTls
            } else {
                Security::Tls
            };
            let (to, from) = (x(value), x(other));
            let (changed, generation) = slid[usize::from(!imap)];
            let sliding = !crate::system::reduces_motion()
                && changed.is_some_and(|at| at.elapsed() < Duration::from_millis(260));
            let pill = div()
                .absolute()
                .top(dp(3.))
                .w(dp(option_w))
                .h(dp(BOX_H - 2. - 6.))
                .rounded(dp(7.))
                .bg(t.raised)
                .border_1()
                .border_color(t.border)
                .shadow(vec![shadow(
                    c(0x000000, if t.dark { 0.25 } else { 0.08 }),
                    1.,
                    3.,
                    0.,
                )]);
            let pill = if sliding {
                pill.with_animation(
                    (id, generation as usize),
                    Animation::new(Duration::from_millis(260)).with_easing(ease_out_quint()),
                    move |d, delta| d.left(dp(3. + from + (to - from) * delta)),
                )
                .into_any_element()
            } else {
                pill.left(dp(3. + to)).into_any_element()
            };
            div()
                .flex()
                .flex_col()
                .gap(dp(6.))
                .child(meta(t!("accounts-security"), t.text3))
                .child(
                    div()
                        .relative()
                        .flex()
                        .gap(dp(2.))
                        .w(dp(SWITCH_W))
                        .h(dp(BOX_H))
                        .p(dp(3.))
                        .rounded(dp(10.))
                        .bg(t.hover)
                        .border_1()
                        .border_color(t.border)
                        .child(pill)
                        .child(option(0, Security::Tls, "SSL/TLS", cx))
                        .child(option(1, Security::StartTls, "STARTTLS", cx)),
                )
        };
        let server_row = |label: &str,
                          host: &Entity<TextInput>,
                          port: &Entity<TextInput>,
                          secured: AnyElement| {
            div()
                .flex()
                .gap(dp(8.))
                .child(div().flex_1().min_w(dp(0.)).child(field(label, host)))
                .child(
                    div()
                        .w(dp(76.))
                        .flex_none()
                        .child(field(&t!("accounts-port"), port)),
                )
                .child(div().w(dp(SWITCH_W)).flex_none().child(secured))
        };
        div()
            .flex()
            .flex_col()
            .gap(dp(14.))
            .when(sheet.conversion.is_none(), |d| {
                d.child(field(&t!("accounts-email"), &sheet.email))
            })
            .child(field(
                &match () {
                    _ if sheet.gmail => t!("accounts-app-password"),
                    _ if sheet.jmap && sheet.fastmail => t!("accounts-api-token"),
                    _ => t!("accounts-password"),
                },
                &sheet.password,
            ))
            .when(sheet.ews, |d| {
                d.child(field("Сервер Exchange", &sheet.imap_host))
                    .child(field("Домен\\Логин (или Email)", &sheet.username))
            })
            .when(sheet.manual, |d| {
                d.child(field(&t!("accounts-user-name"), &sheet.username))
                    .child(server_row(
                        &t!("accounts-incoming"),
                        &sheet.imap_host,
                        &sheet.imap_port,
                        security("imap-security", sheet.imap_security, true, cx).into_any_element(),
                    ))
                    .child(server_row(
                        &t!("accounts-outgoing"),
                        &sheet.smtp_host,
                        &sheet.smtp_port,
                        security("smtp-security", sheet.smtp_security, false, cx)
                            .into_any_element(),
                    ))
            })
            .children(match &sheet.error {
                None if sheet.conversion.is_some() => None,
                Some(error) => match &error.fix {
                    // A choice, not a failure: amber, with its button.
                    Some(fix) => warning_callout(
                        t,
                        &error.text,
                        Some(fix_button(t, fix.label(), &sheet.how, cx)),
                    ),
                    None => error_callout(
                        t,
                        &error.text,
                        error
                            .app_password
                            // The Gmail form has its callout under its title already.
                            .filter(|_| !sheet.gmail)
                            .map(|provider| {
                                let (label, url) = app_password_action(provider);
                                link_button(t, "account-app-password", label, url, &sheet.how, cx)
                            }),
                    ),
                }
                .into(),
                None => meta(
                    match () {
                        _ if sheet.microsoft => t!("accounts-finish-microsoft"),
                        _ if sheet.busy && sheet.jmap && sheet.fastmail => {
                            t!("accounts-checking-token")
                        }
                        _ if sheet.busy && sheet.jmap => t!("accounts-checking-jmap-password"),
                        _ if sheet.busy => t!("accounts-checking-password"),
                        _ if sheet.jmap && sheet.fastmail => t!("accounts-kept-token"),
                        _ if sheet.jmap => t!("accounts-kept-jmap"),
                        _ => t!("accounts-kept-password"),
                    },
                    t.text3,
                )
                // One line whichever shows, so the form does not move as it changes.
                .truncate()
                .into_any_element()
                .into(),
            })
            .child(
                // Back (or Cancel) on the left, framed; Help and Add on the right.
                crate::ui::dialog_buttons(
                    // In Settings, the page's back link goes back instead.
                    (asking_again || !sheet.in_settings).then(|| {
                        if asking_again {
                            button(t, ButtonKind::Secondary, &t!("app-cancel"), None)
                                .id("account-cancel")
                                .press_soft()
                                .on_click(
                                    cx.listener(|this, _, _, cx| this.close_account_sheet(cx)),
                                )
                        } else {
                            button(t, ButtonKind::Secondary, &t!("accounts-back"), None)
                                .id("account-back")
                                .press_soft()
                                .on_click(
                                    cx.listener(|this, _, _, cx| this.back_to_account_choices(cx)),
                                )
                        }
                        .into_any_element()
                    }),
                    [
                        // Next to Add, help with app passwords: on the section for the
                        // address's provider, when it is one the page covers.
                        (!sheet.microsoft && sheet.conversion.is_none()).then(|| {
                            let url = help_for(
                                &sheet.email.read(cx).text(),
                                sheet.jmap && sheet.fastmail,
                            );
                            button(t, ButtonKind::Ghost, &t!("accounts-help"), None)
                                .id("account-help")
                                .press_soft()
                                .on_click(move |_, _, cx| cx.open_url(&url))
                                .into_any_element()
                        }),
                        Some(if sheet.busy {
                            // Dimmed, with no hover or press, until the check is done.
                            button(t, ButtonKind::Primary, &t!("accounts-checking"), Some("↵"))
                                .id("account-continue")
                                .opacity(0.5)
                                .cursor_default()
                                .into_any_element()
                        } else {
                            crate::ui::glow(
                                button(
                                    t,
                                    ButtonKind::Primary,
                                    &if sheet.conversion.is_some() {
                                        t!("accounts-convert-jmap")
                                    } else if asking_again {
                                        t!("app-status-sign-in")
                                    } else {
                                        t!("accounts-add")
                                    },
                                    Some("↵"),
                                )
                                .id("account-continue")
                                .press_soft()
                                .on_click(
                                    cx.listener(|this, _, _, cx| this.account_sheet_continue(cx)),
                                ),
                                "account-continue",
                                true,
                            )
                            .into_any_element()
                        }),
                    ]
                    .into_iter()
                    .flatten(),
                ),
            )
    }
}

/// What finding the servers and checking the password came to.
enum Checked {
    /// A Google address with no password typed: signed in with Google instead.
    Google,
    /// An address with JMAP (Fastmail's, or its domain's `.well-known/jmap`) and no
    /// password typed: it signs in with an API token instead.
    Jmap { fastmail: bool },
    /// A provider that only takes its own sign-in (Microsoft).
    OAuth(&'static str),
    /// Servers found, but no password was typed to check them with.
    NoPassword,
    /// Nothing found: these guesses (imap. and smtp. of the domain) to start from.
    Unknown(Servers),
    /// These servers did not take it (`refused`: the password), and why: with whose app
    /// password it wants instead, when that is why.
    Failed {
        servers: Servers,
        why: SharedString,
        refused: bool,
        app_password: Option<AppPasswordProvider>,
        /// iCloud refused a custom domain's address as the user name: it wants the
        /// account's iCloud address there (`icloud_wants_its_address`).
        ask_username: bool,
        /// A certificate the user can still decide on, and what to do (its button).
        fix: Option<CertificateFix>,
    },
    /// Both servers took it: the password as it is kept.
    Works(Servers, String),
}

/// Runs off the main thread: discovery (unless the servers were typed), then a sign-in to
/// each server.
/// A Google address with no password typed: Google's sign-in in the browser (`Ok`), or
/// the password asked for. While that sign-in is closed to new accounts (`open`), it is
/// Google's app password, with the button to make one.
fn google_without_password(open: bool, set_up: bool) -> Result<(), Problem> {
    match (open, set_up) {
        (true, true) => Ok(()),
        (false, _) => Err(Problem {
            text: t!("accounts-google-app-password-only"),
            app_password: Some(AppPasswordProvider::Google),
            fix: None,
        }),
        (true, false) => Err(t!("accounts-type-password").into()),
    }
}

fn find_and_check(email: &str, typed_password: &str, typed: Option<Servers>) -> Checked {
    // An address with JMAP goes on over it: Fastmail's with an API token when no password
    // is typed (one typed goes on over IMAP: a Fastmail app password, say), any other with
    // the password. Never for servers typed in.
    let jmap = |typed_password: &str| {
        let none_typed = typed_password.trim().is_empty();
        crate::jmap::discover(email)
            .ok()
            .flatten()
            .filter(|found| none_typed || !found.fastmail)
            .map(|found| Checked::Jmap {
                fastmail: found.fastmail,
            })
    };
    let servers = match typed {
        Some(servers) => servers,
        None => match crate::discover::discover(email) {
            Ok(Found::Servers(servers)) => {
                if let Some(jmap) = jmap(typed_password) {
                    return jmap;
                }
                servers
            }
            Ok(Found::Google(_)) if typed_password.is_empty() => return Checked::Google,
            Ok(Found::Google(servers)) => servers,
            Ok(Found::NeedsOAuth { provider }) => return Checked::OAuth(provider),
            Ok(Found::Unknown) | Err(_) => {
                return jmap(typed_password).unwrap_or_else(|| Checked::Unknown(guess(email)));
            }
        },
    };
    let password = servers.normalize_password(typed_password);
    if password.is_empty() {
        return Checked::NoPassword;
    }
    // For the debug log: whose servers, never their names (a domain can be the user's own).
    let whose = if servers.is_gmail() {
        "Gmail's"
    } else {
        "the account's"
    };
    let credential = Credential::Password(password.clone());
    let secret = Secret::Password(password.clone());
    // Both servers at once: each sign-in is a few round trips, a second or more each on
    // a slow link, and neither waits on the other.
    let started = std::time::Instant::now();
    let (incoming, outgoing) = std::thread::scope(|scope| {
        let outgoing = scope.spawn(|| {
            let result = crate::smtp::check_login(&servers.smtp, &servers.username, &secret);
            (result, started.elapsed())
        });
        let incoming = crate::imap_mail::check_login(&servers, credential);
        let incoming = (incoming, started.elapsed());
        let outgoing = outgoing.join().unwrap_or_else(|_| {
            (
                Err(anyhow::anyhow!("checking the outgoing server failed")),
                started.elapsed(),
            )
        });
        (incoming, outgoing)
    });
    let (incoming, took) = incoming;
    if let Err(error) = incoming {
        eprintln!(
            "nimbra: adding an account: {whose} incoming server (IMAP, port {}) refused or \
             failed after {} ms: {error:#}",
            servers.imap.port,
            took.as_millis()
        );
        return failed(email, servers, &error, "incoming");
    }
    eprintln!(
        "nimbra: adding an account: signed in to {whose} incoming server (IMAP, port {}) in \
         {} ms",
        servers.imap.port,
        took.as_millis()
    );
    let (outgoing, took) = outgoing;
    if let Err(error) = outgoing {
        eprintln!(
            "nimbra: adding an account: {whose} outgoing server (SMTP, port {}) refused or \
             failed after {} ms: {error:#}",
            servers.smtp.port,
            took.as_millis()
        );
        return failed(email, servers, &error, "outgoing");
    }
    eprintln!(
        "nimbra: adding an account: signed in to {whose} outgoing server (SMTP, port {}) in \
         {} ms",
        servers.smtp.port,
        took.as_millis()
    );
    Checked::Works(servers, password)
}

/// What checking a JMAP sign-in came to.
enum JmapChecked {
    /// The token opens the account: where it is, and the token as it is kept.
    Works(crate::jmap::Server, String),
    /// The address has no JMAP that can be found.
    NotFound,
    /// The token was refused, or the server could not be reached: why, to show.
    Failed(SharedString),
}

/// Runs off the main thread: finds the address's JMAP session (unless signing in again
/// to one, `session`, with the login it had), then checks that the secret opens it, can
/// send, and sends as the address: Fastmail's API token (`jmap::check_login`), or for any
/// other server the password or an API key (`jmap::check_password_or_token`; a login of
/// its own, `jmap::check_password_login`). Network.
fn check_jmap(
    email: &str,
    session: Option<(String, Option<String>)>,
    fastmail: bool,
    secret: &str,
) -> JmapChecked {
    // Refused as typed before anything is asked.
    let secret = if fastmail {
        crate::jmap::clean_token(secret)
    } else {
        crate::jmap::clean_password(secret)
    };
    let secret = match secret {
        Ok(secret) => secret,
        Err(error) => return JmapChecked::Failed(error_text(&error).into()),
    };
    let (session, login) = match session {
        Some(kept) => kept,
        None => match crate::jmap::discover(email) {
            Ok(Some(found)) => (found.session_url, None),
            Ok(None) => return JmapChecked::NotFound,
            Err(error) => return JmapChecked::Failed(explain_jmap(&error)),
        },
    };
    let checked = if fastmail {
        crate::jmap::check_login(email, &session, &secret)
    } else {
        match login.filter(|login| !login.eq_ignore_ascii_case(email.trim())) {
            Some(login) => crate::jmap::check_password_login(email, &session, &login, &secret),
            None => crate::jmap::check_password_or_token(email, &session, &secret),
        }
    };
    match checked {
        Ok(server) => JmapChecked::Works(server, secret),
        Err(error) => JmapChecked::Failed(explain_jmap(&error)),
    }
}

/// A readable reason a JMAP sign-in failed: the server's refusal as it is (it says what
/// to do), or that it could not be reached.
fn explain_jmap(error: &anyhow::Error) -> SharedString {
    if error.is::<crate::jmap::Refused>() {
        error_text(error).into()
    } else if error.is::<mail::Offline>() {
        t!("accounts-server-unreachable")
    } else {
        error_text(error).into()
    }
}

fn failed(email: &str, servers: Servers, error: &anyhow::Error, which: &str) -> Checked {
    let app_password = app_password(error);
    let ask_username = icloud_wants_its_address(email, &servers, app_password);
    let fix = certificate_fix(&servers, error, which);
    Checked::Failed {
        why: match &fix {
            _ if ask_username => icloud_custom_domain(),
            Some(fix) => fix.explain(which),
            None => explain(error, which, servers.is_gmail()),
        },
        refused: refused(error),
        app_password,
        ask_username,
        fix,
        servers,
    }
}

/// What the user can do about a certificate a server showed (`tls::CertificateProblem`),
/// offered as a button under why it failed.
#[derive(Clone, Debug, PartialEq)]
enum CertificateFix {
    /// Reach the server by `host`, a name its certificate is for. Nothing is sent to it
    /// before the user picks it: then it is signed in to, its certificate checked again.
    UseHost { incoming: bool, host: String },
    /// Trust the certificate of a program on this computer (Proton Mail Bridge, say), by
    /// its SHA-256 fingerprint.
    Trust {
        incoming: bool,
        host: String,
        fingerprint: String,
    },
}

impl CertificateFix {
    /// Why it failed, saying what the button does.
    fn explain(&self, which: &str) -> SharedString {
        match self {
            CertificateFix::UseHost { host, .. } => t!(
                "accounts-certificate-other-name",
                which = which,
                name = host.clone()
            ),
            CertificateFix::Trust {
                host, fingerprint, ..
            } => t!(
                "accounts-certificate-local",
                which = which,
                host = host.clone(),
                fingerprint = grouped(fingerprint)
            ),
        }
    }

    /// The button's words.
    fn label(&self) -> SharedString {
        match self {
            CertificateFix::UseHost { host, .. } => {
                t!("accounts-certificate-use-host", name = host.clone())
            }
            CertificateFix::Trust { .. } => t!("accounts-certificate-trust"),
        }
    }
}

/// A fingerprint as certificate viewers show it: uppercase pairs with colons between.
fn grouped(fingerprint: &str) -> String {
    fingerprint
        .as_bytes()
        .chunks(2)
        .map(|pair| String::from_utf8_lossy(pair).to_ascii_uppercase())
        .collect::<Vec<_>>()
        .join(":")
}

/// The fix to offer for a certificate `which` server ("incoming" or "outgoing") showed, if
/// there is one. For one that is for other names, the first of those names whose server
/// can be reached with its certificate checked, as the server is (TLS from the start), or
/// whose name is found (STARTTLS, which needs the protocol to reach). No password goes
/// there before the user picks it. Network.
fn certificate_fix(
    servers: &Servers,
    error: &anyhow::Error,
    which: &str,
) -> Option<CertificateFix> {
    use std::net::ToSocketAddrs as _;
    let incoming = which == "incoming";
    let server = if incoming {
        &servers.imap
    } else {
        &servers.smtp
    };
    match error.downcast_ref::<crate::tls::CertificateProblem>()? {
        crate::tls::CertificateProblem::OtherName { host, names } => {
            let kind = if incoming { "imap" } else { "smtp" };
            crate::tls::names_to_try(names, host, kind)
                .into_iter()
                .find(|name| match server.security {
                    Security::Tls => crate::tls::connect(name, server.port).is_ok(),
                    Security::StartTls => (name.as_str(), server.port)
                        .to_socket_addrs()
                        .is_ok_and(|mut found| found.next().is_some()),
                })
                .map(|host| CertificateFix::UseHost { incoming, host })
        }
        crate::tls::CertificateProblem::Local { host, fingerprint } => {
            Some(CertificateFix::Trust {
                incoming,
                host: host.clone(),
                fingerprint: fingerprint.clone(),
            })
        }
    }
}

/// What a refused iCloud sign-in says for an address on the user's own domain.
fn icloud_custom_domain() -> SharedString {
    t!("accounts-icloud-custom-domain")
}

/// iCloud refused a sign-in for an iCloud+ custom domain (`email` is not an iCloud address,
/// though iCloud hosts its mail), under its own name: the custom address, or the part
/// before its @ (as Thunderbird's ISPDB has it). iCloud takes only the account's iCloud
/// address there. Another name typed already, the password is what is wrong.
fn icloud_wants_its_address(
    email: &str,
    servers: &Servers,
    provider: Option<AppPasswordProvider>,
) -> bool {
    let email = email.trim().to_ascii_lowercase();
    let username = servers.username.trim().to_ascii_lowercase();
    let on_icloud = email
        .rsplit_once('@')
        .is_some_and(|(_, domain)| matches!(domain, "icloud.com" | "me.com" | "mac.com"));
    let its_own = username == email
        || email
            .rsplit_once('@')
            .is_some_and(|(local, _)| username == local);
    provider == Some(AppPasswordProvider::Apple) && !on_icloud && its_own
}

fn refused(error: &anyhow::Error) -> bool {
    error.is::<mail::SignedOut>() || error.is::<crate::smtp::AuthFailed>()
}

/// Whose app password a refused sign-in wants, when that is why it was refused.
fn app_password(error: &anyhow::Error) -> Option<AppPasswordProvider> {
    error
        .downcast_ref::<mail::NeedsAppPassword>()
        .map(|needs| needs.0)
}

/// What to do when `provider`'s servers want an app password.
fn use_app_password(provider: AppPasswordProvider) -> SharedString {
    match provider {
        AppPasswordProvider::Google => t!("accounts-use-app-password-google"),
        AppPasswordProvider::Yahoo => t!("accounts-use-app-password-yahoo"),
        AppPasswordProvider::Aol => t!("accounts-use-app-password-aol"),
        AppPasswordProvider::Apple => t!("accounts-use-app-password-apple"),
    }
}

/// The help page on making an app password, at `provider`'s part.
fn app_password_help(provider: AppPasswordProvider) -> String {
    let part = match provider {
        AppPasswordProvider::Google => "gmail",
        AppPasswordProvider::Yahoo => "yahoo",
        AppPasswordProvider::Aol => "aol",
        AppPasswordProvider::Apple => "icloud",
    };
    format!("{APP_PASSWORD_HELP}#{part}")
}

const APP_PASSWORD_HELP: &str = "https://nimbra.me/help/app-passwords";

/// The form's Help: the app passwords page, on the section for `email`'s provider when the
/// page has one (Fastmail's when the form is for a Fastmail token).
fn help_for(email: &str, fastmail: bool) -> String {
    let domain = email
        .trim()
        .rsplit_once('@')
        .map(|(_, domain)| domain.to_ascii_lowercase())
        .unwrap_or_default();
    let part = match domain.as_str() {
        _ if fastmail => Some("fastmail"),
        "gmail.com" | "googlemail.com" => Some("gmail"),
        "icloud.com" | "me.com" | "mac.com" => Some("icloud"),
        "aol.com" | "aim.com" => Some("aol"),
        "ymail.com" | "rocketmail.com" => Some("yahoo"),
        d if d.starts_with("yahoo.") => Some("yahoo"),
        d if d.starts_with("fastmail.") => Some("fastmail"),
        _ => None,
    };
    match part {
        Some(part) => format!("{APP_PASSWORD_HELP}#{part}"),
        None => APP_PASSWORD_HELP.into(),
    }
}

/// Google's own page for making an app password (it needs 2-Step Verification on).
const GOOGLE_APP_PASSWORDS: &str = "https://myaccount.google.com/apppasswords";

/// Apple's account page, where Sign-In and Security has App-Specific Passwords.
const APPLE_ACCOUNT: &str = "https://account.apple.com";

/// What the button for `provider`'s app password says, and where it goes: Google's and
/// Apple's own pages; for the others, whose pages move, the help page at their part.
fn app_password_action(provider: AppPasswordProvider) -> (SharedString, String) {
    match provider {
        AppPasswordProvider::Google => (
            t!("accounts-make-app-password"),
            GOOGLE_APP_PASSWORDS.into(),
        ),
        AppPasswordProvider::Apple => (
            t!("accounts-make-app-specific-password"),
            APPLE_ACCOUNT.into(),
        ),
        AppPasswordProvider::Yahoo | AppPasswordProvider::Aol => {
            (t!("accounts-step-by-step"), app_password_help(provider))
        }
    }
}

/// A violet callout with a key: what a form needs (an app password, an API token) and
/// why, with `actions` (buttons to the provider's page) under it.
fn key_callout(t: &Theme, title: &str, body: &str, actions: Option<AnyElement>) -> AnyElement {
    div()
        .flex()
        .items_start()
        .gap(dp(10.))
        .px(dp(12.))
        .py(dp(11.))
        .rounded(dp(10.))
        .bg(t.violet.opacity(0.1))
        .border_1()
        .border_color(t.violet.opacity(0.3))
        .child(div().pt(dp(1.)).child(icon("key", 15., t.violet)))
        .child(
            div()
                .flex_1()
                .min_w(dp(0.))
                .flex()
                .flex_col()
                .gap(dp(2.))
                .child(
                    div()
                        .text_size(dp(13.))
                        .line_height(dp(18.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(t.text)
                        .child(title.to_string()),
                )
                .child(
                    div()
                        .text_size(dp(12.5))
                        .line_height(dp(18.))
                        .text_color(t.text2)
                        .child(body.to_string()),
                )
                .children(actions.map(|actions| div().mt(dp(8.)).flex().child(actions))),
        )
        .into_any_element()
}

/// Makes `element` a link the keyboard reaches: a Tab stop in the sheet's order, opened
/// with Space or Return (GPUI clicks a focused element on either), or a click, in the
/// browser.
fn as_link(
    element: Stateful<Div>,
    url: String,
    focus: &FocusHandle,
    cx: &mut Context<Nimbra>,
) -> AnyElement {
    let (next, prev) = (focus.clone(), focus.clone());
    element
        .key_context("AccountLink")
        .track_focus(focus)
        .cursor_pointer()
        .on_action(|_: &LinkOpen, _, _| {})
        .on_action(
            cx.listener(move |this, _: &LinkNext, _, cx| this.account_sheet_tab(&next, false, cx)),
        )
        .on_action(
            cx.listener(move |this, _: &LinkPrev, _, cx| this.account_sheet_tab(&prev, true, cx)),
        )
        .on_click(move |_, _, cx| cx.open_url(&url))
        .into_any_element()
}

/// The link under a form (Use a password instead, Use Google sign-in): the last stop in
/// the sheet's Tab order, underlined while it has the focus; Space or Return presses it.
fn footer_link(
    element: Stateful<Div>,
    focus: &FocusHandle,
    bright: Hsla,
    cx: &mut Context<Nimbra>,
) -> Stateful<Div> {
    let (next, prev) = (focus.clone(), focus.clone());
    element
        .key_context("AccountLink")
        .track_focus(focus)
        .focus(move |s| s.text_color(bright).underline())
        .on_action(|_: &LinkOpen, _, _| {})
        .on_action(
            cx.listener(move |this, _: &LinkNext, _, cx| this.account_sheet_tab(&next, false, cx)),
        )
        .on_action(
            cx.listener(move |this, _: &LinkPrev, _, cx| this.account_sheet_tab(&prev, true, cx)),
        )
}

/// A small framed button that opens `url` in the browser, with the arrow that says so.
fn link_button(
    t: &Theme,
    id: &'static str,
    label: SharedString,
    url: String,
    focus: &FocusHandle,
    cx: &mut Context<Nimbra>,
) -> AnyElement {
    let (lit, strong, accent) = (t.selected, t.border_strong, t.violet);
    let button = div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .gap(dp(5.))
        .pl(dp(10.))
        .pr(dp(8.))
        .py(dp(4.))
        .rounded(dp(8.))
        .bg(t.hover)
        .border_1()
        .border_color(strong)
        .text_size(dp(12.5))
        .line_height(dp(18.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(t.text)
        .hover(move |s| s.bg(lit))
        .active(|s| s.opacity(0.72))
        .focus(move |s| s.border_color(accent))
        .child(label)
        .child(icon("external", 12., t.text2));
    as_link(button, url, focus, cx)
}

/// The button under a certificate problem (`CertificateFix`): framed as `link_button`,
/// without the arrow, as it stays in the sheet. It applies the fix and checks again.
fn fix_button(
    t: &Theme,
    label: SharedString,
    focus: &FocusHandle,
    cx: &mut Context<Nimbra>,
) -> AnyElement {
    let (lit, strong, accent) = (t.selected, t.border_strong, t.violet);
    let (next, prev) = (focus.clone(), focus.clone());
    div()
        .id("account-certificate-fix")
        .flex()
        .flex_none()
        .items_center()
        .px(dp(10.))
        .py(dp(4.))
        .rounded(dp(8.))
        .bg(t.hover)
        .border_1()
        .border_color(strong)
        .text_size(dp(12.5))
        .line_height(dp(18.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(t.text)
        .hover(move |s| s.bg(lit))
        .active(|s| s.opacity(0.72))
        .focus(move |s| s.border_color(accent))
        .child(label)
        .key_context("AccountLink")
        .track_focus(focus)
        .cursor_pointer()
        .on_action(|_: &LinkOpen, _, _| {})
        .on_action(
            cx.listener(move |this, _: &LinkNext, _, cx| this.account_sheet_tab(&next, false, cx)),
        )
        .on_action(
            cx.listener(move |this, _: &LinkPrev, _, cx| this.account_sheet_tab(&prev, true, cx)),
        )
        .on_click(cx.listener(|this, _, _, cx| this.apply_certificate_fix(cx)))
        .into_any_element()
}

/// A link in text, in the accent: underlined on hover and when the keyboard is on it.
fn text_link(
    t: &Theme,
    id: &'static str,
    label: SharedString,
    url: String,
    focus: &FocusHandle,
    cx: &mut Context<Nimbra>,
) -> AnyElement {
    let bright = t.text;
    let link = div()
        .id(id)
        .flex_none()
        .px(dp(2.))
        .rounded(dp(4.))
        .text_size(dp(12.5))
        .line_height(dp(18.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(t.violet)
        .hover(move |s| s.text_color(bright).underline())
        .focus(move |s| s.text_color(bright).underline())
        .child(label);
    as_link(link, url, focus, cx)
}

/// Microsoft's four squares, each `square` wide.
fn microsoft_logo(square: f32) -> Div {
    let tile = |hex: u32| div().size(dp(square)).bg(gpui::rgb(hex));
    let row = |a: u32, b: u32| div().flex().gap(dp(1.)).child(tile(a)).child(tile(b));
    div()
        .flex_none()
        .flex()
        .flex_col()
        .gap(dp(1.))
        .child(row(0xF25022, 0x7FBA00))
        .child(row(0x00A4EF, 0xFFB900))
}

/// Google, the mail glyph on the brand's colours and Microsoft, on raised tiles that
/// overlap, over a violet and rose glow: what can be added, at a glance. The middle one
/// sits higher and in front.
fn provider_fan(t: &Theme) -> AnyElement {
    const SIZE: f32 = 64.;
    const OVERLAP: f32 = 14.;
    const DROP: f32 = 10.;
    let side_shadow = shadow(c(0x000000, if t.dark { 0.35 } else { 0.12 }), 8., 22., -4.);
    let tile = |left: f32, top: f32, logo: AnyElement, front: bool| {
        let tile = div()
            .absolute()
            .left(dp(left))
            .size(dp(SIZE))
            .flex()
            .items_center()
            .justify_center()
            .rounded(dp(19.))
            .border_1()
            .border_color(t.border_strong)
            .child(logo);
        let tile = if front {
            tile.bg(primary_fill(0.)).shadow(vec![
                shadow(
                    c(crate::theme::primary().0, if t.dark { 0.55 } else { 0.4 }),
                    12.,
                    56.,
                    -4.,
                ),
                shadow(
                    c(crate::theme::primary().1, if t.dark { 0.3 } else { 0.22 }),
                    24.,
                    80.,
                    -8.,
                ),
            ])
        } else {
            tile.bg(t.raised).shadow(vec![side_shadow.clone()])
        };
        tile.top(dp(top)).into_any_element()
    };
    let step = SIZE - OVERLAP;
    div()
        .relative()
        .flex_none()
        .w(dp(SIZE + 2. * step))
        .h(dp(SIZE + DROP))
        // The front tile last, so it is drawn over the others.
        .child(tile(
            0.,
            DROP,
            gpui::img(GOOGLE_LOGO.clone())
                .size(dp(28.))
                .into_any_element(),
            false,
        ))
        .child(tile(
            2. * step,
            DROP,
            microsoft_logo(12.).into_any_element(),
            false,
        ))
        .child(tile(
            step,
            0.,
            icon("mail", 28., gpui::white()).into_any_element(),
            true,
        ))
        .into_any_element()
}

/// A way to add an account: its logo on a tile, its name and what it covers, and a
/// chevron (turning while it signs in). A Tab stop, chosen with Return or Space; the one
/// with the keyboard looks as the one under the pointer does.
#[allow(clippy::too_many_arguments)]
fn provider_card(
    t: &Theme,
    fill: Hsla,
    choice: Choice,
    title: &str,
    detail: &str,
    logo: AnyElement,
    working: bool,
    disabled: bool,
    focus: &FocusHandle,
    cx: &mut Context<Nimbra>,
) -> AnyElement {
    let (lit, strong) = (t.selected, t.border_strong);
    let end = if working {
        crate::ui::spinning(icon("reload", 15., t.text3), Duration::from_millis(900))
            .into_any_element()
    } else {
        icon("next", 15., t.text3).into_any_element()
    };
    div()
        .id(("account-choice", choice.index()))
        .key_context("AccountChoice")
        .track_focus(focus)
        .flex()
        .items_center()
        .gap(dp(14.))
        .p(dp(14.))
        .rounded(dp(16.))
        .bg(fill)
        .border_1()
        .border_color(t.border)
        .when(disabled, |d| d.opacity(0.5))
        .when(!disabled, |d| {
            d.cursor_pointer()
                .hover(move |s| s.bg(lit).border_color(strong))
                .active(|s| s.opacity(0.8))
        })
        .focus(move |s| s.bg(lit).border_color(strong))
        .child(
            div()
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .size(dp(42.))
                .rounded(dp(12.))
                .bg(t.raised)
                .border_1()
                .border_color(t.border)
                .child(logo),
        )
        .child(
            div()
                .flex_1()
                .min_w(dp(0.))
                .flex()
                .flex_col()
                .gap(dp(3.))
                // Left aligned wherever the cards sit: the welcome screen centers its text.
                .text_left()
                .child(
                    div()
                        .text_size(dp(14.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(t.text)
                        .child(title.to_string()),
                )
                .child(meta(detail.to_string(), t.text3)),
        )
        .child(
            div()
                .flex_none()
                .w(dp(18.))
                .flex()
                .justify_center()
                .child(end),
        )
        .on_click(cx.listener(move |this, _, _, cx| this.choose_account(choice, cx)))
        // Return and Space are taken here and go no further; GPUI presses the focused card
        // (its click) as the key comes up, so it is chosen once.
        .on_action(|_: &ChoicePick, _, _| {})
        .on_action(cx.listener(move |this, _: &ChoiceNext, _, cx| {
            this.account_choice_step(choice, false, cx)
        }))
        .on_action(cx.listener(move |this, _: &ChoicePrev, _, cx| {
            this.account_choice_step(choice, true, cx)
        }))
        .into_any_element()
}

actions!(
    account_link,
    [
        /// Tab on one of the Add account sheet's links: the next stop.
        LinkNext,
        /// Shift-Tab on it: the field before.
        LinkPrev,
        /// Space or Return on it: taken here, so the key goes no further (to page the reader
        /// or send the form); GPUI presses the focused link itself as the key comes up.
        LinkOpen,
    ]
);

/// The keys of the Add account sheet's links, in its own context (the deepest, so
/// Space and Return open it rather than page the reader or send the form).
pub(crate) fn link_bindings() -> Vec<gpui::KeyBinding> {
    let context = Some("AccountLink");
    let cards = Some("AccountChoice");
    vec![
        gpui::KeyBinding::new("tab", LinkNext, context),
        gpui::KeyBinding::new("shift-tab", LinkPrev, context),
        gpui::KeyBinding::new("space", LinkOpen, context),
        gpui::KeyBinding::new("enter", LinkOpen, context),
        gpui::KeyBinding::new("tab", ChoiceNext, cards),
        gpui::KeyBinding::new("down", ChoiceNext, cards),
        gpui::KeyBinding::new("shift-tab", ChoicePrev, cards),
        gpui::KeyBinding::new("up", ChoicePrev, cards),
        gpui::KeyBinding::new("space", ChoicePick, cards),
        gpui::KeyBinding::new("enter", ChoicePick, cards),
    ]
}

/// What the sheet says went wrong, and whose app password it wants, if that is why (a
/// button to make one is shown with it).
struct Problem {
    text: SharedString,
    app_password: Option<AppPasswordProvider>,
    /// A certificate the user can decide on: its button is shown.
    fix: Option<CertificateFix>,
}

impl<T: Into<SharedString>> From<T> for Problem {
    fn from(text: T) -> Self {
        Problem {
            text: text.into(),
            app_password: None,
            fix: None,
        }
    }
}

/// A readable reason a server refused. `which` is "incoming" (IMAP) or "outgoing" (SMTP).
fn explain(error: &anyhow::Error, which: &str, gmail: bool) -> SharedString {
    if let Some(provider) = app_password(error) {
        use_app_password(provider)
    } else if refused(error) {
        // The server's own words, when it gave a reason ("enable IMAP first"). Gmail's add
        // nothing to this.
        let reason = error
            .downcast_ref::<crate::imap_mail::ServerSaid>()
            .filter(|_| !gmail)
            .map(|said| said.0.trim().to_string())
            .filter(|said| !said.is_empty())
            .map(|said| t!("accounts-server-said", said = said).to_string())
            .unwrap_or_default();
        t!("accounts-server-refused", which = which, reason = reason)
    } else if error.is::<mail::Offline>() {
        t!("accounts-server-not-reached", which = which)
    } else {
        t!(
            "accounts-server-error",
            which = which,
            error = error_text(error)
        )
    }
}

/// Servers to start from when none were found: imap. and smtp. of the address's domain.
fn guess(email: &str) -> Servers {
    let domain = email.rsplit_once('@').map_or("", |(_, d)| d);
    Servers {
        username: email.to_string(),
        imap: Server::new(&format!("imap.{domain}"), 993, Security::Tls),
        smtp: Server::new(&format!("smtp.{domain}"), 465, Security::Tls),
    }
}

/// Why an address cannot be added: it is here already, signed in with Google or with its
/// own servers.
fn already_here(accounts: &[AccountRef], email: &str) -> Option<SharedString> {
    let existing = accounts
        .iter()
        .find(|a| a.email.eq_ignore_ascii_case(email.trim()))?;
    Some(if existing.kind() == nimbra_core::accounts::Kind::Gmail {
        t!("accounts-already-with-google")
    } else {
        t!("accounts-already-there")
    })
}

/// A way to add an account, as the sheet's first step offers it.
#[derive(Clone, Copy, PartialEq)]
enum Choice {
    Google,
    Microsoft,
    Exchange,
    Other,
}

impl Choice {
    /// Its place in `AccountSheet::choices`.
    fn index(self) -> usize {
        match self {
            Choice::Google => 0,
            Choice::Microsoft => 1,
            Choice::Exchange => 2,
            Choice::Other => 3,
        }
    }
}

actions!(
    account_choice,
    [
        /// Tab or ↓ on an Add account card: the next one.
        ChoiceNext,
        /// Shift-Tab or ↑ on it: the one before.
        ChoicePrev,
        /// Return or Space on it: taken, so it goes no further; the card's click chooses it
        /// as the key comes up.
        ChoicePick,
    ]
);

impl Nimbra {
    /// The cards shown, in order: Microsoft only where its sign-in is set up.
    fn account_choices(&self) -> Vec<Choice> {
        let mut choices = vec![Choice::Google];
        if self.microsoft.is_some() {
            choices.push(Choice::Microsoft);
        }
        choices.push(Choice::Exchange);
        choices.push(Choice::Other);
        choices
    }

    /// Gives `focus` the keyboard in the window the sheet is shown in.
    fn account_sheet_focus(&mut self, focus: FocusHandle) {
        let Some(sheet) = &mut self.account_sheet else {
            return;
        };
        if sheet.in_settings {
            sheet.focus = Some(focus);
        } else {
            self.pending_focus = Some(focus);
        }
    }

    /// Google and Microsoft sign in in the browser; another address shows the form.
    fn choose_account(&mut self, choice: Choice, cx: &mut Context<Self>) {
        let Some(sheet) = &mut self.account_sheet else {
            return;
        };
        // Another card while Microsoft's sign-in is waited for: that wait is given up (the
        // browser can't say it was closed). Microsoft's again opens its page again.
        if sheet.microsoft {
            self.cancel_microsoft(cx);
        }
        let Some(sheet) = &mut self.account_sheet else {
            return;
        };
        if sheet.busy {
            return;
        }
        match choice {
            Choice::Google if GOOGLE_SIGN_IN_FOR_NEW => {
                self.close_account_sheet(cx);
                self.add_google_account(cx);
            }
            Choice::Google => {
                sheet.choosing = false;
                sheet.gmail = true;
                sheet.error = None;
                sheet
                    .email
                    .update(cx, |input, cx| input.set_placeholder("you@gmail.com", cx));
                sheet.password.update(cx, |input, cx| {
                    input.set_placeholder(&t!("accounts-app-password-hint"), cx)
                });
                let email = sheet.email.read(cx).focus_handle(cx);
                self.account_sheet_focus(email);
                cx.notify();
            }
            Choice::Microsoft => self.continue_with_microsoft(cx),
            Choice::Exchange => {
                sheet.choosing = false;
                sheet.ews = true;
                sheet.manual = false;
                sheet.error = None;
                sheet
                    .email
                    .update(cx, |input, cx| input.set_placeholder("user@company.ru", cx));
                sheet.imap_host.update(cx, |input, cx| {
                    input.set_placeholder("mailbox.company.ru", cx)
                });
                sheet.username.update(cx, |input, cx| {
                    input.set_placeholder("domain\\login", cx)
                });
                let email = sheet.email.read(cx).focus_handle(cx);
                self.account_sheet_focus(email);
                cx.notify();
            }
            Choice::Other => {
                sheet.choosing = false;
                sheet.error = None;
                let email = sheet.email.read(cx).focus_handle(cx);
                self.account_sheet_focus(email);
                cx.notify();
            }
        }
    }

    /// Stops waiting for Microsoft's sign-in in the browser (Cancel, or another card): a
    /// sign-in finished there later is dropped. The engine's own wait ends by itself.
    fn cancel_microsoft(&mut self, cx: &mut Context<Self>) {
        let Some(sheet) = &mut self.account_sheet else {
            return;
        };
        if !sheet.microsoft {
            return;
        }
        sheet.busy = false;
        sheet.microsoft = false;
        sheet.attempt = next_attempt();
        cx.notify();
    }

    /// Straight to the Gmail form (Add Gmail, on the first-run screen).
    pub(super) fn open_account_sheet_for_gmail(&mut self, cx: &mut Context<Self>) {
        self.open_account_sheet(None, cx);
        self.choose_account(Choice::Google, cx);
    }

    /// Google's own sign-in, for an account that used it before (it takes no new place
    /// under Google's cap): from the Gmail form's "Use Google sign-in".
    fn use_google_sign_in(&mut self, cx: &mut Context<Self>) {
        self.close_account_sheet(cx);
        self.add_google_account(cx);
    }

    /// Straight to the form (Use another address, on the signed-out page).
    pub(super) fn open_account_sheet_for_address(&mut self, cx: &mut Context<Self>) {
        self.open_account_sheet(None, cx);
        self.choose_account(Choice::Other, cx);
    }

    /// Back from the form to the cards: a fresh start, as the wrong way in was picked.
    /// Everything typed goes (the password is not kept once the form is left, and the
    /// address would be Microsoft's sign-in hint), the server fields are hidden again, and
    /// a check under way is dropped.
    fn back_to_account_choices(&mut self, cx: &mut Context<Self>) {
        let Some(sheet) = &mut self.account_sheet else {
            return;
        };
        sheet.choosing = true;
        sheet.error = None;
        for input in [
            &sheet.email,
            &sheet.password,
            &sheet.username,
            &sheet.imap_host,
            &sheet.imap_port,
            &sheet.smtp_host,
            &sheet.smtp_port,
        ] {
            input.update(cx, |input, cx| input.set(String::new(), 0, cx));
        }
        sheet.manual = false;
        sheet.ews = false;
        sheet.imap_security = Security::Tls;
        sheet.smtp_security = Security::Tls;
        sheet.slid = [(None, 0); 2];
        sheet.looked_up = None;
        sheet.chose_password = None;
        if sheet.gmail || sheet.jmap {
            sheet.gmail = false;
            sheet.use_password(cx);
        }
        if sheet.busy {
            sheet.busy = false;
            sheet.microsoft = false;
            sheet.attempt = next_attempt();
        }
        let first = sheet.choices[0].clone();
        self.account_sheet_focus(first);
        cx.notify();
    }

    /// Tab, Shift-Tab and the arrows on the cards: the next or the one before, round.
    fn account_choice_step(&mut self, from: Choice, back: bool, cx: &mut Context<Self>) {
        let choices = self.account_choices();
        let Some(sheet) = &self.account_sheet else {
            return;
        };
        let Some(at) = choices.iter().position(|&c| c == from) else {
            return;
        };
        let step = if back { choices.len() - 1 } else { 1 };
        let next = sheet.choices[choices[(at + step) % choices.len()].index()].clone();
        self.account_sheet_focus(next);
        cx.notify();
    }

    /// The cards, with what goes wrong or is waited for under them: the same over the
    /// main window and in Settings. `fill` is the cards' own background.
    fn account_choice_cards(&self, t: &Theme, fill: Hsla, cx: &mut Context<Self>) -> Div {
        let Some(sheet) = &self.account_sheet else {
            return div();
        };
        let cards = self
            .account_choices()
            .into_iter()
            .map(|choice| {
                let (title, detail, logo): (SharedString, SharedString, AnyElement) = match choice {
                    Choice::Google => (
                        "Google".into(),
                        if GOOGLE_SIGN_IN_FOR_NEW {
                            t!("accounts-card-google")
                        } else {
                            t!("accounts-card-google-app-password")
                        },
                        gpui::img(GOOGLE_LOGO.clone())
                            .size(dp(20.))
                            .into_any_element(),
                    ),
                    Choice::Microsoft => (
                        "Microsoft".into(),
                        t!("accounts-card-microsoft"),
                        microsoft_logo(9.).into_any_element(),
                    ),
                    Choice::Exchange => (
                        "Exchange (EWS)".into(),
                        "Корпоративный Exchange Server".into(),
                        microsoft_logo(9.).into_any_element(),
                    ),
                    Choice::Other => (
                        t!("accounts-another-address"),
                        t!("accounts-card-other"),
                        icon("mail", 19., t.violet).into_any_element(),
                    ),
                };
                let working = choice == Choice::Microsoft && sheet.microsoft;
                provider_card(
                    t,
                    fill,
                    choice,
                    &title,
                    &detail,
                    logo,
                    working,
                    // Waiting for Microsoft leaves every card open: one stops that wait.
                    sheet.busy && !sheet.microsoft,
                    &sheet.choices[choice.index()],
                    cx,
                )
            })
            .collect::<Vec<_>>();
        let below = match &sheet.error {
            // An open form shows its error itself: only the cards' own goes under them.
            Some(error) if sheet.choosing => Some(error_callout(t, &error.text, None)),
            Some(_) => None,
            None if sheet.microsoft => {
                let bright = t.text;
                Some(
                    div()
                        .flex()
                        .items_center()
                        .gap(dp(6.))
                        .child(meta(t!("accounts-finish-microsoft"), t.text3))
                        .child(
                            div()
                                .id("account-microsoft-cancel")
                                .text_size(dp(12.))
                                .line_height(dp(16.))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(t.violet)
                                .cursor_pointer()
                                .hover(move |s| s.text_color(bright).underline())
                                .child(t!("app-cancel"))
                                .on_click(cx.listener(|this, _, _, cx| this.cancel_microsoft(cx))),
                        )
                        .into_any_element(),
                )
            }
            None => None,
        };
        div()
            .flex()
            .flex_col()
            .gap(dp(10.))
            .children(cards)
            .children(below)
    }

    /// What the form is for, under its title: another address's providers, or, for
    /// Gmail, a callout on why it takes an app password, with a button to Google's page
    /// for one and a link to the steps (Tab stops after the fields).
    fn account_form_lede(&self, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let Some(sheet) = &self.account_sheet else {
            return div().into_any_element();
        };
        if sheet.ews {
            return meta(
                "Подключение к корпоративному Exchange по протоколу EWS (HTTPS).",
                t.text3,
            )
            .into_any_element();
        }
        if sheet.jmap {
            let actions = sheet.fastmail.then(|| {
                link_button(
                    t,
                    "account-api-token",
                    t!("accounts-make-api-token"),
                    FASTMAIL_TOKENS.into(),
                    &sheet.how,
                    cx,
                )
            });
            if let Some(conversion) = &sheet.conversion {
                let address = sheet.email.read(cx).text();
                let host = conversion
                    .server
                    .session_url
                    .trim_start_matches("https://")
                    .split('/')
                    .next()
                    .unwrap_or_default();
                return key_callout(t, &address, host, actions);
            }
            let (title, body) = if sheet.fastmail {
                (t!("accounts-fastmail-title"), t!("accounts-fastmail-body"))
            } else {
                (t!("accounts-jmap-title"), t!("accounts-jmap-body"))
            };
            return key_callout(t, &title, &body, actions);
        }
        if !sheet.gmail {
            return meta(t!("accounts-card-other"), t.text3).into_any_element();
        }
        let (title, body) = (
            t!("accounts-google-review-title"),
            t!("accounts-google-review-body"),
        );
        let (label, url) = app_password_action(AppPasswordProvider::Google);
        key_callout(
            t,
            &title,
            &body,
            Some(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(dp(12.))
                    .child(link_button(
                        t,
                        "account-app-password",
                        label,
                        url,
                        &sheet.how,
                        cx,
                    ))
                    .child(text_link(
                        t,
                        "account-app-password-help",
                        t!("accounts-step-by-step"),
                        app_password_help(AppPasswordProvider::Google),
                        &sheet.steps,
                        cx,
                    ))
                    .into_any_element(),
            ),
        )
    }

    /// Asks whether the address typed has a JMAP server once it leaves its field, as iOS
    /// does: if it has and no password is typed, the password field takes an API token
    /// instead. An address changed to one without JMAP goes back to the password. Network,
    /// off the main thread (none for Fastmail's own domains).
    fn look_up_jmap(&mut self, cx: &mut Context<Self>) {
        let Some(sheet) = &mut self.account_sheet else {
            return;
        };
        if !sheet.may_switch_to_token() {
            return;
        }
        let email = sheet.email.read(cx).text().trim().to_lowercase();
        if !mail::is_address(&email) || sheet.looked_up.as_deref() == Some(email.as_str()) {
            return;
        }
        sheet.looked_up = Some(email.clone());
        cx.spawn(async move |this, cx| {
            let address = email.clone();
            let fastmail = cx
                .background_executor()
                .spawn(async move { crate::jmap::discover(&address).ok().flatten() })
                .await
                .map(|found| found.fastmail);
            this.update(cx, |this, cx| this.jmap_looked_up(&email, fastmail, cx))
                .ok();
        })
        .detach();
    }

    /// What `look_up_jmap` found for `email` (`fastmail`: whether its server is
    /// Fastmail's; `None`: no JMAP).
    fn jmap_looked_up(&mut self, email: &str, fastmail: Option<bool>, cx: &mut Context<Self>) {
        let Some(sheet) = &mut self.account_sheet else {
            return;
        };
        // The address changed, the form was left, or a check started meanwhile.
        let typed = sheet.email.read(cx).text().trim().to_lowercase();
        if !sheet.may_switch_to_token() || typed != email {
            return;
        }
        let password_typed = !sheet.password.read(cx).text().is_empty();
        match fastmail {
            Some(_) if sheet.chose_password.as_deref() == Some(email) => return,
            Some(fastmail) if sheet.jmap => sheet.fastmail = fastmail,
            // A password typed already goes on over IMAP for Fastmail (an app password), as
            // Continue would take it; another JMAP server takes it as it is.
            Some(true) if password_typed => return,
            Some(fastmail) => sheet.use_jmap(fastmail, cx),
            None if sheet.jmap => sheet.use_password(cx),
            None => return,
        }
        cx.notify();
    }

    /// "Use a password instead": the address goes in over IMAP after all.
    fn use_password_instead(&mut self, cx: &mut Context<Self>) {
        let Some(sheet) = &mut self.account_sheet else {
            return;
        };
        sheet.chose_password = Some(sheet.email.read(cx).text().trim().to_lowercase());
        sheet.use_password(cx);
        let password = sheet.password.read(cx).focus_handle(cx);
        self.account_sheet_focus(password);
        cx.notify();
    }

    /// "Use an API token instead": back to the token, for an address with JMAP.
    fn use_token_instead(&mut self, cx: &mut Context<Self>) {
        let Some(sheet) = &mut self.account_sheet else {
            return;
        };
        sheet.chose_password = None;
        sheet.looked_up = None;
        let password = sheet.password.read(cx).focus_handle(cx);
        self.account_sheet_focus(password);
        self.look_up_jmap(cx);
        cx.notify();
    }

    /// Whether a link shows under the form (`sign_in_switch_link`, `google_sign_in_link`).
    fn footer_link_shown(&self, cx: &App) -> bool {
        let Some(sheet) = &self.account_sheet else {
            return false;
        };
        if sheet.gmail {
            return self.config.is_some();
        }
        if sheet.for_account.is_some() || sheet.choosing {
            return false;
        }
        let typed = sheet.email.read(cx).text().trim().to_lowercase();
        sheet.jmap || sheet.chose_password.as_deref() == Some(typed.as_str())
    }

    /// Under the form, past a line: a password instead of the API token for an address
    /// with JMAP, or the token again once a password was chosen for it.
    fn sign_in_switch_link(&self, t: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let sheet = self.account_sheet.as_ref()?;
        if sheet.for_account.is_some() || sheet.choosing || sheet.gmail {
            return None;
        }
        let typed = sheet.email.read(cx).text().trim().to_lowercase();
        let (question, label, token) = if sheet.jmap && sheet.fastmail {
            (
                t!("accounts-rather-imap"),
                t!("accounts-use-password-instead"),
                false,
            )
        } else if sheet.jmap {
            (
                t!("accounts-rather-imap"),
                t!("accounts-use-imap-instead"),
                false,
            )
        } else if sheet.chose_password.as_deref() == Some(typed.as_str()) && sheet.fastmail {
            (
                t!("accounts-takes-tokens"),
                t!("accounts-use-token-instead"),
                true,
            )
        } else if sheet.chose_password.as_deref() == Some(typed.as_str()) {
            (
                t!("accounts-has-jmap"),
                t!("accounts-use-jmap-instead"),
                true,
            )
        } else {
            return None;
        };
        let bright = t.text;
        Some(
            div()
                .flex()
                .justify_center()
                .gap(dp(4.))
                .pt(dp(14.))
                .border_t_1()
                .border_color(t.border)
                .text_size(dp(12.5))
                .text_color(t.text3)
                .child(question)
                .child(
                    div()
                        .id("account-sign-in-switch")
                        .map(|d| footer_link(d, &sheet.other_way, bright, cx))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(t.violet)
                        .cursor_pointer()
                        .hover(move |s| s.text_color(bright).underline())
                        .child(label)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if token {
                                this.use_token_instead(cx)
                            } else {
                                this.use_password_instead(cx)
                            }
                        })),
                )
                .into_any_element(),
        )
    }

    /// Under the Gmail form, past a line: Google's own sign-in, for an account that used it before
    /// (it takes no new place under Google's cap). Only where that sign-in is set up.
    fn google_sign_in_link(&self, t: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let sheet = self.account_sheet.as_ref()?;
        if !sheet.gmail || self.config.is_none() {
            return None;
        }
        let bright = t.text;
        Some(
            // Over a hairline: another way in, apart from the form.
            div()
                .flex()
                .justify_center()
                .gap(dp(4.))
                .pt(dp(14.))
                .border_t_1()
                .border_color(t.border)
                .text_size(dp(12.5))
                .text_color(t.text3)
                .child(t!("app-google-before"))
                .child(
                    div()
                        .id("account-google-sign-in")
                        .map(|d| footer_link(d, &sheet.other_way, bright, cx))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(t.violet)
                        .cursor_pointer()
                        .hover(move |s| s.text_color(bright).underline())
                        .child(t!("app-use-google-sign-in"))
                        .on_click(cx.listener(|this, _, _, cx| this.use_google_sign_in(cx))),
                )
                .into_any_element(),
        )
    }
}

impl AccountSheet {
    /// Turns the form into the JMAP one (`fastmail`: Fastmail's, with the API token in the
    /// password field). The address typed stays; a password typed goes for Fastmail and
    /// stays for any other server, which takes it.
    fn use_jmap(&mut self, fastmail: bool, cx: &mut Context<Nimbra>) {
        self.jmap = true;
        self.fastmail = fastmail;
        self.gmail = false;
        self.manual = false;
        self.error = None;
        if fastmail {
            self.email.update(cx, |input, cx| {
                input.set_placeholder("you@fastmail.com", cx)
            });
        }
        self.password.update(cx, |input, cx| {
            if fastmail {
                input.set(String::new(), 0, cx);
            }
            input.set_placeholder(
                &if fastmail {
                    token_hint()
                } else {
                    secret_hint()
                },
                cx,
            );
        });
    }

    /// A new account's address form, not waiting on a check: where finding JMAP for the
    /// address typed may turn the password field into an API token.
    fn may_switch_to_token(&self) -> bool {
        self.for_account.is_none() && !self.choosing && !self.gmail && !self.manual && !self.busy
    }

    /// Back to the password form from the JMAP one: the address stays, a token typed goes.
    fn use_password(&mut self, cx: &mut Context<Nimbra>) {
        self.jmap = false;
        self.error = None;
        self.email
            .update(cx, |input, cx| input.set_placeholder("you@example.com", cx));
        self.password.update(cx, |input, cx| {
            input.set(String::new(), 0, cx);
            input.set_placeholder(&t!("accounts-password-hint"), cx);
        });
    }

    /// Whose app password the message shown asks for (its button is shown).
    fn app_password(&self) -> Option<AppPasswordProvider> {
        self.error.as_ref().and_then(|error| error.app_password)
    }

    /// The certificate fix the message shown offers (its button is shown).
    fn certificate_fix(&self) -> Option<&CertificateFix> {
        self.error.as_ref().and_then(|error| error.fix.as_ref())
    }

    /// Puts the cursor in the User name field, to type it.
    fn type_username(&mut self, pending_focus: &mut Option<FocusHandle>, cx: &mut Context<Nimbra>) {
        let focus = self.username.read(cx).focus_handle(cx);
        // The window the form is in takes it (see `focus`).
        if self.in_settings {
            self.focus = Some(focus);
        } else {
            *pending_focus = Some(focus);
        }
    }

    /// Puts the keyboard in the password field, its text selected to type over.
    fn retype_password(
        &mut self,
        pending_focus: &mut Option<FocusHandle>,
        cx: &mut Context<Nimbra>,
    ) {
        self.password
            .update(cx, |input, cx| input.select_all_text(cx));
        let focus = self.password.read(cx).focus_handle(cx);
        // The window the form is in takes it (see `focus`).
        if self.in_settings {
            self.focus = Some(focus);
        } else {
            *pending_focus = Some(focus);
        }
    }
}

/// Puts servers in the sheet's fields.
fn fill(sheet: &mut AccountSheet, servers: &Servers, cx: &mut Context<Nimbra>) {
    sheet.imap_security = servers.imap.security;
    sheet.smtp_security = servers.smtp.security;
    sheet.certificates = (
        servers.imap.certificate.clone(),
        servers.smtp.certificate.clone(),
    );
    for (input, text) in [
        (&sheet.username, servers.username.clone()),
        (&sheet.imap_host, servers.imap.host.clone()),
        (&sheet.imap_port, servers.imap.port.to_string()),
        (&sheet.smtp_host, servers.smtp.host.clone()),
        (&sheet.smtp_port, servers.smtp.port.to_string()),
    ] {
        input.update(cx, |input, cx| input.set(text, usize::MAX, cx));
    }
}

/// The servers typed in the sheet, checked.
fn typed_servers(sheet: &AccountSheet, cx: &mut Context<Nimbra>) -> anyhow::Result<Servers> {
    let port = |input: &Entity<TextInput>, which: &str| -> anyhow::Result<u16> {
        input
            .read(cx)
            .text()
            .trim()
            .parse::<u16>()
            .ok()
            .filter(|p| *p > 0)
            .ok_or_else(|| anyhow::anyhow!(t!("accounts-port-number", which = which).to_string()))
    };
    let trusting = |server: Server, certificate: &Option<String>| match certificate {
        Some(fingerprint) => server.trusting(fingerprint),
        None => server,
    };
    let servers = Servers {
        username: sheet.username.read(cx).text().trim().to_string(),
        imap: trusting(
            Server::new(
                &sheet.imap_host.read(cx).text(),
                port(&sheet.imap_port, "incoming")?,
                sheet.imap_security,
            ),
            &sheet.certificates.0,
        ),
        smtp: trusting(
            Server::new(
                &sheet.smtp_host.read(cx).text(),
                port(&sheet.smtp_port, "outgoing")?,
                sheet.smtp_security,
            ),
            &sheet.certificates.1,
        ),
    };
    servers.check()?;
    Ok(servers)
}

/// Saves an account's sign-in in the keychain, and forgets whichever it signed in with
/// before. Blocking: macOS may ask first.
fn save_credential(
    id: &str,
    credential: Credential,
) -> Result<(Credential, Option<String>), SharedString> {
    match credential {
        Credential::Password(password) => {
            crate::servers::store_password(id, &password)
                .map_err(|error| SharedString::from(format!("{error:#}")))?;
            crate::microsoft::forget_refresh_token(id);
            Ok((Credential::Password(password), None))
        }
        Credential::Microsoft(tokens) => {
            let saved = tokens
                .saved_as(id)
                .map_err(|error| SharedString::from(format!("{error:#}")))?;
            crate::servers::forget_password(id);
            Ok((
                Credential::Microsoft(Arc::new(saved)),
                Some(crate::microsoft::PROVIDER.to_string()),
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::imap_mail::ServerSaid;

    fn refusal(said: &str) -> anyhow::Error {
        anyhow::anyhow!(mail::SignedOut {
            account: String::new(),
        })
        .context(ServerSaid(said.into()))
    }

    #[test]
    fn a_google_address_with_no_password_goes_to_google_and_microsofts_to_microsoft() {
        for email in ["jo@gmail.com", "Jo@GoogleMail.com"] {
            assert!(matches!(find_and_check(email, "", None), Checked::Google));
        }
        assert!(matches!(
            find_and_check("jo@outlook.com", "", None),
            Checked::OAuth("Microsoft")
        ));
    }

    #[test]
    fn a_google_address_with_no_password_asks_for_an_app_password_while_sign_in_is_closed() {
        assert!(google_without_password(true, true).is_ok());
        let closed = google_without_password(false, true).unwrap_err();
        assert_eq!(closed.app_password, Some(AppPasswordProvider::Google));
        assert!(closed.text.contains("app password"));
        // Not set up (a copy built without Google's client): the password, plainly.
        let missing = google_without_password(true, false).unwrap_err();
        assert_eq!(missing.app_password, None);
    }

    #[test]
    fn a_pasted_line_break_alone_is_no_password() {
        let gmail = crate::servers::gmail("jo@gmail.com");
        assert!(matches!(
            find_and_check("jo@gmail.com", " \r\n", Some(gmail)),
            Checked::NoPassword
        ));
    }

    /// A refusal from `provider`'s IMAP and SMTP servers, as the engine gives them.
    fn wants_app_password(provider: AppPasswordProvider, said: &str) -> [anyhow::Error; 2] {
        let needs = mail::NeedsAppPassword(provider);
        [
            refusal(said).context(needs),
            anyhow::Error::from(crate::smtp::AuthFailed).context(needs),
        ]
    }

    #[test]
    fn google_asking_for_an_app_password_says_so_in_its_own_words() {
        let said = "Application-specific password required (Failure)";
        for error in wants_app_password(AppPasswordProvider::Google, said) {
            assert!(refused(&error));
            assert_eq!(app_password(&error), Some(AppPasswordProvider::Google));
            assert_eq!(
                explain(&error, "incoming", true),
                "Use an app password from your Google Account, not your Google password."
            );
        }
    }

    #[test]
    fn yahoo_and_aol_say_to_make_an_app_password() {
        let said = "LOGIN failed";
        for error in wants_app_password(AppPasswordProvider::Yahoo, said) {
            assert!(refused(&error));
            assert_eq!(app_password(&error), Some(AppPasswordProvider::Yahoo));
            assert_eq!(
                explain(&error, "incoming", false),
                "Yahoo takes only an app password here, not your Yahoo password. Make one in Yahoo’s Account security settings and paste it in."
            );
        }
        for error in wants_app_password(AppPasswordProvider::Aol, said) {
            assert!(refused(&error));
            assert_eq!(app_password(&error), Some(AppPasswordProvider::Aol));
            assert_eq!(
                explain(&error, "outgoing", false),
                "AOL takes only an app password here, not your AOL password. Make one in AOL’s Account security settings and paste it in."
            );
        }
    }

    #[test]
    fn an_icloud_custom_domain_is_asked_for_its_icloud_address() {
        let servers = |username: &str| Servers {
            username: username.into(),
            imap: Server::new("imap.mail.me.com", 993, Security::Tls),
            smtp: Server::new("smtp.mail.me.com", 587, Security::StartTls),
        };
        let check = |email: &str, username: &str, provider| {
            let error = wants_app_password(provider, "Authentication Failed")
                .into_iter()
                .next()
                .unwrap();
            match failed(email, servers(username), &error, "incoming") {
                Checked::Failed {
                    why,
                    ask_username,
                    refused,
                    app_password,
                    ..
                } => {
                    assert!(refused);
                    assert_eq!(app_password, Some(provider));
                    (ask_username, why)
                }
                _ => panic!("a refused sign-in fails"),
            }
        };
        let apple = AppPasswordProvider::Apple;
        // The custom domain's address, or the part before its @ (as ISPDB has it).
        for username in ["you@example.com", "You@Example.COM", "you", "YOU"] {
            let (ask, why) = check("you@example.com", username, apple);
            assert!(ask, "{username}");
            assert_eq!(why, icloud_custom_domain());
        }
        // Another name typed for it (an iCloud address, a short name): the password.
        for username in ["you@icloud.com", "johnappleseed"] {
            let (ask, why) = check("you@example.com", username, apple);
            assert!(!ask, "{username}");
            assert!(why.starts_with("iCloud takes only an app-specific password"));
        }
        // An iCloud address of its own, whole or short: the password.
        for (email, username) in [("you@icloud.com", "you@icloud.com"), ("you@ME.com", "you")] {
            assert!(!check(email, username, apple).0, "{email}");
        }
        // Another provider's refusal never asks for an iCloud address.
        assert!(
            !check(
                "you@example.com",
                "you@example.com",
                AppPasswordProvider::Yahoo
            )
            .0
        );
    }

    #[test]
    fn icloud_says_to_make_an_app_specific_password() {
        for error in wants_app_password(AppPasswordProvider::Apple, "Authentication Failed") {
            assert!(refused(&error));
            assert_eq!(app_password(&error), Some(AppPasswordProvider::Apple));
            assert_eq!(
                explain(&error, "incoming", false),
                "iCloud takes only an app-specific password here, not your Apple Account password. Make one at account.apple.com, under Sign-In and Security, and paste it in."
            );
        }
    }

    #[test]
    fn help_opens_at_the_section_for_the_address() {
        let page = "https://nimbra.me/help/app-passwords";
        assert_eq!(help_for("ana@iCloud.com ", false), format!("{page}#icloud"));
        assert_eq!(help_for("ana@me.com", false), format!("{page}#icloud"));
        assert_eq!(help_for("ana@yahoo.co.uk", false), format!("{page}#yahoo"));
        assert_eq!(help_for("ana@aol.com", false), format!("{page}#aol"));
        assert_eq!(help_for("ana@gmail.com", false), format!("{page}#gmail"));
        assert_eq!(
            help_for("ana@fastmail.com", false),
            format!("{page}#fastmail")
        );
        assert_eq!(
            help_for("ana@example.com", true),
            format!("{page}#fastmail")
        );
        // Not a provider the page covers, or not an address yet: the top of the page.
        assert_eq!(help_for("ana@example.com", false), page);
        assert_eq!(help_for("", false), page);
    }

    #[test]
    fn the_help_opens_at_the_providers_part() {
        assert_eq!(
            app_password_help(AppPasswordProvider::Google),
            "https://nimbra.me/help/app-passwords#gmail"
        );
        assert_eq!(
            app_password_help(AppPasswordProvider::Yahoo),
            "https://nimbra.me/help/app-passwords#yahoo"
        );
        assert_eq!(
            app_password_help(AppPasswordProvider::Aol),
            "https://nimbra.me/help/app-passwords#aol"
        );
    }

    #[test]
    fn googles_and_apples_buttons_go_to_their_pages_and_the_others_to_the_steps() {
        assert_eq!(
            app_password_action(AppPasswordProvider::Google),
            (
                "Make an app password".into(),
                GOOGLE_APP_PASSWORDS.to_string()
            )
        );
        assert_eq!(
            app_password_action(AppPasswordProvider::Apple),
            (
                "Make an app-specific password".into(),
                "https://account.apple.com".to_string()
            )
        );
        assert!(use_app_password(AppPasswordProvider::Apple).contains("app-specific password"));
        assert_eq!(
            app_password_action(AppPasswordProvider::Yahoo),
            (
                "Step by step".into(),
                app_password_help(AppPasswordProvider::Yahoo)
            )
        );
        assert_eq!(
            app_password_action(AppPasswordProvider::Aol),
            (
                "Step by step".into(),
                app_password_help(AppPasswordProvider::Aol)
            )
        );
    }

    #[test]
    fn a_refusal_for_another_reason_has_no_app_password_button() {
        assert_eq!(app_password(&refusal("Invalid credentials")), None);
        assert_eq!(app_password(&anyhow::Error::from(mail::Offline)), None);
    }

    #[test]
    fn a_wrong_app_password_is_refused_without_gmails_words() {
        let why = explain(&refusal("Invalid credentials (Failure)"), "incoming", true);
        assert!(
            why.starts_with("The incoming (IMAP) server did not take that password."),
            "{why}"
        );
        assert!(!why.contains("Invalid credentials"), "{why}");
        // Another provider's reason is what tells someone what to do.
        let why = explain(&refusal("Enable IMAP first"), "incoming", false);
        assert!(why.contains("“Enable IMAP first”"), "{why}");
    }

    #[test]
    fn an_unreachable_server_is_not_a_refused_password() {
        let error = anyhow::Error::from(mail::Offline);
        assert!(!refused(&error));
        assert_eq!(
            explain(&error, "outgoing", true),
            "The outgoing (SMTP) server could not be reached. Check its name and port."
        );
    }

    #[test]
    fn an_address_already_here_is_refused_however_it_signs_in() {
        let account = |id: &str, email: &str, servers: Option<Servers>| AccountRef {
            nickname: String::new(),
            color: None,
            id: id.into(),
            email: email.into(),
            name: String::new(),
            servers,
            oauth: None,
            aliases: Vec::new(),
            jmap: None,
            own: Default::default(),
        };
        let accounts = [
            // An old install's first account, Gmail's, has no id of its own.
            account("", "first@example.com", None),
            account("g1", "jo@example.com", None),
            account(
                "i1",
                "ana@example.com",
                Some(crate::servers::gmail("ana@example.com")),
            ),
        ];
        let google = Some("That address is already in Nimbra, with Google.".into());
        assert_eq!(already_here(&accounts, "first@example.com"), google);
        assert_eq!(already_here(&accounts, " JO@example.com "), google);
        assert_eq!(
            already_here(&accounts, "Ana@Example.com"),
            Some("That account is already in Nimbra.".into())
        );
        assert_eq!(already_here(&accounts, "new@example.com"), None);
        // A JMAP account has no servers either, but it is not Google's.
        let mut fastmail = account("j1", "jo@fastmail.com", None);
        fastmail.jmap = Some(fastmail_session());
        assert_eq!(
            already_here(&[fastmail], "Jo@Fastmail.com"),
            Some("That account is already in Nimbra.".into())
        );
    }

    fn fastmail_session() -> crate::jmap::Server {
        crate::jmap::Server {
            login: None,
            session_url: "https://api.fastmail.com/jmap/session".into(),
            username: "jo@fastmail.com".into(),
        }
    }

    #[test]
    fn a_fastmail_address_with_no_password_takes_an_api_token() {
        // Fastmail's own domains are known without asking the network.
        for email in ["jo@fastmail.com", "Jo@FastMail.fm"] {
            assert!(
                matches!(
                    find_and_check(email, " ", None),
                    Checked::Jmap { fastmail: true }
                ),
                "{email}"
            );
        }
    }

    #[test]
    fn a_fingerprint_reads_as_certificate_viewers_show_it() {
        assert_eq!(grouped("af5dff95"), "AF:5D:FF:95");
    }

    #[test]
    fn a_program_on_this_computer_with_its_own_certificate_offers_to_trust_it() {
        let servers = Servers {
            username: "me@proton.me".into(),
            imap: Server::new("127.0.0.1", 1143, Security::StartTls),
            smtp: Server::new("127.0.0.1", 1025, Security::StartTls),
        };
        let problem = anyhow::Error::new(crate::tls::CertificateProblem::Local {
            host: "127.0.0.1".into(),
            fingerprint: "af5dff95".into(),
        });
        let Checked::Failed { fix, why, .. } =
            failed("me@proton.me", servers, &problem, "outgoing")
        else {
            panic!("not a failure");
        };
        assert_eq!(
            fix,
            Some(CertificateFix::Trust {
                incoming: false,
                host: "127.0.0.1".into(),
                fingerprint: "af5dff95".into(),
            })
        );
        assert!(why.contains("AF:5D:FF:95"), "{why}");
        assert!(why.contains("outgoing (SMTP)"), "{why}");
    }

    #[test]
    fn typed_servers_never_turn_into_jmap() {
        // Fastmail over IMAP, with its servers typed in, stays IMAP: it asks for the
        // password, as for any other server.
        let servers = Servers {
            username: "jo@fastmail.com".into(),
            imap: Server::new("imap.fastmail.com", 993, Security::Tls),
            smtp: Server::new("smtp.fastmail.com", 465, Security::Tls),
        };
        assert!(matches!(
            find_and_check("jo@fastmail.com", "", Some(servers)),
            Checked::NoPassword
        ));
    }

    #[test]
    fn a_refused_token_says_what_to_do_and_an_unreachable_server_says_so() {
        let refused = anyhow::anyhow!(crate::jmap::Refused("That token cannot send mail.".into()));
        assert_eq!(explain_jmap(&refused), "That token cannot send mail.");
        assert_eq!(
            explain_jmap(&anyhow::Error::from(mail::Offline)),
            "The server could not be reached. Check the connection and try again."
        );
        assert!(matches!(
            check_jmap("jo@fastmail.com", None, true, "  "),
            JmapChecked::Failed(_)
        ));
        assert!(matches!(
            check_jmap("jo@example.org", None, false, ""),
            JmapChecked::Failed(_)
        ));
    }
}

/// Against the local test servers (see `imap_mail::live`): `cargo test -- --ignored live`.
#[cfg(test)]
mod live {
    use super::*;

    fn local() -> Servers {
        Servers {
            username: "sheet@example.org".into(),
            imap: Server::new("localhost", 10993, Security::Tls),
            smtp: Server::new("localhost", 10587, Security::StartTls),
        }
    }

    #[test]
    #[ignore]
    fn live_the_sheet_checks_both_servers() {
        assert!(matches!(
            find_and_check("sheet@example.org", "pass", Some(local())),
            Checked::Works(_, _)
        ));
        match find_and_check("sheet@example.org", "wrong", Some(local())) {
            Checked::Failed { why, refused, .. } => {
                assert!(
                    refused && why.contains("did not take that password"),
                    "{why}"
                )
            }
            _ => panic!("a wrong password must not be kept"),
        }
        let mut closed = local();
        closed.imap.port = 1;
        match find_and_check("sheet@example.org", "pass", Some(closed)) {
            Checked::Failed { why, refused, .. } => {
                assert!(!refused && why.contains("could not be reached"), "{why}")
            }
            _ => panic!("an unreachable server must not be kept"),
        }
    }
}
