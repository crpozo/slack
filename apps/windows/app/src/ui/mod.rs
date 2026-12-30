//! The window: signing in, or the conversations and what opens over them.

pub mod attachments;
mod channel_form;
mod composer;
mod conversation;
mod details;
mod emoji;
mod frame;
mod images;
mod lightbox;
mod login;
mod message;
mod modal;
mod palette;
mod reader;
mod sidebar;
mod when;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use futures::StreamExt as _;
use futures::channel::mpsc::UnboundedReceiver;
use gpui::{
    AnyElement, AnyWindowHandle, App, AppContext as _, Bounds, Context, Entity,
    InteractiveElement as _, IntoElement, KeyBinding, ParentElement as _, Render, SharedString,
    StatefulInteractiveElement as _, StyleRefinement, Styled as _, Subscription,
    SystemNotification, SystemNotificationAction, SystemNotificationResponse, Task,
    TitlebarOptions, Window, WindowBackgroundAppearance, WindowBounds, WindowOptions,
    WindowVisibility, actions, deferred, div, px, size,
};
use gpui_base::Root;
use slack_core::Background;
use slack_core::config::{self, AppConfig};
use slack_core::model::Attachment;
use slack_core::net::{Connection, Status, Update};
use slack_core::notify::Alert;
use slack_core::session::{self, Session, TokenSource, cache, data_dir};
use slack_core::store::Store;

use crate::assets::{Icon, icon};
use crate::calls::{Calls, CallsEvent};
use crate::chat::{Chat, ChatEvent};
use crate::platform::tray::Tray;
use crate::platform::{Activation, TrayEvent, instance, notify, placement, sound};
use crate::settings::Settings;
use crate::theme::{self, Token, color};
use crate::updates::{self, Ready, Updates};
use crate::webapps::{WebApps, WebEvent};
use attachments::{Kind, kind_of};
use channel_form::{ChannelForm, Form, FormEvent};
use conversation::{ConversationEvent, ConversationView, Side};
use details::{Details, DetailsEvent, Tab};
use images::Images;
use lightbox::{Lightbox, LightboxEvent};
use login::{LoginEvent, LoginView};
use palette::{Palette, PaletteEvent};
use reader::{Reader, ReaderEvent};
use sidebar::{SidebarEvent, SidebarView};

pub const SITE: &str = config::SITE;
const TOAST: Duration = Duration::from_secs(5);
const THREAD_WIDTH: f32 = 400.;
const NAME: &str = "MindfulTech Slack";
/// What the rest of the desktop is written in. Ubuntu's comes with the package.
#[cfg(windows)]
pub const FONT: &str = "Segoe UI";
#[cfg(target_os = "linux")]
pub const FONT: &str = "Ubuntu Sans";
#[cfg(windows)]
pub const MONO: &str = "Consolas";
#[cfg(target_os = "linux")]
pub const MONO: &str = "Ubuntu Mono";
/// The tag of the notification of someone calling.
const CALLING: &str = "calling";
/// And of what the app says when it has no window.
const NOTICE: &str = "notice";

actions!(shell, [Search, ToggleSidebar]);

pub fn init(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("ctrl-k", Search, None),
        KeyBinding::new("ctrl-b", ToggleSidebar, None),
    ]);
    palette::init(cx);
    lightbox::init(cx);
    emoji::init(cx);
}

/// Links in messages come from other people: only these leave the app.
/// (`open_url` hands the system whatever it is given, programs included.)
pub fn open_link(url: &str, cx: &mut App) {
    let safe = ["https://", "http://", "mailto:"];
    let lower = url.trim().to_ascii_lowercase();
    if safe.iter().any(|scheme| lower.starts_with(scheme)) {
        cx.open_url(url.trim());
    }
}

/// A window for `shell`: the first one, or another after that one was closed. `demo`: always
/// in the same place.
pub fn open_window(
    shell: &Entity<Shell>,
    demo: bool,
    activation: Activation,
    cx: &mut App,
) -> Task<anyhow::Result<()>> {
    let place = data_dir().ok().filter(|_| !demo);
    let place = place.and_then(|dir| placement::restore(&dir.join("window.json")));
    let centered = || WindowBounds::Windowed(Bounds::centered(None, size(px(1180.), px(780.)), cx));
    let bounds = place.as_ref().and_then(|place| place.bounds());
    let options = WindowOptions {
        window_bounds: Some(bounds.unwrap_or_else(centered)),
        titlebar: Some(TitlebarOptions {
            title: Some(SharedString::from(NAME)),
            ..Default::default()
        }),
        window_min_size: Some(size(px(720.), px(480.))),
        app_id: Some(updates::APP_ID.into()),
        // Where it draws its own edges, its shadow lets what is behind be seen.
        window_background: match cfg!(target_os = "linux") {
            true => WindowBackgroundAppearance::Transparent,
            false => WindowBackgroundAppearance::Opaque,
        },
        ..Default::default()
    };
    let shell = shell.clone();
    let opened = cx.open_window(options, move |window, cx| {
        if let Some(place) = place {
            place.apply(window);
        }
        shell.update(cx, |shell, cx| shell.attach(window, cx));
        if activation.is_some() {
            placement::show(window, activation);
        }
        cx.new(|cx| Root::new(shell, window, cx))
    });
    cx.spawn(async move |_| opened.await.map(|_| ()))
}

