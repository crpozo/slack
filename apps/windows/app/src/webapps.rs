//! What stays the web app's: boards, the calendar, the Vault and the rest, in one window that
//! exists only while it is used; and what only a browser can show, inside the app: the video
//! of a message, a PDF, and the camera while its settings are open.
//!
//! The window is signed in with this app's own session. The page asks for it and it is handed
//! over in a message, only to the web app's own address; WebView2 keeps it in memory (private
//! mode), and it goes with the window.

use std::path::PathBuf;
use std::sync::Arc;

use futures::StreamExt as _;
use futures::channel::mpsc;
use gpui::{Context, EventEmitter, Task};
use serde::Deserialize;
use serde_json::{Value, json};
use slack_core::Background;
use slack_core::session::Session;

use crate::platform::webcall::{CallEvent, CallWindow, LARGE, NORMAL, Page, Place, origin_of};
use crate::theme;

const YOUTUBE: &str = "https://www.youtube-nocookie.com";

/// A small answer of the site: a place of its own origin to be in while the session arrives.
const DOOR: &str = "/config.json";

/// Before anything of each document of the window.
const APP_SCRIPT: &str = r##"(() => {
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
  // The team's roles are one click into the settings.
  if (location.hash === "#team") {
    history.replaceState(null, "", location.pathname);
    const press = (selector, tries = 60) => {
      const button = document.querySelector(selector);
      if (button) return button.click();
      if (tries) setTimeout(() => press(selector, tries - 1), 100);
    };
    press('[aria-label="Settings"]');
    press("[data-admin-section] button");
  }
})()"##;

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

/// The camera and the microphones, as the calls' page knows them: it keeps the choice.
const DEVICES_SCRIPT: &str = r#"(() => {
  if (window.top !== window || location.origin !== ORIGIN) return;
  const app = window.chrome.webview, media = navigator.mediaDevices;
  const KEY = "slack.mediaDevices", HARDWARE = "slack.calls.hardwareVideo";
  const style = new CSSStyleSheet();
  style.replaceSync(`html, body { margin: 0; height: 100%; background: #0e0d12; overflow: hidden; }
    video { width: 100%; height: 100%; object-fit: cover; transform: scaleX(-1); }
    p { position: absolute; inset: 0; margin: 0; display: grid; place-items: center; padding: 16px;
      text-align: center; font: 13px "Segoe UI", sans-serif; color: rgb(255 255 255 / 0.75); }
    b { position: absolute; left: 8px; top: 8px; padding: 2px 8px; border-radius: 99px;
      font: 11px "Segoe UI", sans-serif; background: rgb(0 0 0 / 0.55); color: #fff; }`);
  document.adoptedStyleSheets = [style];
  const chosen = () => {
    try {
      return { audioInputId: "", videoInputId: "", ...JSON.parse(localStorage.getItem(KEY) ?? "{}") };
    } catch {
      return { audioInputId: "", videoInputId: "" };
    }
  };
  const tell = async () => {
    const all = await media.enumerateDevices().catch(() => []);
    const of = (kind) =>
      all.filter((d) => d.kind === kind && d.deviceId).map((d) => ({ id: d.deviceId, label: d.label }));
    app.postMessage({ kind: "devices", microphones: of("audioinput"), cameras: of("videoinput"),
      ...chosen(), hardware: localStorage.getItem(HARDWARE) !== "off" });
  };
  let stream = null, turn = 0, video, note, badge;
  const stop = () => {
    stream?.getTracks().forEach((track) => track.stop());
    stream = null;
    video.srcObject = null;
    badge.hidden = true;
  };
  // The camera is on only while it is seen.
  const look = async () => {
    const mine = ++turn;
    stop();
    if (document.visibilityState !== "visible") return;
    note.textContent = "Starting camera…";
    const id = chosen().videoInputId;
    try {
      const got = await media.getUserMedia({
        video: { width: { ideal: 1280 }, height: { ideal: 720 }, ...(id && { deviceId: { exact: id } }) },
      });
      if (mine !== turn) return got.getTracks().forEach((track) => track.stop());
      stream = got;
      video.srcObject = got;
      note.textContent = "";
      badge.hidden = false;
    } catch (err) {
      if (mine !== turn) return;
      note.textContent = /NotFound|Overconstrained/.test(err?.name)
        ? "No camera was found."
        : err?.name === "NotReadableError"
          ? "Your camera is being used by another app."
          : "Couldn't access your camera.";
    }
    void tell();
  };
  addEventListener("DOMContentLoaded", async () => {
    video = Object.assign(document.createElement("video"), { autoplay: true, muted: true });
    note = document.createElement("p");
    badge = Object.assign(document.createElement("b"), { textContent: "Camera on", hidden: true });
    document.body.replaceChildren(video, note, badge);
    media.addEventListener("devicechange", () => void tell());
    document.addEventListener("visibilitychange", () => void look());
    app.addEventListener("message", ({ data }) => {
      if (data.kind === "choose") {
        localStorage.setItem(KEY, JSON.stringify({ ...chosen(), [data.key]: data.id }));
        if (data.key === "videoInputId") void look();
        else void tell();
      } else if (data.kind === "hardware") {
        if (data.on) localStorage.removeItem(HARDWARE);
        else localStorage.setItem(HARDWARE, "off");
        void tell();
      }
    });
    // Their names are hidden until a microphone has been allowed once.
    const all = await media.enumerateDevices().catch(() => []);
    if (all.some((d) => d.kind === "audioinput") && !all.some((d) => d.label)) {
      const once = await media.getUserMedia({ audio: true }).catch(() => null);
      once?.getTracks().forEach((track) => track.stop());
    }
    await tell();
    void look();
  });
})()"#;

