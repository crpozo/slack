//! What the composer's "Compartir del Vault" opens (the web's `VaultTagPicker.tsx`): one of
//! this person's secrets, for everyone in the conversation, with a card there that opens it.

use gpui::{
    AnyElement, AppContext as _, Context, Entity, EventEmitter, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, ScrollHandle, StatefulInteractiveElement as _,
    Styled as _, Subscription, Window, div, px,
};
use gpui_base::input::{InputEvent, InputState};
use slack_core::api::normalize_for_search;
use slack_core::apps::vault::{Secret, Unlocked, Why};

use super::ask;
use super::lock::{Lock, LockEvent};
use super::pin::{PinPrompt, PromptEvent};
use crate::apps::{AppEvent, Host};
use crate::assets::{Icon, icon};
use crate::theme::{self, color};
use crate::ui::kit;

pub struct ShareFromVault {
    host: Host,
    lock: Entity<Lock>,
    channel_id: String,
    /// The PIN first, while the Vault is closed.
    prompt: Option<(Entity<PinPrompt>, Subscription)>,
    /// `None`: on their way.
    secrets: Option<Vec<Secret>>,
    query: Entity<InputState>,
    /// The one being shared.
    busy: Option<String>,
    error: Option<String>,
    scroll: ScrollHandle,
    _subscriptions: [Subscription; 2],
}

impl EventEmitter<AppEvent> for ShareFromVault {}

impl crate::apps::Sheet for ShareFromVault {}

