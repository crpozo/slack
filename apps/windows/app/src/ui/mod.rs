//! The window: signing in, or the conversations.

mod conversation;
mod login;
mod message;
mod sidebar;
mod when;

use std::sync::Arc;

use gpui::{
    AnyElement, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, StatefulInteractiveElement as _, StyleRefinement, Styled as _,
    Subscription, Window, div, px,
};
use slack_core::Background;
use slack_core::config::{self, AppConfig};
use slack_core::net::{Connection, Status};
use slack_core::session::{Session, TokenSource, cache};
use slack_core::store::Store;

use crate::chat::{Chat, ChatEvent};
use crate::theme::{self, color};
use conversation::ConversationView;
use login::{LoginEvent, LoginView};
use sidebar::SidebarView;

pub const SITE: &str = config::SITE;

/// Links in messages come from other people: only these leave the app.
/// (`open_url` hands Windows whatever it is given, programs included.)
pub fn open_link(url: &str, cx: &mut gpui::App) {
    let safe = ["https://", "http://", "mailto:"];
    let lower = url.trim().to_ascii_lowercase();
    if safe.iter().any(|scheme| lower.starts_with(scheme)) {
        cx.open_url(url.trim());
    }
}

enum Screen {
    /// Reading where the server is, for the first time on this computer.
    Starting,
    Unreachable,
    Login {
        login: Entity<LoginView>,
        _entered: Subscription,
    },
    Chat {
        chat: Entity<Chat>,
        sidebar: Entity<SidebarView>,
        conversation: Entity<ConversationView>,
        _events: Subscription,
    },
}

pub struct Shell {
    background: Background,
    config: Option<AppConfig>,
    session: Option<Arc<Session>>,
    screen: Screen,
    _window: [Subscription; 2],
}

impl Shell {
    pub fn new(background: Background, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut this = Self::offline(background, window, cx);
        this.start(window, cx);
        this
    }

    /// The window without a server behind it.
    pub fn offline(background: Background, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let _window = [
            cx.observe_window_activation(window, |this, window, cx| {
                let active = window.is_window_active();
                if let Screen::Chat { chat, .. } = &this.screen {
                    chat.update(cx, |chat, cx| chat.set_active(active, cx));
                }
            }),
            cx.on_app_quit(|this, cx| {
                if let Screen::Chat { chat, .. } = &this.screen {
                    chat.update(cx, |chat, _| chat.save_now());
                }
                std::future::ready(())
            }),
        ];
        Self {
            background,
            config: None,
            session: None,
            screen: Screen::Starting,
            _window,
        }
    }

    fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.screen = Screen::Starting;
        cx.notify();
        let config = self.background.run(config::load());
        cx.spawn_in(window, async move |this, cx| {
            let config = config.await;
            let _ = this.update_in(cx, |this, window, cx| match config {
                Ok(Ok(config)) => {
                    let session = if config.local {
                        Some(Session::local(&config))
                    } else {
                        Session::restore(&config)
                    };
                    this.config = Some(config);
                    match session {
                        Some(session) => this.enter(session, window, cx),
                        None => this.ask_to_sign_in(window, cx),
                    }
                }
                _ => {
                    this.screen = Screen::Unreachable;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn ask_to_sign_in(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(config) = self.config.clone() else {
            return;
        };
        let background = self.background.clone();
        let login = cx.new(|cx| LoginView::new(background, config, window, cx));
        let _entered = cx.subscribe_in(&login, window, |this, _, event, window, cx| {
            let LoginEvent::SignedIn(session) = event;
            if let Some(session) = session.take() {
                this.enter(session, window, cx);
            }
        });
        self.screen = Screen::Login { login, _entered };
        cx.notify();
    }

    fn enter(&mut self, session: Session, window: &mut Window, cx: &mut Context<Self>) {
        let Some(config) = &self.config else { return };
        let session = Arc::new(session);
        let mut store = Store::new(session.user().clone());
        if let Some(kept) = cache::load(&session.user().user_id) {
            store.restore(kept);
        }
        let tokens: Arc<dyn TokenSource> = session.clone();
        let connection = Connection::open(&self.background, config.ws_url.clone(), tokens);
        self.session = Some(session);
        self.show_chat(store, Some(connection), window, cx);
    }

    /// Invented conversations and no server: what the first tests draw.
    pub fn show_demo(&mut self, store: Store, window: &mut Window, cx: &mut Context<Self>) {
        self.show_chat(store, None, window, cx);
    }

    fn show_chat(
        &mut self,
        store: Store,
        connection: Option<(
            Connection,
            futures::channel::mpsc::UnboundedReceiver<slack_core::net::Update>,
        )>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let background = self.background.clone();
        let chat = cx.new(|cx| Chat::new(store, background, connection, cx));
        let sidebar = cx.new(|cx| SidebarView::new(chat.clone(), cx));
        let conversation = cx.new(|cx| ConversationView::new(chat.clone(), window, cx));
        let _events = cx.subscribe_in(&chat, window, |this, _, event, window, cx| match event {
            ChatEvent::Status => cx.notify(),
            ChatEvent::SessionExpired => {
                this.session = None;
                this.ask_to_sign_in(window, cx);
            }
            ChatEvent::SignOut => {
                if let Screen::Chat { chat, .. } = &this.screen {
                    chat.update(cx, |chat, _| chat.close());
                }
                if let Some(session) = this.session.take() {
                    // On the thread that writes the local copy, so after any write under way.
                    drop(this.background.run(async move { session.sign_out() }));
                }
                this.ask_to_sign_in(window, cx);
            }
            _ => {}
        });
        let active = window.is_window_active();
        chat.update(cx, |chat, cx| {
            chat.set_active(active, cx);
            chat.open_first(cx);
        });
        self.screen = Screen::Chat {
            chat,
            sidebar,
            conversation,
            _events,
        };
        cx.notify();
    }

    fn centered(text: &'static str) -> gpui::Div {
        let text = div().text_color(color(theme::MUTED)).child(text);
        div()
            .size_full()
            .flex()
            .flex_col()
            .gap_3()
            .items_center()
            .justify_center()
            .child(text)
    }
}

impl Render for Shell {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let fill = || StyleRefinement::default().size_full();
        let content: AnyElement = match &self.screen {
            Screen::Starting => Self::centered("Starting…").into_any_element(),
            Screen::Unreachable => Self::centered("Can't reach the server. Check your connection.")
                .child(
                    button("retry", "Try again")
                        .on_click(cx.listener(|this, _, window, cx| this.start(window, cx))),
                )
                .into_any_element(),
            Screen::Login { login, .. } => login.clone().into_any_element(),
            Screen::Chat {
                chat,
                sidebar,
                conversation,
                ..
            } => {
                let banner = match chat.read(cx).status() {
                    Status::Open => None,
                    Status::Connecting => Some("Connecting…"),
                    Status::Reconnecting => Some("Reconnecting… Your messages will be sent."),
                };
                // Cached: each side is drawn again only when it says so.
                div()
                    .size_full()
                    .flex()
                    .child(
                        div()
                            .w(px(264.))
                            .h_full()
                            .flex_none()
                            .child(gpui::AnyView::from(sidebar.clone()).cached(fill())),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .flex()
                            .flex_col()
                            .children(banner.map(|text| {
                                div()
                                    .flex_none()
                                    .px_4()
                                    .py_1()
                                    .text_sm()
                                    .bg(color(theme::RAISED))
                                    .text_color(color(theme::ACCENT))
                                    .child(text)
                            }))
                            .child(
                                div().flex_1().min_h_0().child(
                                    gpui::AnyView::from(conversation.clone()).cached(fill()),
                                ),
                            ),
                    )
                    .into_any_element()
            }
        };
        div()
            .size_full()
            .bg(color(theme::BACKGROUND))
            .text_color(color(theme::TEXT))
            .font_family("Segoe UI")
            .text_size(px(15.))
            .child(content)
    }
}

pub fn button(id: &'static str, label: &'static str) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .px_4()
        .py_2()
        .rounded_md()
        .cursor_pointer()
        .bg(color(theme::ACCENT))
        .text_color(color(theme::ON_ACCENT))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .child(label)
}