/// The song of a music room, in YouTube's own player. It keeps itself on the room's clock and
/// says where it is; the app only tells it when the room changes.
const MUSIC_SCRIPT: &str = r#"(() => {
  if (window.top !== window) return;
  const app = window.chrome.webview, YOUTUBE = "https://www.youtube-nocookie.com";
  const DRIFT = 2, ENDED = 0, PLAYING = 1, BUFFERING = 3;
  const style = new CSSStyleSheet();
  style.replaceSync(`html, body { margin: 0; height: 100%; background: #000; overflow: hidden; }
    iframe { width: 100%; height: 100%; border: 0; pointer-events: none; }
    span { position: absolute; bottom: 4px; display: grid; justify-items: center; font-size: 26px;
      animation: up 3s ease-out forwards; }
    small { padding: 0 4px; border-radius: 4px; background: rgb(0 0 0 / 0.55); color: #fff;
      font: 600 10px "Segoe UI", sans-serif; }
    @keyframes up { to { transform: translateY(-140px); opacity: 0; } }`);
  document.adoptedStyleSheets = [style];
  let room = null, frame = null, on = "", over = "", shown = "", since = 0;
  let info = { time: 0, state: -1, duration: 0, at: 0 };
  const post = (message) => frame?.contentWindow?.postMessage(JSON.stringify(message), YOUTUBE);
  const press = (func, args = []) => post({ event: "command", func, args });
  const expected = () =>
    (room.playing ? Math.max(0, room.positionMs + Date.now() - room.at) : room.positionMs) / 1000;
  const hello = () => {
    post({ event: "listening", id: "music", channel: "widget" });
    press("setVolume", [room.volume]);
  };
  const put = () => {
    frame?.remove();
    frame = null;
    if (!room.videoId) return;
    const start = Math.floor(expected());
    info = { time: start, state: -1, duration: 0, at: Date.now() };
    over = "";
    since = Date.now();
    frame = document.createElement("iframe");
    frame.allow = "autoplay; encrypted-media";
    frame.referrerPolicy = "strict-origin-when-cross-origin";
    frame.src = `${YOUTUBE}/embed/${encodeURIComponent(room.videoId)}?enablejsapi=1&autoplay=1&controls=0&disablekb=1&playsinline=1&rel=0&start=${start}&origin=${encodeURIComponent(location.origin)}`;
    frame.addEventListener("load", hello);
    document.body.append(frame);
  };
  const tick = () => {
    if (!room || !frame) return;
    hello();
    const want = expected(), { state, time, at, duration } = info;
    const going = state === PLAYING || state === BUFFERING;
    const actual = state === PLAYING ? time + (Date.now() - at) / 1000 : time;
    if (room.playing) {
      if (!going && state !== ENDED) press("playVideo");
      if (Math.abs(actual - want) > DRIFT && (!duration || want < duration)) {
        press("seekTo", [want, true]);
        info.time = want;
        info.at = Date.now();
      }
    } else {
      if (going) press("pauseVideo");
      if (Math.abs(time - want) > DRIFT) press("seekTo", [want, true]);
    }
    const now = { time: Math.floor(Math.min(want, duration || want)), duration: Math.floor(duration),
      held: room.playing && !going && Date.now() - since > 5000 };
    const text = JSON.stringify(now);
    if (text !== shown) app.postMessage({ kind: "now", ...now });
    shown = text;
  };
  addEventListener("message", (event) => {
    if (event.origin !== YOUTUBE || event.source !== frame?.contentWindow) return;
    let data;
    try {
      data = JSON.parse(String(event.data));
    } catch {
      return;
    }
    const told = data.info;
    if (!told || (data.event !== "infoDelivery" && data.event !== "initialDelivery")) return;
    if (typeof told.currentTime === "number") Object.assign(info, { time: told.currentTime, at: Date.now() });
    if (typeof told.duration === "number" && told.duration > 0) info.duration = told.duration;
    if (typeof told.playerState !== "number") return;
    info.state = told.playerState;
    if (info.state === ENDED && room.trackId && over !== room.trackId) {
      over = room.trackId;
      app.postMessage({ kind: "ended", trackId: over });
    }
  });
  app.addEventListener("message", ({ data }) => {
    if (data.kind === "room") {
      room = data;
      const track = data.trackId ?? "";
      if (track !== on) {
        on = track;
        put();
      }
      tick();
    } else if (data.kind === "volume" && room) {
      room.volume = data.volume;
      press("setVolume", [data.volume]);
    } else if (data.kind === "press") {
      press("playVideo");
    } else if (data.kind === "react") {
      const one = document.createElement("span"), name = document.createElement("small");
      one.append(data.emoji, name);
      name.textContent = data.name;
      one.style.left = `${10 + Math.random() * 70}%`;
      one.addEventListener("animationend", () => one.remove());
      document.body.append(one);
    }
  });
  addEventListener("DOMContentLoaded", () => {
    document.body.replaceChildren();
    setInterval(tick, 1500);
    app.postMessage({ kind: "ready" });
  });
})()"#;

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
pub struct Device {
    pub id: String,
    #[serde(default)]
    pub label: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Devices {
    pub microphones: Vec<Device>,
    pub cameras: Vec<Device>,
    /// The chosen ones; empty, the system's.
    pub audio_input_id: String,
    pub video_input_id: String,
    /// The graphics card does the video of the calls.
    pub hardware: bool,
}

pub enum WebEvent {
    Toast(String),
    /// A video began or ended inside the app.
    Playing,
    Devices(Devices),
    /// What the player of a music room says.
    Music(Value),
    /// It closed by itself.
    MusicGone,
}

/// A video inside the app: which one, and how to open it in a window of its own.
struct Playing {
    id: String,
    title: String,
    source: String,
    embed: bool,
}

struct Open {
    window: CallWindow,
    /// Where it was last put inside the app.
    place: Option<Place>,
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
    playing: Option<Playing>,
    document: Option<Open>,
    devices: Option<Open>,
    music: Option<Open>,
}

impl EventEmitter<WebEvent> for WebApps {}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Which {
    App,
    Video,
    Document,
    Devices,
    Music,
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
            playing: None,
            document: None,
            devices: None,
            music: None,
        }
    }

    fn slot(&mut self, which: Which) -> &mut Option<Open> {
        match which {
            Which::App => &mut self.app,
            Which::Video => &mut self.video,
            Which::Document => &mut self.document,
            Which::Devices => &mut self.devices,
            Which::Music => &mut self.music,
        }
    }

    /// Where one of those inside the app goes, or nowhere.
    pub fn place(&mut self, which: Which, place: Option<Place>) {
        if let Some(open) = self.slot(which)
            && open.place != place
        {
            open.place = place;
            open.window.place(place);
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
            script: Some(APP_SCRIPT.replace("ORIGIN", &json!(self.site).to_string())),
            private: true,
            // The videos of AI News.
            frames: Some(YOUTUBE.into()),
            parent: None,
        };
        self.show(Which::App, page, path, cx);
    }

    /// The video that plays inside the app, if there is one.
    pub fn playing(&self) -> Option<&str> {
        self.playing.as_ref().map(|playing| playing.id.as_str())
    }

    /// Plays a file, by its signed address, or a page of YouTube (`embed`). With a
    /// `parent`, inside that window, where the message with this `id` leaves a hole.
    pub fn play(
        &mut self,
        id: String,
        title: &str,
        source: &str,
        embed: bool,
        parent: Option<isize>,
        cx: &mut Context<Self>,
    ) {
        let page = self.view_page(title, source, embed, NORMAL, parent);
        // One at a time: the other one stops.
        self.video = None;
        self.playing = parent.map(|_| Playing {
            id,
            title: title.to_owned(),
            source: source.to_owned(),
            embed,
        });
        self.show(Which::Video, page, "", cx);
        if self.video.is_none() {
            self.playing = None;
        }
        cx.emit(WebEvent::Playing);
    }

    /// The one inside the app goes to a window of its own.
    pub fn pop_out(&mut self, cx: &mut Context<Self>) {
        if let Some(playing) = self.playing.take() {
            let Playing {
                title,
                source,
                embed,
                ..
            } = playing;
            self.play(String::new(), &title, &source, embed, None, cx);
        }
    }

    pub fn stop(&mut self, cx: &mut Context<Self>) {
        if self.playing.take().is_some() {
            self.video = None;
            cx.emit(WebEvent::Playing);
        }
    }

    /// A PDF of a message, by its signed address, in the browser's own reader.
    pub fn read(&mut self, title: &str, url: &str, parent: isize, cx: &mut Context<Self>) {
        let page = self.view_page(title, url, true, LARGE, Some(parent));
        self.show(Which::Document, page, "", cx);
    }

    /// The camera and the lists of devices, for the settings.
    pub fn open_devices(&mut self, parent: isize, cx: &mut Context<Self>) {
        let page = Page {
            url: format!("{}{DOOR}", self.site),
            title: "Camera".into(),
            size: NORMAL,
            script: Some(DEVICES_SCRIPT.replace("ORIGIN", &json!(self.site).to_string())),
            // With the calls, which read there what is chosen here.
            private: false,
            frames: None,
            parent: Some(parent),
        };
        self.show(Which::Devices, page, "", cx);
    }

    /// The player of a music room, inside the app; nothing if it is already there.
    pub fn start_music(&mut self, parent: isize, cx: &mut Context<Self>) {
        if self.music.is_some() {
            return;
        }
        let page = Page {
            url: format!("{}{DOOR}", self.site),
            title: "Música".into(),
            size: NORMAL,
            script: Some(MUSIC_SCRIPT.into()),
            private: true,
            frames: Some(YOUTUBE.into()),
            parent: Some(parent),
        };
        self.show(Which::Music, page, "", cx);
    }

    pub fn tell_music(&self, message: &Value) {
        if let Some(open) = self.music.as_ref().filter(|open| open.here) {
            open.window.post(message);
        }
    }

    pub fn stop_music(&mut self) {
        self.music = None;
    }

    /// `key`: `audioInputId` or `videoInputId`.
    pub fn choose_device(&self, key: &'static str, id: &str) {
        if let Some(open) = &self.devices {
            let message = json!({ "kind": "choose", "key": key, "id": id });
            open.window.post(&message);
        }
    }

    pub fn set_hardware(&self, on: bool) {
        if let Some(open) = &self.devices {
            open.window.post(&json!({ "kind": "hardware", "on": on }));
        }
    }

    /// What was open over the app is gone, and its windows with it.
    pub fn close_inner(&mut self) {
        self.document = None;
        self.devices = None;
    }

    fn view_page(
        &self,
        title: &str,
        source: &str,
        embed: bool,
        size: (i32, i32),
        parent: Option<isize>,
    ) -> Page {
        let script = VIEW_SCRIPT
            .replace("EMBED", if embed { "true" } else { "false" })
            .replace("SOURCE", &json!(source).to_string());
        Page {
            url: format!("{}{DOOR}", self.site),
            title: title.to_owned(),
            size,
            script: Some(script),
            private: true,
            // Only where it comes from.
            frames: origin_of(source).map(str::to_owned),
            parent,
        }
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
            place: None,
            here: false,
            path: path.to_owned(),
            _events,
        });
    }

    fn on_window(&mut self, which: Which, event: CallEvent, cx: &mut Context<Self>) {
        match event {
            CallEvent::Page(message) => match which {
                Which::App => self.on_page(&message, cx),
                Which::Music => {
                    if let Some(open) = &mut self.music {
                        open.here = true;
                    }
                    cx.emit(WebEvent::Music(message));
                }
                Which::Devices if message["kind"] == "devices" => {
                    if let Ok(devices) = serde_json::from_value(message) {
                        cx.emit(WebEvent::Devices(devices));
                    }
                }
                _ => {}
            },
            CallEvent::CloseAsked | CallEvent::Gone => self.gone(which, cx),
            CallEvent::Failed(text) => {
                self.gone(which, cx);
                cx.emit(WebEvent::Toast(text));
            }
        }
    }

    fn gone(&mut self, which: Which, cx: &mut Context<Self>) {
        *self.slot(which) = None;
        if which == Which::Video && self.playing.take().is_some() {
            cx.emit(WebEvent::Playing);
        }
        if which == Which::Music {
            cx.emit(WebEvent::MusicGone);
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

    pub fn close(&mut self, cx: &mut Context<Self>) {
        self.app = None;
        self.video = None;
        self.music = None;
        self.close_inner();
        self.stop(cx);
    }
}
