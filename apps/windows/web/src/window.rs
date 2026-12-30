use std::cell::{Cell, RefCell};
use std::io::{BufRead as _, Write as _};
use std::rc::Rc;

use futures::StreamExt as _;
use futures::channel::mpsc::{UnboundedReceiver, unbounded};
use glib::Propagation;
use gtk::gdk;
use gtk::prelude::*;
use slack_core::webview::{self, FromPage, Page, ToPage};
use webkit2gtk::{
    AutoplayPolicy, HitTestResultExt as _, LoadEvent, NavigationPolicyDecision,
    NavigationPolicyDecisionExt as _, PermissionRequestExt as _, PolicyDecision,
    PolicyDecisionExt as _, PolicyDecisionType, ResponsePolicyDecision,
    ResponsePolicyDecisionExt as _, Settings, SettingsExt as _, URIRequestExt as _,
    UserContentInjectedFrames, UserContentManager, UserContentManagerExt as _,
    UserMediaPermissionRequest, UserScript, UserScriptInjectionTime, WebContext, WebView,
    WebViewExt as _, WebsitePolicies,
};

/// The same as the app's: the desktop shows this window as one of its own.
const APP_ID: &str = "ec.mindfultech.slack.native";
const ICON: &str = "mindfultech-slack";
/// The channel of the page's messages.
const HANDLER: &str = "app";

/// The app is told, and reads nothing else from here.
fn say(event: &FromPage) {
    let mut out = std::io::stdout().lock();
    let line = serde_json::to_string(event).unwrap_or_default();
    // It fails when the app has ended, and then this ends too.
    let _ = writeln!(out, "{line}").and_then(|()| out.flush());
}

pub fn run() {
    let mut first = String::new();
    let _ = std::io::stdin().lock().read_line(&mut first);
    let Ok(page) = serde_json::from_str::<Page>(&first) else {
        eprintln!("This belongs to MindfulTech Slack, which opens it when it needs it.");
        return;
    };
    glib::set_prgname(Some(APP_ID));
    glib::set_application_name("MindfulTech Slack");
    if gtk::init().is_err() {
        return say(&FromPage::Failed("Couldn't open the window.".into()));
    }
    gtk::Window::set_default_icon_name(ICON);
    let Some(shown) = Shown::open(page) else {
        return say(&FromPage::Failed("Couldn't open the window.".into()));
    };
    glib::MainContext::default().spawn_local(obey(shown, commands()));
    gtk::main();
}

/// The lines of the app, read in a thread. They end when it closes the window or itself.
fn commands() -> UnboundedReceiver<ToPage> {
    let (sender, commands) = unbounded();
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines() {
            let Ok(line) = line else { break };
            if let Ok(command) = serde_json::from_str(&line) {
                let _ = sender.unbounded_send(command);
            }
        }
    });
    commands
}

async fn obey(shown: Rc<Shown>, mut commands: UnboundedReceiver<ToPage>) {
    while let Some(command) = commands.next().await {
        match command {
            ToPage::Post(message) => shown.post(message),
            ToPage::Focus => shown.to_the_front(),
            ToPage::Hide => shown.window.hide(),
        }
    }
    gtk::main_quit();
}

struct Shown {
    window: gtk::Window,
    view: WebView,
    page: Page,
    origin: String,
    /// See `webview::port`.
    secret: String,
    /// The page has spoken since it loaded: what is sent to it now arrives.
    listening: Cell<bool>,
    waiting: RefCell<Vec<serde_json::Value>>,
}

impl Shown {
    fn open(page: Page) -> Option<Rc<Self>> {
        let origin = webview::origin_of(&page.url)?.to_owned();
        let secret = webview::secret_name();
        let content = UserContentManager::new();
        content.register_script_message_handler(HANDLER);
        let post = format!(
            "((handler) => (text) => handler.postMessage(text))(window.webkit.messageHandlers.{HANDLER})"
        );
        let port = webview::port(&post, &secret);
        for script in [Some(&port), page.script.as_ref()].into_iter().flatten() {
            content.add_script(&UserScript::new(
                script,
                UserContentInjectedFrames::TopFrame,
                UserScriptInjectionTime::Start,
                &[],
                &[],
            ));
        }
        let view = WebView::builder()
            // Nothing of it is written to the disk: the app lends it a session.
            .web_context(&WebContext::new_ephemeral())
            .user_content_manager(&content)
            .website_policies(
                &WebsitePolicies::builder()
                    .autoplay(AutoplayPolicy::Allow)
                    .build(),
            )
            .settings(&settings())
            .build();
        view.set_background_color(&gdk::RGBA::BLACK);

        let window = gtk::Window::new(gtk::WindowType::Toplevel);
        window.set_title(&page.title);
        window.set_default_size(page.width, page.height);
        if let Some(settings) = gtk::Settings::default() {
            settings.set_gtk_application_prefer_dark_theme(true);
        }
        window.add(&view);
        let shown = Rc::new(Self {
            window,
            view,
            page,
            origin,
            secret,
            listening: Cell::new(false),
            waiting: RefCell::new(Vec::new()),
        });
        shown.listen(&content);
        shown.window.show_all();
        shown.view.grab_focus();
        shown.view.load_uri(&shown.page.url);
        Some(shown)
    }

