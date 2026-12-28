//! A password of the Vault: hidden, with what reveals it and what copies it; and the card of a
//! shared secret in the chat, which is made of it (the web's `VaultSecretCard.tsx`).

use std::time::Duration;

use gpui::{
    AppContext as _, Context, Div, Entity, EventEmitter, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _,
    Subscription, Task, Window, div, px,
};
use slack_core::apps::vault::{SHOWN_SECONDS, Why};
use zeroize::Zeroizing;

use super::lock::{Lock, LockEvent};
use super::pin::{PinPrompt, PromptEvent};
use super::{ask_in, clipboard};
use crate::apps::{AppEvent, Host};
use crate::assets::{Icon, icon};
use crate::theme::{self, color, tint};
use crate::ui::{kit, open_link, when};

const HIDDEN: &str = "••••••••••";
/// How long a copied one says so.
const COPIED: Duration = Duration::from_millis(1500);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Wish {
    Reveal,
    Copy,
}

struct Shown {
    /// The only copy of this app's own; what is drawn lasts as long as its frame.
    text: Zeroizing<String>,
    _goes: Task<()>,
    _hidden: Subscription,
}

/// Both ask the server, which writes it down, and both need the Vault open: if it isn't, the
/// PIN is asked for here. A revealed one hides by itself after a while, when the window does,
/// when the Vault closes, and with this view.
pub struct Password {
    host: Host,
    lock: Entity<Lock>,
    secret_id: String,
    name: String,
    /// In a card of the chat.
    small: bool,
    shown: Option<Shown>,
    copied: Option<Task<()>>,
    busy: bool,
    asking: Option<(Entity<PinPrompt>, Subscription)>,
    _closing: Subscription,
}

impl EventEmitter<AppEvent> for Password {}

impl Password {
    pub fn new(
        host: Host,
        secret_id: String,
        name: String,
        small: bool,
        cx: &mut Context<Self>,
    ) -> Self {
        let lock = Lock::of(&host, cx);
        let _closing = cx.subscribe(&lock, |this, _, event, cx| {
            if matches!(event, LockEvent::Closed) {
                this.hide(cx);
            }
        });
        Self {
            host,
            lock,
            secret_id,
            name,
            small,
            shown: None,
            copied: None,
            busy: false,
            asking: None,
            _closing,
        }
    }

    /// It was renamed.
    pub fn rename(&mut self, name: &str) {
        if self.name != name {
            self.name = name.to_owned();
        }
    }

    /// `false`: it wasn't on screen.
    pub fn hide(&mut self, cx: &mut Context<Self>) -> bool {
        let shown = self.shown.take().is_some();
        if shown {
            cx.notify();
        }
        shown
    }

    fn act(&mut self, wish: Wish, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        if let Some(shown) = &self.shown {
            // It is here: nothing to ask.
            let text = shown.text.clone();
            return match wish {
                Wish::Reveal => drop(self.hide(cx)),
                Wish::Copy => self.copy(&text, window, cx),
            };
        }
        let Some(open) = self.lock.update(cx, |lock, cx| lock.unlocked(cx)) else {
            return self.ask_pin(wish, window, cx);
        };
        self.busy = true;
        cx.notify();
        let (api, id) = (self.host.api.clone(), self.secret_id.clone());
        let work = async move { api.vault_reveal(&id, &open).await };
        ask_in(
            &self.host,
            work,
            window,
            cx,
            move |this, answer, window, cx| {
                this.busy = false;
                cx.notify();
                match answer {
                    Ok(password) if wish == Wish::Reveal => this.show(password, window, cx),
                    Ok(password) => this.copy(&password, window, cx),
                    Err(no) if no.why == Some(Why::VaultLocked) => {
                        this.lock.update(cx, |lock, cx| lock.close(cx));
                        this.ask_pin(wish, window, cx);
                    }
                    Err(no) => cx.emit(AppEvent::Toast(no.says(when::time_of))),
                }
            },
        );
    }

