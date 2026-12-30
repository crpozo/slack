//! What stays the web app's: boards, the calendar, the Vault and the rest, in one window that
//! exists only while it is used, and the videos of a message in another.
//!
//! The window is signed in with this app's own session. The page asks for it and it is handed
//! over in a message, only to the web app's own address; WebView2 keeps it in memory (private
//! mode), and it goes with the window.

use std::path::PathBuf;
use std::sync::Arc;

use futures::StreamExt as _;
use futures::channel::mpsc;
use gpui::{Context, EventEmitter, Task};
use serde_json::{Value, json};
use slack_core::Background;
use slack_core::links::Video;
use slack_core::session::Session;
use slack_core::webview::origin_of;

use crate::platform::webcall::{CallEvent, CallWindow, LARGE, NORMAL, Page};
use crate::theme;

const YOUTUBE: &str = "https://www.youtube-nocookie.com";

/// A small answer of the site: a place of its own origin to be in while the session arrives.
const DOOR: &str = "/config.json";

/// Before anything of each document of the window.
const APP_SCRIPT: &str = r#"(() => {
  if (window.top !== window || location.origin !== ORIGIN) return;
  const app = window.chrome.webview;
  const say = (kind) => app.postMessage({ kind });
  if (location.pathname === "/config.json") {
    const dark = new CSSStyleSheet();
    dark.replaceSync("html { background: #1a1d21; } body { display: none; }");
    document.adoptedStyleSheets = [dark];
    app.addEventListener("message", ({ data }) => {
      if (data.kind !== "session") return;
      for (const [key, value] of data.items) localStorage.setItem(key, value);
      location.replace(data.path);
    });
    return say("session");
  }
  // The app has the list of conversations.
  const alone = new CSSStyleSheet();
  alone.replaceSync('aside:has(nav[aria-label="Channels and direct messages"]) { display: none !important; }');
  document.adoptedStyleSheets = [...document.adoptedStyleSheets, alone];
  // The app rings: here the same call would ring again.
  const Socket = window.WebSocket;
  window.WebSocket = class extends Socket {
    set onmessage(listener) {
      super.onmessage = listener && ((event) => {
        const text = typeof event.data === "string" ? event.data.slice(0, 200) : "";
        if (!text.includes('"type":"call.offer"')) listener.call(this, event);
      });
    }
    get onmessage() {
      return super.onmessage;
    }
  };
  app.addEventListener("message", ({ data }) => {
    if (data.kind !== "go") return;
    history.pushState(null, "", data.path);
    dispatchEvent(new PopStateEvent("popstate"));
  });
  say("here");
})()"#;

/// The page is only a video, or a document in the browser's own reader.
const VIEW_SCRIPT: &str = r#"(() => {
  if (window.top !== window) return;
  const source = SOURCE, embed = EMBED;
  const dark = new CSSStyleSheet();
  dark.replaceSync("html, body { margin: 0; height: 100%; background: #000; overflow: hidden; } video, iframe { width: 100%; height: 100%; border: 0; }");
  document.adoptedStyleSheets = [dark];
  addEventListener("DOMContentLoaded", () => {
    const player = document.createElement(embed ? "iframe" : "video");
    player.allow = "autoplay; fullscreen; encrypted-media; picture-in-picture";
    player.allowFullscreen = true;
    player.controls = true;
    player.autoplay = true;
    player.referrerPolicy = "strict-origin-when-cross-origin";
    player.src = source;
    document.body.replaceChildren(player);
  });
})()"#;

pub enum WebEvent {
    Toast(String),
}

struct Open {
    window: CallWindow,
    /// The page is the web app: it can be told where to go.
    here: bool,
    /// Where to go once it is.
    path: String,
    _events: Task<()>,
}

pub struct WebApps {
    background: Background,
    session: Arc<Session>,
    client_id: String,
    site: String,
    data: PathBuf,
    app: Option<Open>,
    video: Option<Open>,
}

impl EventEmitter<WebEvent> for WebApps {}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Which {
    App,
    Video,
}

impl WebApps {
    pub fn new(
        background: Background,
        session: Arc<Session>,
        client_id: String,
        site: String,
        data: PathBuf,
    ) -> Self {
        Self {
            background,
            session,
            client_id,
            site,
            data,
            app: None,
            video: None,
        }
    }

    fn slot(&mut self, which: Which) -> &mut Option<Open> {
        match which {
            Which::App => &mut self.app,
            Which::Video => &mut self.video,
        }
    }

