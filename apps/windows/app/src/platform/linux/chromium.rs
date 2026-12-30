//! The window of a call: a Chromium that is already on this computer (Chrome, Edge, Brave…),
//! with a window and a profile that are only for this, told what to do through the pipe that
//! browsers have for it (`--remote-debugging-pipe`, the DevTools protocol). No port is opened:
//! nothing else can speak to it. It ends with the call, or with this app.
//!
//! It runs as an X11 app, also under Wayland, where no window can put itself over the others.

use std::collections::HashMap;
use std::io::{BufRead as _, BufReader, PipeReader, PipeWriter, Write as _, pipe};
use std::os::fd::AsRawFd as _;
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::{Child, Command as Process, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, TryRecvError, channel};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use anyhow::Context as _;
use futures::channel::mpsc::UnboundedSender;
use serde_json::{Value, json};
use slack_core::webview::{self, origin_of};

use super::webcall::{CallEvent, Page};
use super::x11;
use crate::updates::APP_ID;

/// In the order they are looked for. Debian's and Ubuntu's `chromium-browser` isn't one: it only
/// starts the snap, which is looked for by itself.
const BROWSERS: [&str; 8] = [
    "google-chrome-stable",
    "google-chrome",
    "chromium",
    "microsoft-edge-stable",
    "microsoft-edge",
    "brave-browser",
    "vivaldi-stable",
    "opera",
];
const SNAP: &str = "/snap/bin/chromium";
/// Another one, to try it.
const BROWSER_VAR: &str = "MINDFULTECH_SLACK_BROWSER";
const NONE: &str = "Calls need Chrome or Chromium. Install one and call again.";

/// A small answer of the site: a place of its own origin to be in until everything is ready. The
/// camera's page is the same without the `?`, or the browser would think it is already there.
const DOOR: &str = "/config.json?door";
/// The way out of the page.
const BINDING: &str = "mindfultechSlackPort";
const SMALL: (i32, i32) = (380, 280);
/// Between the small window and the edges of the screen.
const MARGIN: i32 = 16;
/// How long the browser may take to end by itself.
const ENDS: Duration = Duration::from_secs(3);

const TITLE_SCRIPT: &str = r#"window.top === window &&
  addEventListener("DOMContentLoaded", () => { document.title = TITLE; });"#;
/// Asked before it closes, a call has time to hang up: the question is answered here, with a no,
/// and nobody sees it.
const CALL_SCRIPT: &str = r#"window.top === window && addEventListener("beforeunload", (event) => {
  event.preventDefault();
  event.returnValue = "call";
});"#;
const BUSY: &str = "Your camera is in the call. Change it there, or when it ends.";

enum Command {
    Post(Value),
    Small(bool),
    Focus,
    Hide,
    Close,
}

enum Input {
    App(Command),
    Browser(Value),
    /// The browser has ended.
    Over,
}

/// Dropping it closes the window and frees everything, without waiting for it.
pub struct Window {
    inputs: Sender<Input>,
}

/// The one there is. Only one browser at a time can have the profile, and with it the camera
/// and the microphone that were chosen.
static RUNNING: Mutex<Option<Running>> = Mutex::new(None);

struct Running {
    inputs: Sender<Input>,
    /// Nothing comes: it breaks when the browser has ended.
    over: Receiver<()>,
}

impl Running {
    fn goes_on(&self) -> bool {
        matches!(self.over.try_recv(), Err(TryRecvError::Empty))
    }

    fn end(self) {
        let _ = self.inputs.send(Input::App(Command::Close));
        let _ = self.over.recv_timeout(ENDS * 2);
    }
}