    fn ask_pin(&mut self, wish: Wish, window: &mut Window, cx: &mut Context<Self>) {
        let title = match wish {
            Wish::Reveal => format!("Reveal {}", self.name),
            Wish::Copy => format!("Copy {}", self.name),
        };
        let (host, lock) = (self.host.clone(), self.lock.clone());
        let prompt = cx.new(|cx| PinPrompt::new(host, lock, title, window, cx));
        let events = cx.subscribe_in(&prompt, window, move |this, _, event, window, cx| {
            this.asking = None;
            cx.notify();
            if matches!(event, PromptEvent::Opened) {
                this.act(wish, window, cx);
            }
        });
        self.asking = Some((prompt, events));
        cx.notify();
    }

    fn show(&mut self, text: Zeroizing<String>, window: &mut Window, cx: &mut Context<Self>) {
        let _goes = cx.spawn(async move |this, cx| {
            let time = Duration::from_secs(SHOWN_SECONDS);
            cx.background_executor().timer(time).await;
            let _ = this.update(cx, |this, cx| this.hide(cx));
        });
        let _hidden = cx.observe_window_visibility(window, |this, visibility, _, cx| {
            if !visibility.is_visible() {
                this.hide(cx);
            }
        });
        self.shown = Some(Shown {
            text,
            _goes,
            _hidden,
        });
        cx.notify();
    }

    fn copy(&mut self, text: &str, window: &Window, cx: &mut Context<Self>) {
        let name = &self.name;
        let says = match clipboard::copy(text, window, cx) {
            true => {
                self.copied = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(COPIED).await;
                    let _ = this.update(cx, |this, cx| {
                        this.copied = None;
                        cx.notify();
                    });
                }));
                format!(
                    "Copied the {name} password · cleared from the clipboard in {SHOWN_SECONDS} s"
                )
            }
            false => "Couldn't copy the password".to_owned(),
        };
        cx.emit(AppEvent::Toast(says));
        cx.notify();
    }
}

impl Render for Password {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let text = div()
            .min_w_0()
            .font_family("Consolas")
            .text_color(color(theme::MUTED));
        let text = match &self.shown {
            Some(shown) => text
                .text_color(color(theme::TEXT))
                .text_size(px(12.))
                .line_height(px(14.))
                .line_clamp(3)
                .child(SharedString::from(shown.text.as_str())),
            None => text.text_size(px(13.)).truncate().child(HIDDEN),
        };
        let text = match self.small {
            true => text.max_w(px(220.)),
            false => text
                .flex_1()
                .px(px(10.))
                .py(px(6.))
                .rounded_md()
                .border_1()
                .border_color(color(theme::BORDER))
                .bg(color(theme::BACKGROUND)),
        };
        let (eye, says) = match self.shown {
            None => (Icon::Eye, "Reveal"),
            Some(_) => (Icon::EyeOff, "Hide"),
        };
        div()
            .w_full()
            .min_w_0()
            .flex()
            .items_center()
            .gap_1()
            .opacity(if self.busy { 0.6 } else { 1. })
            .child(text)
            .child(
                kit::tool("reveal", eye, says).on_click(
                    cx.listener(|this, _, window, cx| this.act(Wish::Reveal, window, cx)),
                ),
            )
            .child(
                copier("copy", self.copied.is_some(), "Copy to clipboard")
                    .on_click(cx.listener(|this, _, window, cx| this.act(Wish::Copy, window, cx))),
            )
            .children(
                self.asking
                    .as_ref()
                    .map(|(prompt, _)| kit::over(prompt.clone(), window)),
            )
    }
}

/// What copies something; for a moment, that it did.
fn copier(id: &'static str, copied: bool, says: &'static str) -> gpui::Stateful<Div> {
    match copied {
        // `tool` draws its icon in grey.
        true => div()
            .id(id)
            .flex_none()
            .size(px(30.))
            .flex()
            .items_center()
            .justify_center()
            .child(icon(Icon::Check, 16.).text_color(color(theme::ONLINE))),
        false => kit::tool(id, Icon::Copy, says),
    }
}

// --- In the chat -------------------------------------------------------------------------

/// A shared secret in a conversation: its name, and the user and the password, both hidden.
/// The user came with the message and needs no PIN; the password is the Vault's.
pub struct SecretCard {
    name: String,
    username: Option<String>,
    website: Option<String>,
    mine: bool,
    user_shown: bool,
    user_copied: Option<Task<()>>,
    password: Entity<Password>,
    _says: Subscription,
}