    /// `path`: of the web app, `/app/calendar`.
    pub fn open(&mut self, path: &str, cx: &mut Context<Self>) {
        if let Some(open) = &mut self.app {
            open.path = path.to_owned();
            if open.here {
                open.window.post(&json!({ "kind": "go", "path": path }));
            }
            return open.window.focus();
        }
        let page = Page {
            url: format!("{}{DOOR}", self.site),
            title: "MindfulTech Slack · Apps".into(),
            size: LARGE,
            // The videos of AI News.
            script: Some(APP_SCRIPT.replace("ORIGIN", &json!(self.site).to_string())),
            private: true,
            frames: Some(YOUTUBE.into()),
        };
        self.show(Which::App, page, path, cx);
    }

    /// A video of a message, by its signed address.
    pub fn play(&mut self, name: &str, url: &str, cx: &mut Context<Self>) {
        self.watch(name, url, false, NORMAL, cx);
    }

    /// A PDF of a message, by its signed address, in the browser's own reader.
    pub fn read(&mut self, name: &str, url: &str, cx: &mut Context<Self>) {
        self.watch(name, url, true, LARGE, cx);
    }

    pub fn play_youtube(&mut self, video: &Video, cx: &mut Context<Self>) {
        self.watch("YouTube", &video.embed(), true, NORMAL, cx);
    }

    /// `embed`: a page framed in this one, and not a file to play.
    fn watch(
        &mut self,
        title: &str,
        source: &str,
        embed: bool,
        size: (i32, i32),
        cx: &mut Context<Self>,
    ) {
        let script = VIEW_SCRIPT
            .replace("EMBED", if embed { "true" } else { "false" })
            .replace("SOURCE", &json!(source).to_string());
        let page = Page {
            url: format!("{}{DOOR}", self.site),
            title: title.to_owned(),
            size,
            script: Some(script),
            private: true,
            // Only where it comes from.
            frames: origin_of(source).map(str::to_owned),
        };
        // One at a time: the other one stops.
        self.video = None;
        self.show(Which::Video, page, "", cx);
    }

    fn show(&mut self, which: Which, page: Page, path: &str, cx: &mut Context<Self>) {
        let (sender, mut events) = mpsc::unbounded();
        let window = match CallWindow::open(page, self.data.clone(), sender) {
            Ok(window) => window,
            Err(err) => {
                log::warn!("no window: {err:#}");
                return cx.emit(WebEvent::Toast("Couldn't open the window.".into()));
            }
        };
        let _events = cx.spawn(async move |this, cx| {
            while let Some(event) = events.next().await {
                let gone = matches!(event, CallEvent::Gone);
                let told = this.update(cx, |this, cx| this.on_window(which, event, cx));
                if gone || told.is_err() {
                    break;
                }
            }
        });
        *self.slot(which) = Some(Open {
            window,
            here: false,
            path: path.to_owned(),
            _events,
        });
    }

    fn on_window(&mut self, which: Which, event: CallEvent, cx: &mut Context<Self>) {
        match event {
            CallEvent::Page(message) if which == Which::App => self.on_page(&message, cx),
            CallEvent::Page(_) => {}
            CallEvent::CloseAsked | CallEvent::Gone => *self.slot(which) = None,
            CallEvent::Failed(text) => {
                *self.slot(which) = None;
                cx.emit(WebEvent::Toast(text));
            }
        }
    }

    fn on_page(&mut self, message: &Value, cx: &mut Context<Self>) {
        match message["kind"].as_str() {
            Some("session") => self.lend(cx),
            Some("here") => {
                if let Some(open) = &mut self.app {
                    open.here = true;
                }
            }
            _ => {}
        }
    }

    fn lend(&mut self, cx: &mut Context<Self>) {
        let (session, client_id) = (self.session.clone(), self.client_id.clone());
        let lent = self
            .background
            .run(async move { session.lend(&client_id).await });
        cx.spawn(async move |this, cx| {
            let lent = lent.await.ok().and_then(Result::ok);
            let _ = this.update(cx, |this, cx| {
                let Some(mut items) = lent else {
                    this.app = None;
                    return cx.emit(WebEvent::Toast(
                        "Couldn't open it. Check your connection.".into(),
                    ));
                };
                let Some(open) = &this.app else { return };
                let appearance = if theme::is_light() { "light" } else { "dark" };
                for (key, value) in [
                    ("slack.appearance", appearance),
                    // This app makes them.
                    ("slack.sounds", "off"),
                    ("slack.pushPrompt.dismissed", "1"),
                ] {
                    items.push((key.into(), value.into()));
                }
                let message = json!({ "kind": "session", "items": items, "path": open.path });
                open.window.post(&message);
            });
        })
        .detach();
    }

    pub fn close(&mut self) {
        self.app = None;
        self.video = None;
    }
}