impl ShareFromVault {
    pub fn new(
        host: Host,
        channel_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let lock = Lock::of(&host, cx);
        let query = kit::input("Buscar credencial", "", window, cx);
        let _subscriptions = [
            cx.subscribe_in(&lock, window, |this, _, event, window, cx| {
                this.secrets = None;
                match event {
                    LockEvent::Opened => {
                        this.prompt = None;
                        this.query.update(cx, |query, cx| query.focus(window, cx));
                        this.start(window, cx);
                    }
                    LockEvent::Closed => this.ask_pin(window, cx),
                }
            }),
            cx.subscribe(&query, |_, _, event, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            }),
        ];
        query.update(cx, |query, cx| query.focus(window, cx));
        let mut this = Self {
            host,
            lock,
            channel_id,
            prompt: None,
            secrets: None,
            query,
            busy: None,
            error: None,
            scroll: ScrollHandle::new(),
            _subscriptions,
        };
        this.start(window, cx);
        this
    }

    /// The list, or the PIN before it.
    fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.lock.update(cx, |lock, cx| lock.unlocked(cx)) {
            Some(open) => self.load(open, cx),
            None => self.ask_pin(window, cx),
        }
    }

    fn ask_pin(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.prompt.is_some() {
            return;
        }
        let (host, lock) = (self.host.clone(), self.lock.clone());
        let title = "Abrir el Vault".to_owned();
        let prompt = cx.new(|cx| PinPrompt::new(host, lock, title, window, cx));
        let events = cx.subscribe(&prompt, |_, _, event, cx| match event {
            PromptEvent::Close => cx.emit(AppEvent::Close),
            // Its lock says so too.
            PromptEvent::Opened => {}
        });
        self.prompt = Some((prompt, events));
        cx.notify();
    }

    fn load(&mut self, open: Unlocked, cx: &mut Context<Self>) {
        self.error = None;
        cx.notify();
        let api = self.host.api.clone();
        let work = async move { api.vault_secrets(&open).await };
        ask(&self.host, work, cx, |this, answer, cx| {
            match answer {
                Ok(secrets) => this.secrets = Some(secrets),
                Err(no) if no.why == Some(Why::VaultLocked) => {
                    this.lock.update(cx, |lock, cx| lock.close(cx));
                }
                Err(no) => this.error = Some(no.message),
            }
            cx.notify();
        });
    }

    fn share(&mut self, secret: &Secret, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy.is_some() {
            return;
        }
        let Some(open) = self.lock.update(cx, |lock, cx| lock.unlocked(cx)) else {
            return self.ask_pin(window, cx);
        };
        self.busy = Some(secret.secret_id.clone());
        cx.notify();
        let (api, name) = (self.host.api.clone(), secret.name.clone());
        let (id, channel_id) = (secret.secret_id.clone(), self.channel_id.clone());
        let work = async move { api.vault_share(&id, &channel_id, &open).await };
        ask(&self.host, work, cx, move |this, answer, cx| {
            this.busy = None;
            match answer {
                Ok(_) => {
                    cx.emit(AppEvent::Toast(format!(
                        "\"{name}\" compartido aquí: los miembros pueden abrirlo desde la tarjeta."
                    )));
                    cx.emit(AppEvent::Close);
                }
                Err(no) if no.why == Some(Why::VaultLocked) => {
                    this.lock.update(cx, |lock, cx| lock.close(cx));
                }
                Err(no) => cx.emit(AppEvent::Toast(no.message)),
            }
            cx.notify();
        });
    }

    fn list(&self, cx: &Context<Self>) -> AnyElement {
        if let Some(error) = &self.error {
            return kit::told(error.clone(), false).into_any_element();
        }
        let Some(secrets) = &self.secrets else {
            return kit::muted("Cargando…").into_any_element();
        };
        let me = self.host.chat.read(cx).store.me().clone();
        let query = self.query.read(cx).value();
        let query = normalize_for_search(query.trim());
        let matches = |secret: &&Secret| {
            let optional = |text: &Option<String>| text.clone().unwrap_or_default();
            let (user, site) = (optional(&secret.username), optional(&secret.website));
            secret.is_for(&me.user_id, me.role)
                && normalize_for_search(&format!("{} {user} {site}", secret.name)).contains(&query)
        };
        let mine: Vec<&Secret> = secrets.iter().filter(matches).collect();
        if mine.is_empty() {
            return kit::muted(match query.is_empty() {
                true => "No tienes credenciales en el Vault todavía.",
                false => "Ninguna coincide.",
            })
            .into_any_element();
        }
        let rows = mine.into_iter().enumerate().map(|(ix, secret)| {
            let going = self.busy.as_ref() == Some(&secret.secret_id);
            let about = [&secret.username, &secret.website];
            let about = about.into_iter().flatten().find(|text| !text.is_empty());
            let picked = secret.clone();
            div()
                .id(("secret", ix))
                .px_3()
                .py_2()
                .flex()
                .items_center()
                .gap_3()
                .rounded_md()
                .cursor_pointer()
                .hover(|s| s.bg(color(theme::HOVER)))
                .opacity(if self.busy.is_some() && !going {
                    0.6
                } else {
                    1.
                })
                .child(icon(Icon::Key, 18.).text_color(color(theme::WARNING)))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(kit::strong(secret.name.clone()).truncate())
                        .child(
                            kit::small(about.map_or("Sin usuario", String::as_str).to_owned())
                                .truncate(),
                        ),
                )
                .child(
                    kit::strong(if going {
                        "Compartiendo…"
                    } else {
                        "Compartir"
                    })
                    .flex_none()
                    .text_size(px(12.))
                    .text_color(color(theme::ACCENT)),
                )
                .on_click(cx.listener(move |this, _, window, cx| this.share(&picked, window, cx)))
        });
        div()
            .p_1()
            .rounded_lg()
            .border_1()
            .border_color(color(theme::BORDER))
            .children(rows)
            .into_any_element()
    }
}

impl Render for ShareFromVault {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some((prompt, _)) = &self.prompt {
            return prompt.clone().into_any_element();
        }
        let body = div()
            .flex()
            .flex_col()
            .gap_3()
            .child(kit::muted(
                "Elige una credencial: los miembros de este chat podrán abrirla desde la tarjeta \
                 que se publica aquí (con su PIN del Vault).",
            ))
            .child(kit::search(&self.query))
            .child(self.list(cx));
        let buttons = vec![
            kit::quiet("share-no", "Cancelar")
                .on_click(cx.listener(|_, _, _, cx| cx.emit(AppEvent::Close)))
                .into_any_element(),
        ];
        let view = cx.weak_entity();
        kit::dialog(
            "Compartir del Vault",
            520.,
            &self.scroll,
            body,
            buttons,
            move |_, cx| {
                let _ = view.update(cx, |_, cx| cx.emit(AppEvent::Close));
            },
        )
        .into_any_element()
    }
}