impl EventEmitter<AppEvent> for SecretCard {}

impl SecretCard {
    /// `mine`: this person shared it.
    #[allow(dead_code)] // Until the chat draws its cards with it.
    pub fn new(
        host: Host,
        secret_id: String,
        name: String,
        username: Option<String>,
        website: Option<String>,
        mine: bool,
        cx: &mut Context<Self>,
    ) -> Self {
        let password = cx.new(|cx| Password::new(host, secret_id, name.clone(), true, cx));
        let _says = cx.subscribe(&password, |_, _, event: &AppEvent, cx| {
            cx.emit(event.clone());
        });
        Self {
            name,
            username,
            website,
            mine,
            user_shown: false,
            user_copied: None,
            password,
            _says,
        }
    }

    fn copy_user(&mut self, cx: &mut Context<Self>) {
        let Some(username) = &self.username else {
            return;
        };
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(username.clone()));
        self.user_copied = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(COPIED).await;
            let _ = this.update(cx, |this, cx| {
                this.user_copied = None;
                cx.notify();
            });
        }));
        cx.emit(AppEvent::Toast(format!(
            "Copied the {} username",
            self.name
        )));
        cx.notify();
    }

    fn user(&self, username: &str, cx: &Context<Self>) -> Div {
        let text = div()
            .min_w_0()
            .max_w(px(220.))
            .truncate()
            .font_family("Consolas")
            .text_size(px(13.));
        let (text, eye, says) = match self.user_shown {
            true => (text.child(username.to_owned()), Icon::EyeOff, "Hide"),
            false => (
                text.text_color(color(theme::MUTED)).child(HIDDEN),
                Icon::Eye,
                "Reveal",
            ),
        };
        div()
            .min_w_0()
            .flex()
            .items_center()
            .gap_1()
            .child(kit::small("User"))
            .child(text)
            .child(
                kit::tool("reveal-user", eye, says).on_click(cx.listener(|this, _, _, cx| {
                    this.user_shown = !this.user_shown;
                    cx.notify();
                })),
            )
            .child(
                copier("copy-user", self.user_copied.is_some(), "Copy to clipboard")
                    .on_click(cx.listener(|this, _, _, cx| this.copy_user(cx))),
            )
    }
}

impl Render for SecretCard {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (edge, fill) = match self.mine {
            true => (tint(theme::PRIMARY, 0.3), tint(theme::PRIMARY, 0.08)),
            false => (color(theme::BORDER), color(theme::RAISED)),
        };
        let user = self.username.as_ref();
        div()
            .max_w_full()
            .px_3()
            .py_1()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_x_3()
            .gap_y_1()
            .rounded_lg()
            .border_1()
            .border_color(edge)
            .bg(fill)
            .child(
                div()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(icon(Icon::Lock, 13.).text_color(color(theme::WARNING)))
                    .child(kit::strong(self.name.clone()).max_w(px(220.)).truncate()),
            )
            .children(user.map(|username| self.user(username, cx)))
            .child(
                div()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(kit::small("Password"))
                    .child(div().min_w_0().child(self.password.clone())),
            )
            .children(self.website.clone().map(launch))
    }
}

/// Opens the secret's website, outside of the app.
pub fn launch(website: String) -> gpui::Stateful<Div> {
    div()
        .id("launch")
        .flex_none()
        .h(px(28.))
        .px(px(10.))
        .flex()
        .items_center()
        .gap(px(6.))
        .rounded_md()
        .border_1()
        .border_color(tint(theme::PRIMARY, 0.4))
        .bg(tint(theme::PRIMARY, 0.1))
        .hover(|s| s.bg(tint(theme::PRIMARY, 0.2)))
        .cursor_pointer()
        .text_size(px(12.))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_color(color(theme::ACCENT))
        .tooltip(crate::ui::tip(format!("Open {website}").into()))
        .child(icon(Icon::External, 13.).text_color(color(theme::ACCENT)))
        .child("Launch")
        .on_click(move |_, _, cx| open_link(&website, cx))
}