impl Window {
    pub fn open(
        page: Page,
        data: PathBuf,
        events: UnboundedSender<CallEvent>,
    ) -> anyhow::Result<Self> {
        let (inputs, received) = channel();
        let Some(browser) = find() else {
            let _ = events.unbounded_send(CallEvent::Failed(NONE.into()));
            return Ok(Self { inputs });
        };
        let origin = origin_of(&page.url)
            .context("it isn't an address")?
            .to_owned();
        // A call is the web app's own page, as it is; the settings' camera is made here.
        let is_call = page.script.is_none();
        let (ended, over) = channel();
        let before = {
            let mut running = RUNNING.lock().unwrap_or_else(PoisonError::into_inner);
            let before = running.take().filter(Running::goes_on);
            if before.is_some() && !is_call {
                *running = before;
                let _ = events.unbounded_send(CallEvent::Failed(BUSY.into()));
                return Ok(Self { inputs });
            }
            *running = Some(Running {
                inputs: inputs.clone(),
                over,
            });
            before
        };
        let heard = inputs.clone();
        std::thread::Builder::new()
            .name("call".into())
            .spawn(move || {
                // The camera of the settings leaves its place to the call.
                if let Some(before) = before {
                    before.end();
                }
                let started = start(&browser, &origin, &page, &data)
                    .and_then(|(process, to, from)| Ok((process, to, listen(from, heard)?)));
                match started {
                    Ok((process, to, ())) => {
                        let mut call = Call::new(page, is_call, origin, events.clone(), to);
                        call.pid = process.id();
                        call.run(&received);
                        end(process, &received);
                    }
                    Err(err) => {
                        log::warn!("no window for the call: {err:#}");
                        let text = "Couldn't open the call window.";
                        let _ = events.unbounded_send(CallEvent::Failed(text.into()));
                    }
                }
                drop(ended);
                let _ = events.unbounded_send(CallEvent::Gone);
            })?;
        Ok(Self { inputs })
    }

    pub fn post(&self, message: &Value) {
        self.send(Command::Post(message.clone()));
    }

    pub fn set_small(&self, on: bool) {
        self.send(Command::Small(on));
    }

    pub fn focus(&self) {
        self.send(Command::Focus);
    }

    pub fn hide(&self) {
        self.send(Command::Hide);
    }

    fn send(&self, command: Command) {
        // It fails when the window is gone.
        let _ = self.inputs.send(Input::App(command));
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        self.send(Command::Close);
    }
}

// --- The browser -----------------------------------------------------------------

/// What the browser says, until it ends.
fn listen(from: PipeReader, heard: Sender<Input>) -> std::io::Result<()> {
    let listener = std::thread::Builder::new()
        .name("call-out".into())
        .stack_size(256 * 1024);
    listener.spawn(move || {
        // Each message ends with a zero.
        for message in BufReader::new(from).split(0) {
            let Ok(message) = message else { break };
            if let Ok(message) = serde_json::from_slice(&message) {
                let _ = heard.send(Input::Browser(message));
            }
        }
        let _ = heard.send(Input::Over);
    })?;
    Ok(())
}

fn find() -> Option<PathBuf> {
    if let Some(chosen) = std::env::var_os(BROWSER_VAR) {
        return Some(chosen.into());
    }
    let folders = std::env::var_os("PATH")?;
    let named = BROWSERS.iter().find_map(|name| {
        let mut folders = std::env::split_paths(&folders);
        folders.find_map(|folder| Some(folder.join(name)).filter(|path| path.is_file()))
    });
    named.or_else(|| Some(PathBuf::from(SNAP)).filter(|path| path.exists()))
}

/// Of its own, apart from the browser the person uses. A snap only sees its own folder.
fn profile(browser: &Path, data: &Path) -> PathBuf {
    let snap = browser.starts_with("/snap") || browser.to_string_lossy().contains("/snap/");
    match std::env::home_dir().filter(|_| snap) {
        Some(home) => home.join("snap/chromium/common/mindfultech-slack"),
        None => data.join("call"),
    }
}