    /// Wayland lets nobody come to the front without a click on themselves, and it was on the
    /// app's window. One that has just appeared does: it goes and comes back.
    fn to_the_front(&self) {
        if self.window.is_active() {
            return;
        }
        let wayland = gdk::Display::default().is_some_and(|it| it.backend().is_wayland());
        if wayland && self.window.is_visible() {
            self.window.hide();
        }
        self.window.present();
    }

    fn is_ours(&self, url: &str) -> bool {
        webview::origin_of(url) == Some(self.origin.as_str())
    }

    /// Also the other origin that may be framed.
    fn fits(&self, url: &str) -> bool {
        let origin = webview::origin_of(url);
        self.is_ours(url) || (origin.is_some() && origin == self.page.frames.as_deref())
    }

    fn post(&self, message: serde_json::Value) {
        if !self.listening.get() {
            return self.waiting.borrow_mut().push(message);
        }
        // Only the page itself: this runs in what the window shows, whatever it is.
        if !self.view.uri().is_some_and(|url| self.is_ours(&url)) {
            return;
        }
        let script = webview::delivery(&message, &self.secret);
        let nothing = None::<&gtk::gio::Cancellable>;
        self.view
            .evaluate_javascript(&script, None, None, nothing, |_| {});
    }

    fn on_page(&self, text: &str) {
        let Some(message) = webview::from_port(text, &self.secret) else {
            return;
        };
        self.listening.set(true);
        for message in self.waiting.take() {
            self.post(message);
        }
        say(&FromPage::Page(message));
    }

    fn listen(self: &Rc<Self>, content: &UserContentManager) {
        let this = self.clone();
        content.connect_script_message_received(Some(HANDLER), move |_, message| {
            if let Some(value) = message.js_value() {
                this.on_page(&value.to_string());
            }
        });

        // The app decides when it closes: it may have something to finish.
        self.window.connect_delete_event(|_, _| {
            say(&FromPage::CloseAsked);
            Propagation::Stop
        });

        let this = self.clone();
        self.view
            .connect_decide_policy(move |_, decision, kind| this.decide(decision, kind));

        let this = self.clone();
        self.view.connect_load_changed(move |_, event| {
            if event == LoadEvent::Committed {
                // Another document, which doesn't listen yet.
                this.listening.set(false);
            }
        });

        let this = self.clone();
        self.view.connect_permission_request(move |view, request| {
            let ours = view.uri().is_some_and(|url| this.is_ours(&url));
            match ours && request.is::<UserMediaPermissionRequest>() {
                true => request.allow(),
                false => request.deny(),
            }
            true
        });

        // The page is a window of the app and not a browser: it has no menu of one, but in what
        // is written, where it corrects and pastes.
        self.view
            .connect_context_menu(|_, _, _, target| !target.context_is_editable());

        self.view.connect_web_process_terminated(|_, _| {
            say(&FromPage::Failed("The window stopped working.".into()));
        });
    }

    /// Refuses first and allows afterwards. `true`: it was decided here.
    fn decide(&self, decision: &PolicyDecision, kind: PolicyDecisionType) -> bool {
        if kind == PolicyDecisionType::Response {
            let Some(response) = decision.downcast_ref::<ResponsePolicyDecision>() else {
                return false;
            };
            let url = response.request().and_then(|request| request.uri());
            // What may be framed isn't a page of its own.
            let ours = url.is_some_and(|url| self.is_ours(&url));
            if response.is_main_frame_main_resource() && !ours {
                decision.ignore();
            } else if !response.is_mime_type_supported() {
                // To the Downloads folder.
                decision.download();
            } else {
                decision.use_();
            }
            return true;
        }
        let action = decision
            .downcast_ref::<NavigationPolicyDecision>()
            .and_then(|decision| decision.navigation_action());
        let Some(action) = action else { return false };
        let url = action.request().and_then(|request| request.uri());
        let url = url.map(String::from).unwrap_or_default();
        let inside = kind == PolicyDecisionType::NavigationAction
            && (self.fits(&url) || url == "about:blank" || url.starts_with("blob:"));
        if inside {
            decision.use_();
            return true;
        }
        decision.ignore();
        if action.is_user_gesture() {
            open_in_browser(&url);
        }
        true
    }
}

fn settings() -> Settings {
    let settings = Settings::new();
    settings.set_enable_developer_extras(false);
    settings.set_enable_back_forward_navigation_gestures(false);
    settings.set_enable_media_stream(true);
    settings.set_enable_mediasource(true);
    settings.set_enable_encrypted_media(true);
    // Copying after a click.
    settings.set_javascript_can_access_clipboard(true);
    settings
}

/// Only web pages.
fn open_in_browser(url: &str) {
    if !url.starts_with("https://") && !url.starts_with("http://") {
        return;
    }
    let time = gtk::current_event_time();
    if let Err(err) = gtk::show_uri_on_window(None::<&gtk::Window>, url, time) {
        eprintln!("couldn't open a link: {err}");
    }
}
