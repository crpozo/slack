use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    AppContext as _, Context, Entity, EventEmitter, FontWeight, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, StatefulInteractiveElement as _, Styled as _,
    Subscription, Window, div, px,
};
use gpui_base::input::{Input, InputEvent, InputState};
use slack_core::Background;
use slack_core::config::AppConfig;
use slack_core::session::Session;
use zeroize::Zeroizing;

use crate::theme::{self, color};

pub enum LoginEvent {
    /// Taken once, by whoever opens the conversations.
    SignedIn(Rc<Cell<Option<Session>>>),
}

pub struct LoginView {
    background: Background,
    config: AppConfig,
    email: Entity<InputState>,
    password: Entity<InputState>,
    busy: bool,
    error: Option<String>,
    _enter: [Subscription; 2],
}

impl EventEmitter<LoginEvent> for LoginView {}

impl LoginView {
    pub fn new(
        background: Background,
        config: AppConfig,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let email = cx.new(|cx| InputState::new(window, cx).placeholder("Email"));
        let password = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Password")
                .masked(true)
        });
        email.update(cx, |email, cx| email.focus(window, cx));
        let _enter = [&email, &password].map(|input| {
            cx.subscribe_in(input, window, |this, _, event, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.submit(window, cx);
                }
            })
        });
        Self {
            background,
            config,
            email,
            password,
            busy: false,
            error: None,
            _enter,
        }
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let email = self.email.read(cx).value().to_string();
        let password = Zeroizing::new(self.password.read(cx).unmask_value().to_string());
        if self.busy {
            return;
        }
        if email.trim().is_empty() || password.is_empty() {
            self.error = Some("Enter your email and password.".into());
            cx.notify();
            return;
        }
        self.busy = true;
        self.error = None;
        cx.notify();
        let config = self.config.clone();
        let signing_in = self
            .background
            .run(async move { Session::sign_in(&config, &email, password).await });
        cx.spawn_in(window, async move |this, cx| {
            let result = signing_in.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.busy = false;
                this.password
                    .update(cx, |input, cx| input.set_value("", window, cx));
                match result {
                    Ok(Ok(session)) => {
                        cx.emit(LoginEvent::SignedIn(Rc::new(Cell::new(Some(session)))))
                    }
                    Ok(Err(err)) => this.error = Some(err.0),
                    Err(_) => this.error = Some("Couldn't sign in. Please try again.".into()),
                }
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for LoginView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let field = |id: &'static str, state: &Entity<InputState>| {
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
        };
        let label = if self.busy {
            "Signing in…"
        } else {
            "Sign in"
        };
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .w(px(320.))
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
                            .pb_2()
                            .text_center()
                            .text_size(px(22.))
                            .font_weight(FontWeight::BOLD)
                            .text_color(color(theme::STRONG))
                            .child("MindfulTech Slack"),
                    )
                    .child(field("email", &self.email))
                    .child(field("password", &self.password))
                    .children(self.error.clone().map(|error| {
                        div()
                            .text_sm()
                            .text_color(color(theme::DANGER))
                            .child(error)
                    }))
                    .child(
                        super::button("sign-in", label)
                            .text_center()
                            .opacity(if self.busy { 0.6 } else { 1. })
                            .on_click(cx.listener(|this, _, window, cx| this.submit(window, cx))),
                    )
                    .child(
                        div()
                            .id("forgot")
                            .text_sm()
                            .cursor_pointer()
                            .text_color(color(theme::MUTED))
                            .child("Forgot password? Reset it in the browser.")
                            .on_click(|_, _, cx| super::open_link(super::SITE, cx)),
                    ),
            )
    }
}
