//! Signing in, straight to Cognito: also the first time, with the password of an invitation,
//! and with one that was forgotten. The web's `LoginPage.tsx`.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    AnyElement, AppContext as _, Context, Entity, EventEmitter, FontWeight,
    InteractiveElement as _, IntoElement, ParentElement as _, Render,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, px,
};
use gpui_base::input::{Input, InputEvent, InputState};
use slack_core::Background;
use slack_core::config::AppConfig;
use slack_core::session::{AuthError, FirstPassword, Session, SignIn};
use zeroize::Zeroizing;

use super::kit::{link, muted, told};
use super::preferences::{problem_of, rules};
use crate::theme::{self, color};

pub enum LoginEvent {
    /// Taken once, by whoever opens the conversations.
    SignedIn(Rc<Cell<Option<Session>>>),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Step {
    SignIn,
    /// First time, with an emailed password: they choose their own.
    FirstPassword,
    /// Asking for a code.
    Forgot,
    /// The code, and another password.
    Reset,
}

impl Step {
    fn about(self) -> &'static str {
        match self {
            Self::SignIn => "Sign in with your team account",
            Self::FirstPassword => "Choose your password",
            Self::Forgot | Self::Reset => "Reset your password",
        }
    }

    fn button(self, busy: bool) -> &'static str {
        match (self, busy) {
            (Self::SignIn, false) => "Sign in",
            (Self::FirstPassword, false) => "Set password and sign in",
            (Self::Forgot, false) => "Email me a code",
            (Self::Reset, false) => "Reset password and sign in",
            (Self::SignIn | Self::FirstPassword, true) => "Signing in…",
            (Self::Forgot, true) => "Sending…",
            (Self::Reset, true) => "Resetting…",
        }
    }
}

pub struct LoginView {
    background: Background,
    config: AppConfig,
    step: Step,
    /// A first sign-in left halfway.
    first: Option<FirstPassword>,
    email: Entity<InputState>,
    password: Entity<InputState>,
    code: Entity<InputState>,
    new: Entity<InputState>,
    again: Entity<InputState>,
    shown: bool,
    busy: bool,
    error: Option<String>,
    /// Neither good nor bad: where the code went, or why it is back at the start.
    notice: Option<String>,
    _typed: [Subscription; 5],
}

impl EventEmitter<LoginEvent> for LoginView {}