fn start(
    browser: &Path,
    origin: &str,
    page: &Page,
    data: &Path,
) -> anyhow::Result<(Child, PipeWriter, PipeReader)> {
    let profile = profile(browser, data);
    std::fs::create_dir_all(&profile)?;
    let (reads, to) = pipe()?;
    let (from, writes) = pipe()?;
    let (width, height) = page.size;

    let mut process = Process::new(browser);
    process
        .arg(format!("--app={origin}{DOOR}"))
        .arg(format!("--user-data-dir={}", profile.display()))
        .arg(format!("--window-size={width},{height}"))
        // The desktop shows the window as one of the app's.
        .arg(format!("--class={APP_ID}"))
        .args([
            "--remote-debugging-pipe",
            "--autoplay-policy=no-user-gesture-required",
            "--force-dark-mode",
            "--no-first-run",
            "--no-default-browser-check",
            "--hide-crash-restore-bubble",
            "--disable-background-networking",
            "--disable-component-update",
            "--disable-sync",
            "--disable-features=Translate,MediaRouter",
            // It keeps no passwords: the keyring has nothing to unlock for it.
            "--password-store=basic",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if x11::is_there() {
        process.arg("--ozone-platform=x11");
    }
    let (reads_fd, writes_fd) = (reads.as_raw_fd(), writes.as_raw_fd());
    // SAFETY: only calls that are allowed between `fork` and `exec`.
    unsafe {
        process.pre_exec(move || {
            // The browser reads from 3 and writes to 4. Copied out of the way first: any of them
            // may already be where the other goes.
            let reads = check(libc::fcntl(reads_fd, libc::F_DUPFD_CLOEXEC, 10))?;
            let writes = check(libc::fcntl(writes_fd, libc::F_DUPFD_CLOEXEC, 10))?;
            check(libc::dup2(reads, 3))?;
            check(libc::dup2(writes, 4))?;
            Ok(())
        });
    }
    let process = process.spawn().context("the browser didn't start")?;
    Ok((process, to, from))
}

fn check(result: i32) -> std::io::Result<i32> {
    match result {
        -1 => Err(std::io::Error::last_os_error()),
        result => Ok(result),
    }
}

/// It was told to close: if it doesn't, it is ended.
fn end(mut process: Child, received: &Receiver<Input>) {
    loop {
        match received.recv_timeout(ENDS) {
            Ok(Input::Over) | Err(RecvTimeoutError::Disconnected) => break,
            Ok(_) => {}
            Err(RecvTimeoutError::Timeout) => {
                let _ = process.kill();
                break;
            }
        }
    }
    let _ = process.wait();
}

// --- The call --------------------------------------------------------------------

/// What an answer of the browser is for.
#[derive(Clone, Copy)]
enum Asked {
    /// Something that has to be in place before the page goes in.
    Prepared,
    Navigation,
    Window,
    Screen,
}

struct Call {
    page: Page,
    /// And not the camera of the settings.
    is_call: bool,
    origin: String,
    events: UnboundedSender<CallEvent>,
    to: PipeWriter,
    pid: u32,
    /// See `webview::port`.
    secret: String,
    last_id: u64,
    asked: HashMap<u64, Asked>,
    /// How many answers the page still waits for at the door.
    preparing: usize,
    /// The page's, once there is one.
    session: Option<String>,
    window_id: Option<i64>,
    /// Where the window was before it was made small.
    normal: Option<Value>,
    small: bool,
    /// The page has spoken since it loaded: what is sent to it now arrives.
    listening: bool,
    waiting: Vec<Value>,
}

impl Call {
    fn new(
        page: Page,
        is_call: bool,
        origin: String,
        events: UnboundedSender<CallEvent>,
        to: PipeWriter,
    ) -> Self {
        Self {
            page,
            is_call,
            origin,
            events,
            to,
            pid: 0,
            secret: webview::secret_name(),
            last_id: 0,
            asked: HashMap::new(),
            preparing: 0,
            session: None,
            window_id: None,
            normal: None,
            small: false,
            listening: false,
            waiting: Vec::new(),
        }
    }

    /// Until the window is closed by the app or gone by itself.
    fn run(&mut self, received: &Receiver<Input>) {
        self.tell(
            "Target.setAutoAttach",
            json!({ "autoAttach": true, "waitForDebuggerOnStart": false, "flatten": true }),
        );
        while let Ok(input) = received.recv() {
            match input {
                Input::App(Command::Close) => {
                    self.tell("Browser.close", json!({}));
                    return;
                }
                Input::App(command) => self.obey(command),
                Input::Browser(message) => {
                    if !self.hear(&message) {
                        return;
                    }
                }
                Input::Over => {
                    if self.session.is_none() {
                        log::warn!("the browser of the calls ended before it had a page");
                        self.fail("Couldn't open the call window.");
                    }
                    return;
                }
            }
        }
    }

    fn send(&self, event: CallEvent) {
        let _ = self.events.unbounded_send(event);
    }

    fn fail(&self, text: &str) {
        self.send(CallEvent::Failed(text.into()));
    }

    /// Something for the browser itself.
    fn tell(&mut self, method: &str, params: Value) -> u64 {
        self.write(json!({ "method": method, "params": params }))
    }

    /// Something for the page.
    fn tell_page(&mut self, method: &str, params: Value) -> u64 {
        let session = self.session.clone();
        self.write(json!({ "method": method, "params": params, "sessionId": session }))
    }

    fn write(&mut self, mut message: Value) -> u64 {
        self.last_id += 1;
        message["id"] = self.last_id.into();
        let mut message = message.to_string().into_bytes();
        message.push(0);
        if self.to.write_all(&message).is_err() {
            // `Input::Over` is on its way.
            log::info!("the browser of the calls doesn't listen any more");
        }
        self.last_id
    }

    fn ask(&mut self, id: u64, what: Asked) {
        self.asked.insert(id, what);
    }

    fn obey(&mut self, command: Command) {
        match command {
            Command::Post(message) if self.listening => self.deliver(&message),
            Command::Post(message) => self.waiting.push(message),
            Command::Small(on) => self.set_small(on),
            Command::Focus => {
                self.set_bounds(json!({ "windowState": "normal" }));
                self.tell_page("Page.bringToFront", json!({}));
                if let Err(err) = x11::focus(self.pid) {
                    log::info!("the call window can't come to the front: {err:#}");
                }
            }
            Command::Hide => self.set_bounds(json!({ "windowState": "minimized" })),
            Command::Close => {}
        }
    }

    fn deliver(&mut self, message: &Value) {
        let script = webview::delivery(message, &self.secret);
        self.tell_page("Runtime.evaluate", json!({ "expression": script }));
    }

    // --- What the browser says ---------------------------------------------------------

    /// `false`: there is no window any more.
    fn hear(&mut self, message: &Value) -> bool {
        if let Some(id) = message["id"].as_u64() {
            if let Some(what) = self.asked.remove(&id) {
                return self.answered(what, message);
            }
            return true;
        }
        let params = &message["params"];
        let of_page = message["sessionId"].as_str() == self.session.as_deref();
        match message["method"].as_str().unwrap_or_default() {
            "Target.attachedToTarget"
                if self.session.is_none() && params["targetInfo"]["type"] == "page" =>
            {
                self.session = params["sessionId"].as_str().map(str::to_owned);
                self.prepare();
            }
            "Target.detachedFromTarget"
                if params["sessionId"].as_str() == self.session.as_deref() =>
            {
                return false;
            }
            "Runtime.bindingCalled" if of_page && params["name"] == BINDING => {
                self.on_page(params["payload"].as_str().unwrap_or_default());
            }
            "Page.javascriptDialogOpening" if of_page => {
                // The person closes the window: the app says when.
                let closes = params["type"] == "beforeunload";
                let answer = json!({ "accept": !closes });
                self.tell_page("Page.handleJavaScriptDialog", answer);
                if closes {
                    self.send(CallEvent::CloseAsked);
                }
            }
            "Page.frameNavigated" if of_page && params["frame"]["parentId"].is_null() => {
                // Another document, which doesn't listen yet.
                self.listening = false;
                let url = params["frame"]["url"].as_str().unwrap_or_default();
                if origin_of(url) != Some(self.origin.as_str()) {
                    log::warn!("the call window went elsewhere");
                    self.fail("Couldn't open the call window. Check your connection.");
                    return true;
                }
            }
            "Inspector.targetCrashed" if of_page => self.fail("The window stopped working."),
            _ => {}
        }
        true
    }

    /// The page is still at the door: everything is put in place before it goes in. Each thing
    /// is answered on its own time, and one that came late would never run.
    fn prepare(&mut self) {
        let port = webview::port(
            &format!("((post) => (text) => post(text))(window.{BINDING})"),
            &self.secret,
        );
        let title = TITLE_SCRIPT.replace("TITLE", &json!(self.page.title).to_string());
        let asks = self.is_call.then(|| CALL_SCRIPT.to_owned());
        let scripts = [Some(port), Some(title), asks, self.page.script.clone()];
        let mut things = vec![
            ("Page.enable", json!({})),
            ("Runtime.enable", json!({})),
            ("Runtime.addBinding", json!({ "name": BINDING })),
        ];
        things.extend(scripts.into_iter().flatten().map(|source| {
            let script = json!({ "source": source });
            ("Page.addScriptToEvaluateOnNewDocument", script)
        }));
        // These, and no other: it isn't asked about any of them.
        let allowed = json!({ "origin": self.origin, "permissions": [
            "audioCapture", "videoCapture", "displayCapture",
        ] });
        let permissions = self.tell("Browser.grantPermissions", allowed);
        self.ask(permissions, Asked::Prepared);
        self.preparing = 1 + things.len();
        for (method, params) in things {
            let thing = self.tell_page(method, params);
            self.ask(thing, Asked::Prepared);
        }
        let window = self.tell_page("Browser.getWindowForTarget", json!({}));
        self.ask(window, Asked::Window);
    }

    fn answered(&mut self, what: Asked, answer: &Value) -> bool {
        let result = &answer["result"];
        match what {
            Asked::Prepared => {
                if let Some(error) = answer["error"]["message"].as_str() {
                    // Without the permissions, it asks as any page would.
                    log::warn!("the call's browser refused something: {error}");
                }
                self.preparing -= 1;
                if self.preparing > 0 {
                    return true;
                }
                let url = json!({ "url": self.page.url });
                let going = self.tell_page("Page.navigate", url);
                self.ask(going, Asked::Navigation);
            }
            Asked::Navigation if !result["errorText"].is_null() => {
                self.fail("Couldn't open the call window. Check your connection.");
            }
            Asked::Navigation => {}
            Asked::Window => self.window_id = result["windowId"].as_i64(),
            Asked::Screen => self.make_small(&result["result"]["value"]),
        }
        true
    }

    fn on_page(&mut self, text: &str) {
        let Some(message) = webview::from_port(text, &self.secret) else {
            return;
        };
        if !std::mem::replace(&mut self.listening, true) {
            // A page nobody has touched is closed without a question.
            let touch = json!({ "expression": "0", "userGesture": true });
            self.tell_page("Runtime.evaluate", touch);
            for message in std::mem::take(&mut self.waiting) {
                self.deliver(&message);
            }
        }
        self.send(CallEvent::Page(message));
    }

    // --- The window ----------------------------------------------------------------------

    fn set_bounds(&mut self, bounds: Value) {
        if let Some(window) = self.window_id {
            self.tell(
                "Browser.setWindowBounds",
                json!({ "windowId": window, "bounds": bounds }),
            );
        }
    }

    fn set_small(&mut self, on: bool) {
        if on == self.small {
            return;
        }
        self.small = on;
        if on {
            const SCREEN: &str = "({ left: screenX, top: screenY, width: outerWidth, \
                height: outerHeight, right: screen.availLeft + screen.availWidth, \
                bottom: screen.availTop + screen.availHeight })";
            let screen = json!({ "expression": SCREEN, "returnByValue": true });
            let asked = self.tell_page("Runtime.evaluate", screen);
            return self.ask(asked, Asked::Screen);
        }
        self.keep_above(false);
        if let Some(normal) = self.normal.take() {
            self.set_bounds(normal);
        }
    }

    fn make_small(&mut self, screen: &Value) {
        let of = |side: &str| screen[side].as_i64().unwrap_or(0) as i32;
        // It was given back its size while the browser answered.
        if !self.small || of("width") == 0 {
            return;
        }
        self.normal = Some(json!({ "left": of("left"), "top": of("top"),
            "width": of("width"), "height": of("height") }));
        let (width, height) = SMALL;
        self.set_bounds(json!({ "windowState": "normal" }));
        self.set_bounds(json!({ "width": width, "height": height,
            "left": of("right") - width - MARGIN, "top": of("bottom") - height - MARGIN }));
        self.keep_above(true);
    }

    fn keep_above(&self, on: bool) {
        if let Err(err) = x11::keep_above(self.pid, on) {
            log::info!("the call window can't stay over the others: {err:#}");
        }
    }
}