struct Open {
    chat: Entity<Chat>,
    images: Entity<Images>,
    /// Absent without a server.
    calls: Option<Entity<Calls>>,
    web: Option<Entity<WebApps>>,
    /// Absent while there is no window.
    views: Option<Views>,
    _events: Vec<Subscription>,
}

/// What a window is made of, and goes with it.
struct Views {
    sidebar: Entity<SidebarView>,
    conversation: Entity<ConversationView>,
    thread: Entity<ConversationView>,
    _events: Vec<Subscription>,
}

enum Screen {
    /// Reading where the server is, for the first time on this computer.
    Starting,
    Unreachable,
    /// Absent while there is no window.
    Login(Option<(Entity<LoginView>, Subscription)>),
    Chat(Box<Open>),
}

enum Overlay {
    Palette(Entity<Palette>, #[allow(dead_code)] Subscription),
    Picture(Entity<Lightbox>, #[allow(dead_code)] Subscription),
    Details(Entity<Details>, #[allow(dead_code)] Subscription),
    Form(Entity<ChannelForm>, #[allow(dead_code)] Subscription),
    Reader(Entity<Reader>, #[allow(dead_code)] Subscription),
}

pub struct Shell {
    background: Background,
    /// Whether there is a server behind it.
    online: bool,
    window: Option<AnyWindowHandle>,
    /// Another window is on its way.
    opening: Option<Task<()>>,
    /// Of the window.
    _window: Vec<Subscription>,
    config: Option<AppConfig>,
    session: Option<Arc<Session>>,
    screen: Screen,
    overlay: Option<Overlay>,
    /// What it says, and the file it is about.
    toast: Option<(String, Option<PathBuf>, Task<()>)>,
    tray: Option<Tray>,
    updates: Updates,
    update: Option<Ready>,
    /// The conversation whose notification is on the desktop.
    notified: Vec<String>,
    /// The person asked to quit: closing the window no longer hides it.
    quitting: bool,
    _subscriptions: Vec<Subscription>,
    _tasks: Vec<Task<()>>,
}

impl Shell {
    pub fn new(
        background: Background,
        tray: Option<(Tray, UnboundedReceiver<TrayEvent>)>,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut this = Self::offline(background, cx);
        this.online = true;
        if let Some((tray, mut events)) = tray {
            this.tray = Some(tray);
            let listens = cx.spawn(async move |this, cx| {
                while let Some(event) = events.next().await {
                    let handled = this.update(cx, |this, cx| match event {
                        TrayEvent::Open(activation) => this.show(activation, cx),
                        TrayEvent::Quit => this.quit(false, cx),
                    });
                    if handled.is_err() {
                        break;
                    }
                }
            });
            this._tasks.push(listens);
        }
        this.look_for_updates(cx);
        this
    }

    /// Without a server behind it.
    pub fn offline(background: Background, cx: &mut Context<Self>) -> Self {
        let _subscriptions = vec![cx.on_app_quit(|this, cx| {
            if let Screen::Chat(open) = &this.screen {
                open.chat.update(cx, |chat, _| chat.save_now());
            }
            std::future::ready(())
        })];
        Self {
            background,
            online: false,
            window: None,
            opening: None,
            _window: Vec::new(),
            config: None,
            session: None,
            screen: Screen::Starting,
            overlay: None,
            toast: None,
            tray: None,
            updates: Updates::default(),
            update: None,
            notified: Vec::new(),
            quitting: false,
            _subscriptions,
            _tasks: Vec::new(),
        }
    }

    // --- The window ----------------------------------------------------------------------

    /// This is its window from now on.
    fn attach(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.window = Some(window.window_handle());
        self.opening = None;
        let shell = cx.weak_entity();
        window.on_window_should_close(cx, move |window, cx| {
            shell
                .update(cx, |this, cx| this.closing(window, cx))
                .unwrap_or(true)
        });
        self._window = vec![
            cx.observe_window_activation(window, |this, window, cx| {
                let active = window.is_window_active();
                if let Screen::Chat(open) = &this.screen {
                    open.chat.update(cx, |chat, cx| chat.set_active(active, cx));
                }
                if active && this.online && this.updates.due() {
                    this.look_for_updates(cx);
                }
                // Its title bar, if it is ours, says whether it is the one in front.
                #[cfg(target_os = "linux")]
                cx.notify();
            }),
            cx.observe_window_visibility(window, |this, visibility, window, cx| {
                let Screen::Chat(open) = &this.screen else {
                    return;
                };
                let visible = visibility == WindowVisibility::Visible;
                if !visible {
                    // Hidden or minimized: nothing decoded stays in memory for nobody.
                    open.images.update(cx, |images, cx| images.clear(cx));
                }
                // A window can be minimized and still be the active one.
                let active = visible && window.is_window_active();
                open.chat.update(cx, |chat, cx| chat.set_active(active, cx));
            }),
        ];
        match &self.screen {
            Screen::Starting | Screen::Unreachable if self.online => self.start(window, cx),
            Screen::Starting | Screen::Unreachable => {}
            Screen::Login(_) => self.show_login(window, cx),
            Screen::Chat(_) => self.show_views(window, cx),
        }
    }

    /// Closing the window leaves the app in the tray, to go on notifying. `true`: it goes.
    fn closing(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if let Ok(dir) = data_dir() {
            placement::save(window, &dir.join("window.json"));
        }
        if self.tray.is_none() || self.quitting {
            self.quit(false, cx);
            return true;
        }
        self.overlay = None;
        if let Screen::Chat(open) = &self.screen {
            open.chat.update(cx, |chat, cx| chat.set_active(false, cx));
        }
        self.hide(window, cx)
    }

    #[cfg(windows)]
    fn hide(&mut self, window: &mut Window, _: &mut Context<Self>) -> bool {
        placement::hide(window);
        false
    }

    /// Wayland has no hidden windows: this one goes, with everything it had on the graphics
    /// card, and `show` opens another.
    #[cfg(target_os = "linux")]
    fn hide(&mut self, _: &mut Window, cx: &mut Context<Self>) -> bool {
        self.window = None;
        self._window.clear();
        match &mut self.screen {
            Screen::Chat(open) => {
                open.views = None;
                open.images.update(cx, |images, cx| images.clear(cx));
            }
            Screen::Login(login) => *login = None,
            _ => {}
        }
        true
    }

    fn show(&mut self, activation: Activation, cx: &mut Context<Self>) {
        if self.opening.is_some() {
            return;
        }
        if let Some(window) = self.window {
            // Once this is over: the window may be the one that asks for it.
            return cx.defer(move |cx| {
                let _ = window.update(cx, |_, window, _| placement::show(window, activation));
            });
        }
        let opened = open_window(&cx.entity(), false, activation, cx);
        self.opening = Some(cx.spawn(async move |this, cx| {
            if let Err(err) = opened.await {
                log::error!("couldn't open the window: {err}");
                let _ = this.update(cx, |this, _| this.opening = None);
            }
        }));
    }

    /// If there is a window, and once this is over.
    fn in_window(
        &self,
        cx: &mut Context<Self>,
        act: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let (Some(window), shell) = (self.window, cx.weak_entity()) else {
            return;
        };
        cx.defer(move |cx| {
            let _ = window.update(cx, |_, window, cx| {
                shell.update(cx, |this, cx| act(this, window, cx))
            });
        });
    }

    fn quit(&mut self, restart: bool, cx: &mut Context<Self>) {
        self.quitting = true;
        if let Some(update) = &self.update {
            update.apply(restart);
        }
        self.tray = None;
        cx.quit();
    }

    fn look_for_updates(&mut self, cx: &mut Context<Self>) {
        if self.update.is_some() {
            return;
        }
        let answer = self.updates.look(self.background.clone());
        cx.spawn(async move |this, cx| {
            if let Ok(Some(ready)) = answer.await {
                let _ = this.update(cx, |this, cx| {
                    this.update = Some(ready);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    // --- Signing in ----------------------------------------------------------------------

    fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.screen = Screen::Starting;
        cx.notify();
        let config = self.background.run(async {
            session::unlock().await;
            config::load().await
        });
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
                        None => this.ask_to_sign_in(cx),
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

    fn ask_to_sign_in(&mut self, cx: &mut Context<Self>) {
        self.overlay = None;
        self.set_unread(0);
        self.screen = Screen::Login(None);
        cx.notify();
        self.in_window(cx, Self::show_login);
    }

    fn show_login(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(config), Screen::Login(_)) = (self.config.clone(), &self.screen) else {
            return;
        };
        let background = self.background.clone();
        let login = cx.new(|cx| LoginView::new(background, config, window, cx));
        let entered = cx.subscribe_in(&login, window, |this, _, event, window, cx| {
            let LoginEvent::SignedIn(session) = event;
            if let Some(session) = session.take() {
                this.enter(session, window, cx);
            }
        });
        self.screen = Screen::Login(Some((login, entered)));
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
        let api = config.api_url.clone().map(|url| (url, tokens.clone()));
        let connection = Connection::open(&self.background, config.ws_url.clone(), tokens);
        self.session = Some(session.clone());
        self.show_chat(store, api, Some(connection), window, cx);
        let config = self.config.clone();
        if let (Screen::Chat(open), Some(config), Ok(dir)) = (&mut self.screen, config, data_dir())
        {
            let (chat, background) = (open.chat.clone(), self.background.clone());
            let (site, data) = (config.site, dir.join("webview"));
            let web = WebApps::new(
                background.clone(),
                session.clone(),
                config.user_pool_client_id,
                site.clone(),
                data.clone(),
            );
            let web = cx.new(|_| web);
            open._events.push(cx.subscribe(&web, |this, _, event, cx| {
                let WebEvent::Toast(text) = event;
                this.say(text.clone(), None, cx);
            }));
            open.web = Some(web);
            let calls = cx.new(|cx| Calls::new(chat, background, session, &site, data, cx));
            open._events.push(cx.subscribe(&calls, Self::on_calls));
            open.calls = Some(calls);
        }
    }

    /// Invented conversations and no server: what the first tests draw.
    pub fn show_demo(&mut self, store: Store, cx: &mut Context<Self>) {
        self.in_window(cx, |this, window, cx| {
            this.show_chat(store, None, None, window, cx)
        });
    }

    fn show_chat(
        &mut self,
        store: Store,
        api: Option<(String, Arc<dyn TokenSource>)>,
        connection: Option<(Connection, UnboundedReceiver<Update>)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let background = self.background.clone();
        let chat = cx.new(|cx| Chat::new(store, background.clone(), api, connection, cx));
        let presigner = chat.read(cx).presigner().clone();
        let images = cx.new(|_| Images::new(background, presigner));
        let _events = vec![cx.subscribe(&chat, Self::on_chat)];
        let active = window.is_window_active();
        chat.update(cx, |chat, cx| {
            chat.set_active(active, cx);
            chat.open_first(cx);
        });
        self.screen = Screen::Chat(Box::new(Open {
            chat,
            images,
            calls: None,
            web: None,
            views: None,
            _events,
        }));
        self.show_views(window, cx);
    }

    fn show_views(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Screen::Chat(open) = &mut self.screen else {
            return;
        };
        let (chat, images) = (open.chat.clone(), open.images.clone());
        let sidebar = cx.new(|cx| SidebarView::new(chat.clone(), cx));
        let list = |side, window: &mut Window, cx: &mut Context<Self>| {
            cx.new(|cx| ConversationView::new(chat.clone(), images.clone(), side, window, cx))
        };
        let conversation = list(Side::Channel, window, cx);
        let thread = list(Side::Thread, window, cx);
        let mut _events = vec![
            cx.subscribe_in(&sidebar, window, |this, _, event, window, cx| match event {
                SidebarEvent::Search => this.open_palette(window, cx),
                SidebarEvent::Resized => cx.notify(),
                SidebarEvent::Web(path) => this.with_web(cx, |web, cx| web.open(path, cx)),
                SidebarEvent::Form(form) => this.open_form(form.clone(), window, cx),
            }),
        ];
        for view in [&conversation, &thread] {
            _events.push(
                cx.subscribe_in(view, window, |this, _, event, window, cx| match event {
                    ConversationEvent::View(file) => this.view(file, window, cx),
                    ConversationEvent::YouTube(video) => {
                        this.with_web(cx, |web, cx| web.play_youtube(video, cx))
                    }
                    ConversationEvent::Web(path) => this.with_web(cx, |web, cx| web.open(path, cx)),
                    ConversationEvent::Details(tab) => this.open_details(*tab, window, cx),
                    ConversationEvent::Edit(id) => {
                        this.open_form(Form::Edit(id.clone()), window, cx)
                    }
                    ConversationEvent::Invite(id) => {
                        this.open_form(Form::Invite(id.clone()), window, cx)
                    }
                    ConversationEvent::Call { channel_id, video } => {
                        this.with_calls(cx, |calls, cx| calls.start(channel_id, *video, cx))
                    }
                }),
            );
        }
        open.views = Some(Views {
            sidebar,
            conversation,
            thread,
            _events,
        });
        self.sync_calls(cx);
        cx.notify();
    }

    // --- What happens in the session -------------------------------------------------------

    fn on_chat(&mut self, _: Entity<Chat>, event: &ChatEvent, cx: &mut Context<Self>) {
        match event {
            ChatEvent::Status | ChatEvent::ThreadOpened => cx.notify(),
            ChatEvent::Opened => self.sync_calls(cx),
            ChatEvent::Unread(count) => self.set_unread(*count),
            ChatEvent::Alert(alert) => self.alert(alert, cx),
            ChatEvent::Seen(channel_id) => {
                if let Some(at) = self.notified.iter().position(|id| id == channel_id) {
                    self.notified.remove(at);
                    notify::dismiss(channel_id, cx);
                }
            }
            ChatEvent::Toast(text) => self.say(text.clone(), None, cx),
            ChatEvent::Saved(path) => {
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                self.say(
                    format!("Saved in Downloads: {name}"),
                    Some(path.clone()),
                    cx,
                );
            }
            ChatEvent::SessionExpired => {
                self.session = None;
                self.ask_to_sign_in(cx);
            }
            ChatEvent::SignOut => {
                self.with_calls(cx, Calls::close);
                self.with_web(cx, |web, _| web.close());
                if let Screen::Chat(open) = &self.screen {
                    open.chat.update(cx, |chat, _| chat.close());
                }
                if let Some(session) = self.session.take() {
                    // On the thread that writes the local copy, so after any write under way.
                    drop(self.background.run(async move { session.sign_out() }));
                }
                self.ask_to_sign_in(cx);
            }
            _ => {}
        }
    }

    fn set_unread(&self, count: u32) {
        if let Some(tray) = &self.tray {
            tray.set_unread(count);
        }
    }

    fn defers_to_the_old_app(&self) -> bool {
        let real = self.config.as_ref().is_some_and(|config| !config.local);
        real && instance::old_app_running()
    }

    /// The pop always; the notification only when the window isn't in front. Neither while
    /// the old desktop app is open: it already does both.
    fn alert(&mut self, alert: &Alert, cx: &mut Context<Self>) {
        if self.defers_to_the_old_app() {
            return;
        }
        let settings = cx.global::<Settings>().clone();
        if settings.sounds {
            sound::message();
        }
        let Screen::Chat(open) = &self.screen else {
            return;
        };
        if !settings.notifications || open.chat.read(cx).is_active() {
            return;
        }
        // One per conversation: the newest message takes the place of the one before.
        let notification = SystemNotification {
            tag: alert.channel_id.clone().into(),
            title: alert.title.clone().into(),
            body: alert.body.clone().into(),
            actions: Vec::new(),
        };
        notify::show(notification, cx);
        if !self.notified.contains(&alert.channel_id) {
            self.notified.push(alert.channel_id.clone());
        }
    }

    /// A notification, or one of its buttons, was clicked.
    pub fn on_notification(
        &mut self,
        response: &SystemNotificationResponse,
        activation: Activation,
        cx: &mut Context<Self>,
    ) {
        match (response.tag.as_ref(), response.action_id.as_deref()) {
            (CALLING, Some("accept")) => return self.with_calls(cx, Calls::accept),
            (CALLING, Some("decline")) => return self.with_calls(cx, Calls::decline),
            (CALLING | NOTICE, _) => {}
            (channel_id, _) => {
                self.overlay = None;
                if let Screen::Chat(open) = &self.screen {
                    open.chat.update(cx, |chat, cx| chat.open(channel_id, cx));
                }
            }
        }
        self.show(activation, cx);
        cx.notify();
    }

    // --- Calls ---------------------------------------------------------------------------

    fn with_calls(
        &self,
        cx: &mut Context<Self>,
        act: impl FnOnce(&mut Calls, &mut Context<Calls>),
    ) {
        if let Screen::Chat(open) = &self.screen
            && let Some(calls) = &open.calls
        {
            calls.update(cx, act);
        }
    }

    fn with_web(
        &self,
        cx: &mut Context<Self>,
        act: impl FnOnce(&mut WebApps, &mut Context<WebApps>),
    ) {
        if let Screen::Chat(open) = &self.screen
            && let Some(web) = &open.web
        {
            web.update(cx, act);
        }
    }

    /// Shows a file of a message: here, in a window of its own, or outside.
    fn view(&mut self, file: &Attachment, window: &mut Window, cx: &mut Context<Self>) {
        let Screen::Chat(open) = &self.screen else {
            return;
        };
        match kind_of(file) {
            Kind::Picture => self.open_picture(file, window, cx),
            Kind::Video | Kind::Pdf => self.play(file, cx),
            kind @ (Kind::Markdown | Kind::Text) => self.open_reader(file, kind, window, cx),
            Kind::Audio | Kind::Other => open.chat.update(cx, |chat, cx| chat.open_file(file, cx)),
        }
    }

    fn open_reader(
        &mut self,
        file: &Attachment,
        kind: Kind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Screen::Chat(open) = &self.screen else {
            return;
        };
        let chat = open.chat.clone();
        let address = chat.read(cx).address(file, None);
        let (name, background) = (file.name.clone(), self.background.clone());
        let reader = cx.new(|cx| Reader::new(name, kind, address, background, cx));
        let file = file.clone();
        let events = cx.subscribe_in(
            &reader,
            window,
            move |this, _, event, window, cx| match event {
                ReaderEvent::Close => this.close_overlay(window, cx),
                ReaderEvent::Save => chat.update(cx, |chat, cx| chat.save_file(&file, cx)),
            },
        );
        self.overlay = Some(Overlay::Reader(reader, events));
        cx.notify();
    }

    /// A video or a PDF of a message, in a window.
    fn play(&mut self, file: &Attachment, cx: &mut Context<Self>) {
        let Screen::Chat(open) = &self.screen else {
            return;
        };
        let pdf = kind_of(file) == Kind::Pdf;
        let (address, name) = (open.chat.read(cx).address(file, None), file.name.clone());
        cx.spawn(async move |this, cx| {
            let address = address.await;
            let _ = this.update(cx, |this, cx| match address {
                Ok(url) => this.with_web(cx, |web, cx| match pdf {
                    true => web.read(&name, &url, cx),
                    false => web.play(&name, &url, cx),
                }),
                Err(err) => this.say(err, None, cx),
            });
        })
        .detach();
    }

    fn open_details(&mut self, tab: Tab, window: &mut Window, cx: &mut Context<Self>) {
        let Screen::Chat(open) = &self.screen else {
            return;
        };
        let (chat, images) = (open.chat.clone(), open.images.clone());
        let Some(channel_id) = chat.read(cx).store.active().map(str::to_owned) else {
            return;
        };
        let details = cx.new(|cx| Details::new(chat, images, channel_id, tab, cx));
        let events = cx.subscribe_in(&details, window, |this, _, event, window, cx| match event {
            DetailsEvent::Close => this.close_overlay(window, cx),
            DetailsEvent::View(file) => this.view(file, window, cx),
            DetailsEvent::Edit(id) => this.open_form(Form::Edit(id.clone()), window, cx),
            DetailsEvent::Invite(id) => this.open_form(Form::Invite(id.clone()), window, cx),
            DetailsEvent::Jump {
                channel_id,
                sk,
                parent_sk,
            } => {
                this.close_overlay(window, cx);
                if let Screen::Chat(open) = &this.screen {
                    open.chat.update(cx, |chat, cx| {
                        chat.jump_to(channel_id, sk, parent_sk.as_deref(), cx)
                    });
                }
            }
        });
        self.overlay = Some(Overlay::Details(details, events));
        cx.notify();
    }

    fn open_form(&mut self, form: Form, window: &mut Window, cx: &mut Context<Self>) {
        let Screen::Chat(open) = &self.screen else {
            return;
        };
        let chat = open.chat.clone();
        let form = cx.new(|cx| ChannelForm::new(chat, form, window, cx));
        let events = cx.subscribe_in(&form, window, |this, _, event, window, cx| match event {
            FormEvent::Close => this.close_overlay(window, cx),
            FormEvent::Done(says) => {
                this.close_overlay(window, cx);
                if let Some(text) = says {
                    this.say(text.clone(), None, cx);
                }
            }
        });
        self.overlay = Some(Overlay::Form(form, events));
        cx.notify();
    }

    /// Tells the open conversation how many are in its call.
    fn sync_calls(&self, cx: &mut Context<Self>) {
        let Screen::Chat(open) = &self.screen else {
            return;
        };
        let people = match (&open.calls, open.chat.read(cx).store.active()) {
            (Some(calls), Some(channel_id)) => calls.read(cx).people_in(channel_id),
            _ => 0,
        };
        if let Some(views) = &open.views {
            let conversation = views.conversation.clone();
            conversation.update(cx, |view, cx| view.set_in_call(people, cx));
        }
    }

    fn on_calls(&mut self, _: Entity<Calls>, event: &CallsEvent, cx: &mut Context<Self>) {
        // The old desktop app, if it's open, rings and notifies by itself.
        let quiet = self.defers_to_the_old_app();
        let front = match &self.screen {
            Screen::Chat(open) => open.chat.read(cx).is_active(),
            _ => false,
        };
        let settings = cx.global::<Settings>().clone();
        let button = |id: &'static str, label: &'static str| SystemNotificationAction {
            id: id.into(),
            label: label.into(),
        };
        match event {
            CallsEvent::Changed => {
                self.sync_calls(cx);
                cx.notify();
            }
            CallsEvent::Rings { title, body } if !quiet => {
                if settings.sounds {
                    sound::ring();
                }
                if !front && settings.notifications {
                    let notification = SystemNotification {
                        tag: CALLING.into(),
                        title: title.clone().into(),
                        body: body.clone().into(),
                        actions: vec![button("accept", "Accept"), button("decline", "Decline")],
                    };
                    notify::show(notification, cx);
                }
            }
            CallsEvent::Rings { .. } => {}
            CallsEvent::StoppedRinging => notify::dismiss(CALLING, cx),
            CallsEvent::Started { channel_id, title } => {
                self.say(format!("{title}."), None, cx);
                if !quiet && !front && settings.notifications {
                    let notification = SystemNotification {
                        tag: channel_id.clone().into(),
                        title: title.clone().into(),
                        body: "Join it from the channel's header.".into(),
                        actions: Vec::new(),
                    };
                    notify::show(notification, cx);
                }
            }
            CallsEvent::Toast(text) => self.say(text.clone(), None, cx),
        }
    }

    /// Someone calling, over everything else.
    fn ringing(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let Screen::Chat(open) = &self.screen else {
            return None;
        };
        let ringing = open.calls.as_ref()?.read(cx).ringing()?;
        let kind = if ringing.video {
            "Video call"
        } else {
            "Voice call"
        };
        let answer = |id: &'static str, label: &'static str, background: Token| {
            button(id, label)
                .bg(color(background))
                .text_color(color(theme::ON_COLOR))
        };
        let card =
            div()
                .w(px(340.))
                .p_4()
                .flex()
                .flex_col()
                .gap_3()
                .rounded_lg()
                .border_1()
                .border_color(color(theme::ACCENT))
                .bg(color(theme::RAISED))
                .shadow_lg()
                .child(
                    div()
                        .child(
                            div()
                                .text_color(color(theme::STRONG))
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .child(format!("{} is calling", ringing.name)),
                        )
                        .child(div().text_sm().text_color(color(theme::MUTED)).child(kind)),
                )
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .child(answer("accept", "Accept", theme::ONLINE).on_click(
                            cx.listener(|this, _, _, cx| this.with_calls(cx, Calls::accept)),
                        ))
                        .child(answer("decline", "Decline", theme::DANGER).on_click(
                            cx.listener(|this, _, _, cx| this.with_calls(cx, Calls::decline)),
                        )),
                );
        Some(
            deferred(div().absolute().top(px(16.)).right(px(16.)).child(card))
                .with_priority(5)
                .into_any_element(),
        )
    }

    fn say(&mut self, text: String, file: Option<PathBuf>, cx: &mut Context<Self>) {
        if self.window.is_none() {
            // Nobody would see it here.
            let notification = SystemNotification {
                tag: NOTICE.into(),
                title: text.into(),
                body: SharedString::default(),
                actions: Vec::new(),
            };
            return notify::show(notification, cx);
        }
        let goes = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(TOAST).await;
            let _ = this.update(cx, |this, cx| {
                this.toast = None;
                cx.notify();
            });
        });
        self.toast = Some((text, file, goes));
        cx.notify();
    }

    fn open_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Screen::Chat(open) = &self.screen else {
            return;
        };
        let palette = cx.new(|cx| Palette::new(open.chat.clone(), window, cx));
        let events = cx.subscribe_in(&palette, window, |this, _, event, window, cx| {
            this.close_overlay(window, cx);
            let Screen::Chat(open) = &this.screen else {
                return;
            };
            open.chat.update(cx, |chat, cx| match event {
                PaletteEvent::Channel(id) => chat.open(id, cx),
                PaletteEvent::Person(id) => chat.open_person(id, cx),
                PaletteEvent::Message {
                    channel_id,
                    sk,
                    parent_sk,
                } => chat.jump_to(channel_id, sk, parent_sk.as_deref(), cx),
                PaletteEvent::Close => {}
            });
        });
        self.overlay = Some(Overlay::Palette(palette, events));
        cx.notify();
    }

    fn open_picture(&mut self, file: &Attachment, window: &mut Window, cx: &mut Context<Self>) {
        let Screen::Chat(open) = &self.screen else {
            return;
        };
        let (chat, images) = (open.chat.clone(), open.images.clone());
        let store = &chat.read(cx).store;
        let picture = |a: &&Attachment| attachments::is_picture(a);
        let of = |messages: &[slack_core::model::Message]| -> Vec<Attachment> {
            let files = messages.iter().flat_map(|m| &m.attachments);
            files.filter(picture).cloned().collect()
        };
        let mut files = of(store.messages());
        if !files.iter().any(|f| f.key == file.key) {
            files = store.thread().map_or_else(Vec::new, |t| of(t.replies));
        }
        let at = files.iter().position(|f| f.key == file.key).unwrap_or(0);
        if files.is_empty() {
            files.push(file.clone());
        }
        let lightbox = cx.new(|cx| Lightbox::new(images, files, at, window, cx));
        let events =
            cx.subscribe_in(
                &lightbox,
                window,
                move |this, _, event, window, cx| match event {
                    LightboxEvent::Close => this.close_overlay(window, cx),
                    LightboxEvent::Save(file) => {
                        chat.update(cx, |chat, cx| chat.save_file(file, cx))
                    }
                },
            );
        self.overlay = Some(Overlay::Picture(lightbox, events));
        cx.notify();
    }

    fn close_overlay(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.overlay = None;
        if let Screen::Chat(open) = &self.screen
            && let Some(views) = &open.views
        {
            let composer = views.conversation.read(cx).composer().clone();
            composer.update(cx, |composer, cx| composer.focus(window, cx));
        }
        cx.notify();
    }

    // --- Drawing -------------------------------------------------------------------------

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

    fn conversations(&self, open: &Open, views: &Views, cx: &Context<Self>) -> AnyElement {
        let fill = || StyleRefinement::default().size_full();
        let chat = open.chat.read(cx);
        let banner = match chat.status() {
            // The sidebar says that one.
            Status::Open | Status::Connecting => None,
            Status::Reconnecting => Some("Reconnecting… Your messages will be sent."),
        };
        let bar = |text: AnyElement| {
            div()
                .flex_none()
                .px_4()
                .py_1()
                .flex()
                .gap_3()
                .text_sm()
                .bg(color(theme::RAISED))
                .text_color(color(theme::ACCENT))
                .child(text)
        };
        let update = self.update.as_ref().map(|update| {
            bar(div()
                .child(format!("Version {} is ready.", update.version))
                .into_any_element())
            .child(
                div()
                    .id("restart")
                    .cursor_pointer()
                    .text_color(color(theme::STRONG))
                    .child("Restart now")
                    .on_click(cx.listener(|this, _, _, cx| this.quit(true, cx))),
            )
        });
        let in_call = open.calls.as_ref().and_then(|calls| {
            let title = calls.read(cx).in_call()?.to_owned();
            Some(
                bar(div()
                    .child(format!("In a call: {title}"))
                    .into_any_element())
                .child(
                    div()
                        .id("show-call")
                        .cursor_pointer()
                        .text_color(color(theme::STRONG))
                        .child("Show it")
                        .on_click(
                            cx.listener(|this, _, _, cx| this.with_calls(cx, |c, _| c.focus())),
                        ),
                ),
            )
        });
        // Cached: each side is drawn again only when it says so.
        let side = |view: gpui::AnyView| view.cached(fill());
        let thread = chat.store.thread().is_some().then(|| {
            div()
                .w(px(THREAD_WIDTH))
                .h_full()
                .flex_none()
                .border_l_1()
                .border_color(color(theme::BORDER))
                .child(side(views.thread.clone().into()))
        });
        div()
            .size_full()
            .flex()
            .child(
                div()
                    .w(px(match cx.global::<Settings>().rail {
                        true => sidebar::RAIL,
                        false => sidebar::WIDTH,
                    }))
                    .h_full()
                    .flex_none()
                    .child(side(views.sidebar.clone().into())),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex()
                    .flex_col()
                    .children(update)
                    .children(in_call)
                    .children(banner.map(|text| bar(text.into_any_element())))
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .child(side(views.conversation.clone().into())),
                    ),
            )
            .children(thread)
            .into_any_element()
    }
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let content: AnyElement = match &self.screen {
            Screen::Starting | Screen::Login(None) => {
                Self::centered("Starting…").into_any_element()
            }
            Screen::Unreachable => Self::centered("Can't reach the server. Check your connection.")
                .child(
                    button("retry", "Try again")
                        .on_click(cx.listener(|this, _, window, cx| this.start(window, cx))),
                )
                .into_any_element(),
            Screen::Login(Some((login, _))) => login.clone().into_any_element(),
            Screen::Chat(open) => match &open.views {
                Some(views) => self.conversations(open, views, cx),
                None => div().into_any_element(),
            },
        };
        let overlay = self.overlay.as_ref().map(|overlay| match overlay {
            Overlay::Palette(view, _) => view.clone().into_any_element(),
            Overlay::Picture(view, _) => view.clone().into_any_element(),
            Overlay::Details(view, _) => view.clone().into_any_element(),
            Overlay::Form(view, _) => view.clone().into_any_element(),
            Overlay::Reader(view, _) => view.clone().into_any_element(),
        });
        let shell = cx.weak_entity();
        let page = div()
            .relative()
            .size_full()
            .bg(color(theme::BACKGROUND))
            .text_color(color(theme::TEXT))
            .font_family(FONT)
            .text_size(px(14.))
            .on_action(cx.listener(|this, _: &Search, window, cx| this.open_palette(window, cx)))
            .on_action(cx.listener(|this, _: &ToggleSidebar, _, cx| {
                if let Screen::Chat(open) = &this.screen
                    && let Some(views) = &open.views
                {
                    let sidebar = views.sidebar.clone();
                    sidebar.update(cx, |view, cx| view.toggle_rail(cx));
                }
            }))
            .child(content)
            .children(self.ringing(cx))
            .children(overlay.map(|view| {
                deferred(div().absolute().inset_0().occlude().child(view)).with_priority(3)
            }))
            .children(self.toast.as_ref().map(|(text, file, _)| {
                let folder = file.clone().map(|file| {
                    div()
                        .id("show-in-folder")
                        .flex_none()
                        .cursor_pointer()
                        .text_color(color(theme::ACCENT))
                        .child("Show in folder")
                        .on_click(move |_, _, _| placement::reveal(&file))
                });
                deferred(
                    div()
                        .absolute()
                        .bottom(px(110.))
                        .left_0()
                        .right_0()
                        .flex()
                        .justify_center()
                        .child(
                            div()
                                .flex()
                                .gap_3()
                                .px_4()
                                .py_2()
                                .max_w(px(520.))
                                .rounded_lg()
                                .border_1()
                                .border_color(color(theme::BORDER))
                                .bg(color(theme::RAISED))
                                .shadow_lg()
                                .text_sm()
                                .child(text.clone())
                                .children(folder),
                        ),
                )
                .with_priority(4)
            }));
        let close = move |window: &mut Window, cx: &mut App| {
            let closes = shell.update(cx, |this, cx| this.closing(window, cx));
            if closes.unwrap_or(true) {
                window.remove_window();
            }
        };
        div().size_full().font_family(FONT).child(frame::framed(
            page.into_any_element(),
            close,
            window,
            cx,
        ))
    }
}

/// A quiet square button with only an icon.
pub fn icon_button(
    id: impl Into<gpui::ElementId>,
    glyph: Icon,
    side: f32,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .flex_none()
        .size(px(28.))
        .flex()
        .items_center()
        .justify_center()
        .rounded_md()
        .cursor_pointer()
        .hover(|s| s.bg(color(theme::HOVER)))
        .child(icon(glyph, side))
}

/// A person's initial: green for this person, blue for everyone else.
pub fn avatar(name: &str, mine: bool, side: f32) -> gpui::Div {
    let initial: String = name.chars().take(1).flat_map(char::to_uppercase).collect();
    let (fill, text) = match mine {
        true => (theme::PRIMARY, theme::ON_ACCENT),
        false => (theme::SKY, theme::ON_COLOR),
    };
    div()
        .flex_none()
        .size(px(side))
        .rounded(px(8.))
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(if side > 30. { 14. } else { 12. }))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .bg(color(fill))
        .text_color(color(text))
        .child(initial)
}

struct Tip(SharedString);

impl Render for Tip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_2()
            .py_1()
            .rounded_md()
            .border_1()
            .border_color(color(theme::BORDER))
            .bg(color(theme::RAISED))
            .shadow_md()
            .font_family(FONT)
            .text_size(px(12.))
            .text_color(color(theme::TEXT))
            .child(self.0.clone())
    }
}

/// What a button does, for whoever rests the pointer on it.
pub fn tip(text: SharedString) -> impl Fn(&mut Window, &mut App) -> gpui::AnyView {
    move |_, cx| cx.new(|_| Tip(text.clone())).into()
}

pub fn button(id: &'static str, label: &'static str) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .px_4()
        .py_2()
        .rounded_md()
        .cursor_pointer()
        .bg(color(theme::PRIMARY))
        .text_color(color(theme::ON_ACCENT))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .child(label)
}