impl LoginView {
    pub fn new(
        background: Background,
        config: AppConfig,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut field = |placeholder: &'static str, masked: bool| {
            cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(placeholder)
                    .masked(masked)
            })
        };
        let (email, password) = (field("Email", false), field("Password", true));
        let code = field("Code from the email", false);
        let (new, again) = (field("New password", true), field("Confirm password", true));
        email.update(cx, |email, cx| email.focus(window, cx));
        let _typed = [&email, &password, &code, &new, &again].map(|input| {
            cx.subscribe_in(input, window, |this, _, event, window, cx| match event {
                InputEvent::PressEnter { .. } => this.submit(window, cx),
                InputEvent::Change => cx.notify(),
                _ => {}
            })
        });
        Self {
            background,
            config,
            step: Step::SignIn,
            first: None,
            email,
            password,
            code,
            new,
            again,
            shown: false,
            busy: false,
            error: None,
            notice: None,
            _typed,
        }
    }

    fn go(
        &mut self,
        step: Step,
        notice: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.step = step;
        self.error = None;
        self.notice = notice;
        for input in [&self.password, &self.code, &self.new, &self.again] {
            input.update(cx, |input, cx| input.set_value("", window, cx));
        }
        let first = match step {
            Step::SignIn if !self.email.read(cx).value().is_empty() => &self.password,
            Step::SignIn | Step::Forgot => &self.email,
            Step::FirstPassword => &self.new,
            Step::Reset => &self.code,
        };
        first.update(cx, |input, cx| input.focus(window, cx));
        cx.notify();
    }

    fn secret(input: &Entity<InputState>, cx: &Context<Self>) -> Zeroizing<String> {
        Zeroizing::new(input.read(cx).unmask_value().to_string())
    }

    /// What is missing, or wrong, to go on.
    fn problem(&self, cx: &Context<Self>) -> Option<&'static str> {
        let empty = |input: &Entity<InputState>| input.read(cx).value().trim().is_empty();
        let new = || {
            problem_of(
                &Self::secret(&self.new, cx),
                &Self::secret(&self.again, cx),
                "",
            )
        };
        match self.step {
            Step::SignIn if empty(&self.email) || Self::secret(&self.password, cx).is_empty() => {
                Some("Enter your email and password.")
            }
            Step::Forgot if empty(&self.email) => Some("Enter your email."),
            Step::Reset if empty(&self.code) => Some("Enter the code from the email."),
            Step::FirstPassword | Step::Reset => new(),
            _ => None,
        }
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        if let Some(problem) = self.problem(cx) {
            self.error = Some(problem.into());
            return cx.notify();
        }
        let (config, email) = (
            self.config.clone(),
            self.email.read(cx).value().trim().to_owned(),
        );
        match self.step {
            Step::SignIn => {
                let password = Self::secret(&self.password, cx);
                self.run(
                    async move { Session::sign_in(&config, &email, password).await },
                    window,
                    cx,
                    Self::got,
                );
            }
            Step::Reset => {
                let password = Self::secret(&self.new, cx);
                let code = self.code.read(cx).value().to_string();
                self.run(
                    async move { Session::reset_password(&config, &email, &code, password).await },
                    window,
                    cx,
                    Self::got,
                );
            }
            Step::FirstPassword => {
                let Some(first) = self.first.take() else {
                    return self.go(Step::SignIn, None, window, cx);
                };
                let password = Self::secret(&self.new, cx);
                self.run(
                    async move { first.choose(password).await },
                    window,
                    cx,
                    |this, chosen, window, cx| match chosen {
                        Ok(session) => this.enter(session, cx),
                        Err((err, Some(first))) => {
                            this.first = Some(first);
                            this.error = Some(err.0);
                        }
                        Err((err, None)) => this.go(Step::SignIn, Some(err.0), window, cx),
                    },
                );
            }
            Step::Forgot => self.send_code(window, cx),
        }
    }

    fn send_code(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (config, email) = (
            self.config.clone(),
            self.email.read(cx).value().trim().to_owned(),
        );
        let to = email.clone();
        self.run(
            async move { Session::send_code(&config, &to).await },
            window,
            cx,
            move |this, sent, window, cx| match sent {
                Ok(place) => {
                    let notice = match place {
                        Some(place) => {
                            format!("If {email} has an account, we sent a code to {place}.")
                        }
                        None => format!("If {email} has an account, we sent it a code."),
                    };
                    this.go(Step::Reset, Some(notice), window, cx);
                }
                Err(err) => this.error = Some(err.0),
            },
        );
    }

    fn run<T: Send + 'static>(
        &mut self,
        work: impl Future<Output = T> + Send + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, T, &mut Window, &mut Context<Self>) + 'static,
    ) {
        self.busy = true;
        self.error = None;
        cx.notify();
        let work = self.background.run(work);
        cx.spawn_in(window, async move |this, cx| {
            let done = work.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.busy = false;
                if let Ok(done) = done {
                    then(this, done, window, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn got(
        &mut self,
        result: Result<SignIn, AuthError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match result {
            Ok(SignIn::Done(session)) => self.enter(session, cx),
            Ok(SignIn::NewPassword(first)) => {
                self.first = Some(first);
                self.go(Step::FirstPassword, None, window, cx);
            }
            Err(err) => {
                self.error = Some(err.0);
                self.password
                    .update(cx, |input, cx| input.set_value("", window, cx));
            }
        }
    }

    fn enter(&mut self, session: Session, cx: &mut Context<Self>) {
        cx.emit(LoginEvent::SignedIn(Rc::new(Cell::new(Some(session)))));
    }

    // --- Drawing -------------------------------------------------------------------------

    fn field(id: &'static str, state: &Entity<InputState>) -> AnyElement {
        let focus = state.clone();
        div()
            .id(id)
            .w_full()
            .px_3()
            .py_2()
            .rounded_md()
            .border_1()
            .border_color(color(theme::BORDER))
            .bg(color(theme::RAISED))
            .on_click(move |_, window, cx| {
                focus.update(cx, |state, cx| state.focus(window, cx));
            })
            .child(Input::new(state))
            .into_any_element()
    }

    fn fields(&self, cx: &Context<Self>) -> Vec<AnyElement> {
        let choosing = || {
            let shown = self.shown;
            let show = link("show", if shown { "Hide them" } else { "Show them" })
                .text_size(px(12.))
                .on_click(cx.listener(|this, _, window, cx| {
                    this.shown = !this.shown;
                    let masked = !this.shown;
                    for input in [&this.new, &this.again] {
                        input.update(cx, |input, cx| input.set_masked(masked, window, cx));
                    }
                    cx.notify();
                }));
            let (new, again) = (Self::secret(&self.new, cx), Self::secret(&self.again, cx));
            [
                Self::field("new", &self.new),
                Self::field("again", &self.again),
                show.into_any_element(),
                rules(&new, &again).into_any_element(),
            ]
        };
        let says = |text: &'static str| muted(text).text_sm().into_any_element();
        match self.step {
            Step::SignIn => vec![
                Self::field("email", &self.email),
                Self::field("password", &self.password),
            ],
            Step::Forgot => vec![
                says("Enter your email and we'll send you a code to choose a new password."),
                Self::field("email", &self.email),
            ],
            Step::FirstPassword => std::iter::once(says(
                "Welcome! You signed in with a temporary password. Choose your own to finish.",
            ))
            .chain(choosing())
            .collect(),
            Step::Reset => std::iter::once(Self::field("code", &self.code))
                .chain(choosing())
                .collect(),
        }
    }

    fn ways_out(&self, cx: &Context<Self>) -> AnyElement {
        let row = div().flex().justify_between().text_sm();
        if self.step == Step::SignIn {
            return row
                .child(link("forgot", "Forgot password?").on_click(
                    cx.listener(|this, _, window, cx| this.go(Step::Forgot, None, window, cx)),
                ))
                .into_any_element();
        }
        row.child(
            link("back", "Back to sign in").on_click(cx.listener(|this, _, window, cx| {
                this.first = None;
                this.go(Step::SignIn, None, window, cx)
            })),
        )
        .children((self.step == Step::Reset).then(|| {
            link("resend", "Send a new code").on_click(cx.listener(|this, _, window, cx| {
                if !this.busy {
                    this.send_code(window, cx);
                }
            }))
        }))
        .into_any_element()
    }
}

impl Render for LoginView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let off = self.busy || self.problem(cx).is_some();
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .w(px(340.))
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(
                        div()
                            .flex()
                            .justify_center()
                            .child(gpui::img(crate::assets::LOGO).size(px(72.))),
                    )
                    .child(
                        div()
                            .text_center()
                            .text_size(px(22.))
                            .font_weight(FontWeight::BOLD)
                            .text_color(color(theme::STRONG))
                            .child("MindfulTech Slack"),
                    )
                    .child(muted(self.step.about()).pb_2().text_center().text_sm())
                    .children(self.notice.clone().map(|text| told(text, true).text_sm()))
                    .children(self.fields(cx))
                    .children(self.error.clone().map(|text| told(text, false).text_sm()))
                    .child(
                        super::button("sign-in", self.step.button(self.busy))
                            .text_center()
                            .opacity(if off { 0.6 } else { 1. })
                            .on_click(cx.listener(|this, _, window, cx| this.submit(window, cx))),
                    )
                    .child(self.ways_out(cx)),
            )
    }
}
