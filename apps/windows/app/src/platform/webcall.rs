//! The windows with a page of the web in WebView2: a call, one of the web's apps, or a video.
//! Some go inside the app's own window, over a hole left in what it draws ([`Place`]): a
//! child window is always over it. Each exists only while it is used. It has a thread of its own, asleep in `GetMessage`;
//! closing the window ends the thread, and the browser's processes with the last one.

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::mpsc::{Receiver, Sender, channel};

use anyhow::Context as _;
use futures::channel::mpsc::UnboundedSender;
use webview2_com::Microsoft::Web::WebView2::Win32::{
    COREWEBVIEW2_COLOR, COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC, COREWEBVIEW2_PERMISSION_KIND,
    COREWEBVIEW2_PERMISSION_KIND_AUTOPLAY, COREWEBVIEW2_PERMISSION_KIND_CAMERA,
    COREWEBVIEW2_PERMISSION_KIND_MICROPHONE, COREWEBVIEW2_PERMISSION_STATE_ALLOW,
    COREWEBVIEW2_PERMISSION_STATE_DEFAULT, COREWEBVIEW2_PERMISSION_STATE_DENY,
    COREWEBVIEW2_PROCESS_FAILED_KIND, COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED,
    COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED,
    CreateCoreWebView2EnvironmentWithOptions, ICoreWebView2, ICoreWebView2Controller,
    ICoreWebView2Controller2, ICoreWebView2ControllerOptions3, ICoreWebView2Environment,
    ICoreWebView2Environment10, ICoreWebView2EnvironmentOptions, ICoreWebView2Settings6,
};
use webview2_com::{
    AddScriptToExecuteOnDocumentCreatedCompletedHandler,
    ContainsFullScreenElementChangedEventHandler, ContentLoadingEventHandler,
    CoreWebView2EnvironmentOptions, CreateCoreWebView2ControllerCompletedHandler,
    CreateCoreWebView2EnvironmentCompletedHandler, NavigationStartingEventHandler,
    NewWindowRequestedEventHandler, PermissionRequestedEventHandler, ProcessFailedEventHandler,
    WebMessageReceivedEventHandler, take_pwstr,
};
use windows::Win32::Foundation::{
    E_POINTER, ERROR_FILE_NOT_FOUND, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM,
};
use windows::Win32::Graphics::Dwm::{DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute};
use windows::Win32::Graphics::Gdi::{
    BLACK_BRUSH, CreateRectRgn, GetMonitorInfoW, GetStockObject, HBRUSH, HMONITOR,
    MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow, SetWindowRgn, UpdateWindow,
};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForMonitor, GetDpiForWindow,
    MDT_EFFECTIVE_DPI, SetThreadDpiAwarenessContext,
};
use windows::Win32::UI::Shell::{SEE_MASK_NOASYNC, SHELLEXECUTEINFOW, ShellExecuteExW};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GWL_STYLE, GetClientRect,
    GetForegroundWindow, GetMessageW, GetWindowLongPtrW, GetWindowPlacement, HICON, HWND_NOTOPMOST,
    HWND_TOP, HWND_TOPMOST, IDC_ARROW, IMAGE_ICON, IsIconic, IsWindowVisible, IsZoomed,
    LR_DEFAULTSIZE, LR_SHARED, LoadCursorW, LoadImageW, MINMAXINFO, MSG, PostMessageW,
    PostQuitMessage, RegisterClassW, SIZE_MINIMIZED, SW_HIDE, SW_RESTORE, SW_SHOW,
    SW_SHOWMINIMIZED, SW_SHOWNORMAL, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
    SWP_NOZORDER, SWP_SHOWWINDOW, SetForegroundWindow, SetParent, SetWindowLongPtrW,
    SetWindowPlacement, SetWindowPos, ShowWindow, TranslateMessage, WINDOW_EX_STYLE,
    WINDOWPLACEMENT, WM_APP, WM_CLOSE, WM_DESTROY, WM_DPICHANGED, WM_GETMINMAXINFO, WM_MOVE,
    WM_SETFOCUS, WM_SIZE, WNDCLASSW, WS_CHILD, WS_CLIPCHILDREN, WS_CLIPSIBLINGS,
    WS_EX_NOPARENTNOTIFY, WS_OVERLAPPEDWINDOW, WS_POPUP, WS_VISIBLE,
};
use windows::core::{BOOL, Error, HSTRING, Interface as _, PCWSTR, PWSTR, Result, w};

/// Those of the app in apps/desktop (tauri.conf.json): with them, VP9 runs on the graphics
/// card.
const BROWSER_ARGUMENTS: &str = "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection \
                                 --autoplay-policy=no-user-gesture-required";
const CLASS: PCWSTR = w!("ec.mindfultech.slack.native.call");
/// There are commands to obey.
const WAKE: u32 = WM_APP + 1;
const BLACK: COREWEBVIEW2_COLOR = COREWEBVIEW2_COLOR {
    A: 255,
    R: 0,
    G: 0,
    B: 0,
};

// Width and height, in pixels at 100 %.
pub const NORMAL: (i32, i32) = (960, 640);
/// For a whole app of the web.
pub const LARGE: (i32, i32) = (1240, 820);
const SMALL: (i32, i32) = (380, 280);
const LEAST: (i32, i32) = (320, 240);
/// Between the small window and the edges of the screen.
const MARGIN: i32 = 16;

pub struct Page {
    pub url: String,
    pub title: String,
    pub size: (i32, i32),
    /// Runs before anything of each document. It can be read by whoever is in the page: no
    /// secrets here.
    pub script: Option<String>,
    /// Nothing of it is written to the disk, and it shares nothing with the others.
    pub private: bool,
    /// Another origin whose pages may be framed in this one.
    pub frames: Option<String>,
    /// Inside this window, and nowhere until [`CallWindow::place`] says where.
    pub parent: Option<isize>,
}

/// Where a window goes inside its parent, in pixels of the screen: its whole size, and the
/// part of it that is seen (what scrolls out of a list is cut).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Place {
    pub at: (i32, i32),
    pub size: (i32, i32),
    /// Left, top, right and bottom, from its own corner.
    pub seen: (i32, i32, i32, i32),
}

pub enum CallEvent {
    /// Each message of the page, as it is.
    Page(serde_json::Value),
    /// The person closed the window. It stays until [`CallWindow`] is dropped.
    CloseAsked,
    /// The window doesn't exist any more, whatever the reason. The last one.
    Gone,
    /// There is no WebView2, or it died: a short text for the person.
    Failed(String),
}

enum Command {
    Post(HSTRING),
    Small(bool),
    Focus,
    Hide,
    Place(Option<Place>),
    Close,
}

/// Dropping it closes the window and frees everything, without waiting for it.
pub struct CallWindow {
    window: isize,
    commands: Sender<Command>,
}

impl CallWindow {
    /// Returns once there is a window, black: the page comes later, and so do its failures
    /// ([`CallEvent::Failed`]). `data`: the folder where the browser keeps its things.
    pub fn open(
        page: Page,
        data: PathBuf,
        events: UnboundedSender<CallEvent>,
    ) -> anyhow::Result<Self> {
        let origin = origin_of(&page.url)
            .context("it isn't an address")?
            .to_owned();
        let title = HSTRING::from(&page.title);
        let (size, parent) = (page.size, page.parent);
        let (commands, received) = channel();
        let (ready, created) = channel();
        std::thread::Builder::new()
            .name("call".into())
            .spawn(move || {
                run(&title, size, parent, &data, &ready, |window| Call {
                    window,
                    page,
                    origin,
                    events,
                    commands: received,
                    obeying: Cell::new(false),
                    browser: RefCell::new(None),
                    listening: Cell::new(false),
                    waiting: RefCell::new(Vec::new()),
                    normal: Cell::new(None),
                    place: Cell::new(None),
                    full: Cell::new(None),
                });
            })?;
        let window = created.recv().context("the call's thread ended")??;
        Ok(Self { window, commands })
    }

    /// In order. Until the page has said something, and so listens, they wait.
    pub fn post(&self, message: &serde_json::Value) {
        self.send(Command::Post(HSTRING::from(message.to_string())));
    }

    /// Small, over the other windows and in the corner of its screen; or back where it was.
    pub fn set_small(&self, on: bool) {
        self.send(Command::Small(on));
    }

    /// Also shows it, if it was minimized or hidden.
    pub fn focus(&self) {
        self.send(Command::Focus);
    }

    /// The page goes on: it may still be sending the notes of the call.
    pub fn hide(&self) {
        self.send(Command::Hide);
    }

    /// `None`: nowhere for now. What it plays goes on; what it shows, it knows it doesn't.
    pub fn place(&self, place: Option<Place>) {
        self.send(Command::Place(place));
    }

    fn send(&self, command: Command) {
        // It fails when the window is gone, and its handle may be another's by now.
        if self.commands.send(command).is_ok() {
            let window = HWND(self.window as _);
            let _ = unsafe { PostMessageW(Some(window), WAKE, WPARAM(0), LPARAM(0)) };
        }
    }
}

impl Drop for CallWindow {
    fn drop(&mut self) {
        self.send(Command::Close);
    }
}

// --- The thread ------------------------------------------------------------------

thread_local! {
    /// The call of this thread. Windows and WebView2 only call from it, often one inside
    /// another: whoever needs it takes a copy, and nothing is held borrowed meanwhile.
    static CALL: RefCell<Option<Rc<Call>>> = const { RefCell::new(None) };
}

fn current() -> Option<Rc<Call>> {
    CALL.with_borrow(Clone::clone)
}

struct Call {
    window: HWND,
    page: Page,
    origin: String,
    events: UnboundedSender<CallEvent>,
    commands: Receiver<Command>,
    obeying: Cell<bool>,
    browser: RefCell<Option<Browser>>,
    /// The page has spoken since it loaded: what is sent to it now arrives.
    listening: Cell<bool>,
    waiting: RefCell<Vec<HSTRING>>,
    /// Where the window was before it was made small.
    normal: Cell<Option<WINDOWPLACEMENT>>,
    /// The last place it was given inside its parent.
    place: Cell<Option<Place>>,
    /// It fills the screen: its style and where it was before.
    full: Cell<Option<(isize, WINDOWPLACEMENT)>>,
}

#[derive(Clone)]
struct Browser {
    controller: ICoreWebView2Controller,
    page: ICoreWebView2,
}

fn run(
    title: &HSTRING,
    size: (i32, i32),
    parent: Option<isize>,
    data: &Path,
    ready: &Sender<anyhow::Result<isize>>,
    call: impl FnOnce(HWND) -> Call,
) {
    unsafe {
        let com = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let events = match create_window(title, size, parent) {
            Ok(window) => {
                let call = Rc::new(call(window));
                CALL.set(Some(call.clone()));
                let _ = ready.send(Ok(window.0 as isize));
                if parent.is_none() {
                    let _ = ShowWindow(window, SW_SHOWNORMAL);
                    let _ = UpdateWindow(window);
                    let _ = SetForegroundWindow(window);
                }
                if let Err(err) = create_browser(data) {
                    call.fail(&err);
                }
                let mut message = MSG::default();
                while GetMessageW(&mut message, None, 0, 0).0 > 0 {
                    let _ = TranslateMessage(&message);
                    DispatchMessageW(&message);
                }
                CALL.take();
                Some(call.events.clone())
            }
            Err(err) => {
                let _ = ready.send(Err(err.into()));
                None
            }
        };
        if com.is_ok() {
            CoUninitialize();
        }
        if let Some(events) = events {
            let _ = events.unbounded_send(CallEvent::Gone);
        }
    }
}

unsafe extern "system" fn on_message(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if current().is_some_and(|call| call.on_message(message, wparam, lparam)) {
        return LRESULT(0);
    }
    unsafe { DefWindowProcW(window, message, wparam, lparam) }
}

impl Call {
    fn send(&self, event: CallEvent) {
        let _ = self.events.unbounded_send(event);
    }

    fn fail(&self, err: &Error) {
        log::warn!("the call window has no browser: {}", err.code());
        self.send(CallEvent::Failed(
            if err.code() == ERROR_FILE_NOT_FOUND.to_hresult() {
                "This needs Microsoft Edge WebView2, and it isn't installed.".into()
            } else {
                format!("Couldn't open the window ({}).", err.code())
            },
        ));
    }

    fn browser(&self) -> Option<Browser> {
        self.browser.borrow().clone()
    }

    fn on_message(&self, message: u32, wparam: WPARAM, lparam: LPARAM) -> bool {
        let window = self.window;
        unsafe {
            match message {
                WAKE => self.obey(),
                WM_CLOSE => self.send(CallEvent::CloseAsked),
                WM_SIZE => {
                    let Some(Browser { controller, .. }) = self.browser() else {
                        return true;
                    };
                    // Minimized, it draws nothing and the call goes on.
                    let minimized = wparam.0 as u32 == SIZE_MINIMIZED;
                    let _ = controller.SetIsVisible(!minimized);
                    let mut area = RECT::default();
                    if !minimized && GetClientRect(window, &mut area).is_ok() {
                        let _ = controller.SetBounds(area);
                    }
                }
                WM_MOVE => {
                    if let Some(browser) = self.browser() {
                        let _ = browser.controller.NotifyParentWindowPositionChanged();
                    }
                }
                WM_SETFOCUS => {
                    if let Some(browser) = self.browser() {
                        let reason = COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC;
                        let _ = browser.controller.MoveFocus(reason);
                    }
                }
                WM_DPICHANGED => {
                    // Windows says where it goes, to look as large as on the other screen.
                    let to = *(lparam.0 as *const RECT);
                    let (width, height) = (to.right - to.left, to.bottom - to.top);
                    let flags = SWP_NOZORDER | SWP_NOACTIVATE;
                    let _ = SetWindowPos(window, None, to.left, to.top, width, height, flags);
                }
                WM_GETMINMAXINFO => {
                    let (x, y) = scaled(LEAST, GetDpiForWindow(window));
                    (*(lparam.0 as *mut MINMAXINFO)).ptMinTrackSize = POINT { x, y };
                }
                WM_DESTROY => {
                    // Closing the only page of its data folder ends the browser's processes,
                    // and lets go of the handlers.
                    if let Some(browser) = self.browser.take() {
                        let _ = browser.controller.Close();
                    }
                    PostQuitMessage(0);
                }
                _ => return false,
            }
        }
        true
    }

    fn obey(&self) {
        // Some commands let other messages in, and the next command has to wait its turn.
        if self.obeying.replace(true) {
            return;
        }
        while let Ok(command) = self.commands.try_recv() {
            unsafe {
                match command {
                    Command::Post(message) => self.post(message),
                    Command::Small(on) => self.set_small(on),
                    Command::Focus => {
                        let minimized = IsIconic(self.window).as_bool();
                        let how = if minimized { SW_RESTORE } else { SW_SHOW };
                        let _ = ShowWindow(self.window, how);
                        let _ = SetForegroundWindow(self.window);
                    }
                    Command::Hide => {
                        let _ = ShowWindow(self.window, SW_HIDE);
                    }
                    Command::Place(place) => {
                        self.place.set(place);
                        if self.full.get().is_none() {
                            self.settle();
                        }
                    }
                    Command::Close => {
                        let _ = DestroyWindow(self.window);
                        return;
                    }
                }
            }
        }
        self.obeying.set(false);
    }

    /// Goes to its place inside the parent.
    fn settle(&self) {
        let window = self.window;
        unsafe {
            let Some(Place { at, size, seen }) = self.place.get() else {
                let _ = ShowWindow(window, SW_HIDE);
                if let Some(browser) = self.browser() {
                    let _ = browser.controller.SetIsVisible(false);
                }
                return;
            };
            // Windows keeps the region, and frees it.
            let whole = seen == (0, 0, size.0, size.1);
            let region = match whole {
                true => None,
                false => Some(CreateRectRgn(seen.0, seen.1, seen.2, seen.3)),
            };
            let _ = SetWindowRgn(window, region, true);
            let flags = SWP_NOACTIVATE | SWP_SHOWWINDOW;
            let top = Some(HWND_TOP);
            let _ = SetWindowPos(window, top, at.0, at.1, size.0, size.1, flags);
            if let Some(browser) = self.browser() {
                let _ = browser.controller.SetIsVisible(true);
            }
        }
    }

    /// The page fills the screen with something of it, or no longer.
    fn fill(&self, on: bool) {
        let window = self.window;
        unsafe {
            if on == self.full.get().is_some() {
                return;
            }
            let parent = self.page.parent.map(|parent| HWND(parent as _));
            if let Some((style, was)) = self.full.take() {
                SetWindowLongPtrW(window, GWL_STYLE, style);
                let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_FRAMECHANGED;
                if parent.is_some() {
                    let _ = SetParent(window, parent);
                    let _ = SetWindowPos(window, None, 0, 0, 0, 0, flags);
                    self.settle();
                } else {
                    let _ = SetWindowPos(window, None, 0, 0, 0, 0, flags);
                    let _ = SetWindowPlacement(window, &was);
                }
                return;
            }
            let mut was = WINDOWPLACEMENT {
                length: size_of::<WINDOWPLACEMENT>() as u32,
                ..Default::default()
            };
            let _ = GetWindowPlacement(window, &mut was);
            let screen = screen(MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST));
            self.full
                .set(Some((GetWindowLongPtrW(window, GWL_STYLE), was)));
            let _ = SetWindowRgn(window, None, false);
            if parent.is_some() {
                let _ = SetParent(window, None);
            }
            SetWindowLongPtrW(window, GWL_STYLE, (WS_POPUP | WS_VISIBLE).0 as isize);
            let (width, height) = (screen.right - screen.left, screen.bottom - screen.top);
            let flags = SWP_FRAMECHANGED | SWP_SHOWWINDOW;
            let top = Some(HWND_TOP);
            let _ = SetWindowPos(window, top, screen.left, screen.top, width, height, flags);
            let _ = SetForegroundWindow(window);
        }
    }

    fn post(&self, message: HSTRING) {
        match self.browser().filter(|_| self.listening.get()) {
            Some(browser) => {
                if let Err(err) = unsafe { browser.page.PostWebMessageAsJson(&message) } {
                    log::warn!("the call's page wasn't told something: {}", err.code());
                }
            }
            None => self.waiting.borrow_mut().push(message),
        }
    }

    fn set_small(&self, on: bool) {
        let window = self.window;
        unsafe {
            // Hidden, the call is over: changing its place would show it again.
            if !IsWindowVisible(window).as_bool() || on == self.normal.get().is_some() {
                return;
            }
            if let Some(mut place) = self.normal.take() {
                if place.showCmd == SW_SHOWMINIMIZED.0 as u32 {
                    place.showCmd = SW_SHOWNORMAL.0 as u32;
                }
                let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE;
                let _ = SetWindowPos(window, Some(HWND_NOTOPMOST), 0, 0, 0, 0, flags);
                let _ = SetWindowPlacement(window, &place);
                return;
            }
            let mut place = WINDOWPLACEMENT {
                length: size_of::<WINDOWPLACEMENT>() as u32,
                ..Default::default()
            };
            if GetWindowPlacement(window, &mut place).is_err() {
                return;
            }
            self.normal.set(Some(place));
            if IsZoomed(window).as_bool() || IsIconic(window).as_bool() {
                let _ = ShowWindow(window, SW_SHOWNORMAL);
            }
            let dpi = GetDpiForWindow(window);
            let area = work_area(MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST));
            let (width, height) = scaled(SMALL, dpi);
            let (margin, _) = scaled((MARGIN, MARGIN), dpi);
            let (x, y) = (area.right - width - margin, area.bottom - height - margin);
            let over = Some(HWND_TOPMOST);
            let _ = SetWindowPos(window, over, x, y, width, height, SWP_NOACTIVATE);
        }
    }

    // --- The page ----------------------------------------------------------------

    fn start(&self, controller: ICoreWebView2Controller) -> Result<()> {
        unsafe {
            controller
                .cast::<ICoreWebView2Controller2>()?
                .SetDefaultBackgroundColor(BLACK)?;
            let page = controller.CoreWebView2()?;
            restrict(&page)?;
            listen(&page)?;
            let mut area = RECT::default();
            GetClientRect(self.window, &mut area)?;
            controller.SetBounds(area)?;
            let seen = match self.page.parent {
                Some(_) => self.place.get().is_some(),
                None => !IsIconic(self.window).as_bool(),
            };
            controller.SetIsVisible(seen)?;
            self.browser.replace(Some(Browser {
                controller: controller.clone(),
                page: page.clone(),
            }));
            match &self.page.script {
                None => self.go(&page)?,
                // The page waits for its script to be in place.
                Some(script) => {
                    let placed = AddScriptToExecuteOnDocumentCreatedCompletedHandler::create(
                        Box::new(|result, _| {
                            result?;
                            let Some(call) = current() else { return Ok(()) };
                            match call.browser() {
                                Some(browser) => call.go(&browser.page),
                                None => Ok(()),
                            }
                        }),
                    );
                    page.AddScriptToExecuteOnDocumentCreated(&HSTRING::from(script), &placed)?;
                }
            }
            // Inside the app, the person goes on writing. It fails if the window isn't in front.
            if self.page.parent.is_none() {
                let _ = controller.MoveFocus(COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC);
            }
        }
        Ok(())
    }

    fn go(&self, page: &ICoreWebView2) -> Result<()> {
        unsafe { page.Navigate(&HSTRING::from(&self.page.url)) }
    }

    fn is_ours(&self, url: &str) -> bool {
        origin_of(url) == Some(self.origin.as_str())
    }

    fn on_page(&self, source: &str, json: &str) {
        if !self.is_ours(source) {
            log::warn!("a message for the call window from elsewhere");
            return;
        }
        let Ok(message) = serde_json::from_str(json) else {
            return;
        };
        self.listening.set(true);
        for message in self.waiting.take() {
            self.post(message);
        }
        self.send(CallEvent::Page(message));
    }

    fn on_process_failed(&self, kind: COREWEBVIEW2_PROCESS_FAILED_KIND) {
        // The others (graphics, sound…) start again by themselves, and a page that is slow to
        // answer usually does in the end: neither is worth a call.
        let ends = kind == COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED
            || kind == COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED;
        log::warn!("a process of the call window failed: {}", kind.0);
        if ends {
            self.send(CallEvent::Failed("The window stopped working.".into()));
        }
    }
}

// --- WebView2 --------------------------------------------------------------------

fn create_browser(data: &Path) -> Result<()> {
    unsafe {
        let options = CoreWebView2EnvironmentOptions::default();
        options.set_additional_browser_arguments(BROWSER_ARGUMENTS.into());
        let options: ICoreWebView2EnvironmentOptions = options.into();
        let created =
            CreateCoreWebView2EnvironmentCompletedHandler::create(Box::new(|result, made| {
                if let Some(call) = current()
                    && let Err(err) = result
                        .and_then(|()| made.ok_or_else(|| Error::from(E_POINTER)))
                        .and_then(|environment| {
                            create_controller(call.window, &environment, call.page.private)
                        })
                {
                    call.fail(&err);
                }
                Ok(())
            }));
        let data = HSTRING::from(data);
        CreateCoreWebView2EnvironmentWithOptions(PCWSTR::null(), &data, &options, &created)
    }
}

fn create_controller(
    window: HWND,
    environment: &ICoreWebView2Environment,
    private: bool,
) -> Result<()> {
    unsafe {
        let created =
            CreateCoreWebView2ControllerCompletedHandler::create(Box::new(|result, made| {
                if let Some(call) = current()
                    && let Err(err) = result
                        .and_then(|()| made.ok_or_else(|| Error::from(E_POINTER)))
                        .and_then(|controller| call.start(controller))
                {
                    call.fail(&err);
                }
                Ok(())
            }));
        // Black from the start: set afterwards, white can be seen for a moment.
        environment
            .cast::<ICoreWebView2Environment10>()
            .and_then(|environment| {
                let options = environment.CreateCoreWebView2ControllerOptions()?;
                options.SetIsInPrivateModeEnabled(private)?;
                options
                    .cast::<ICoreWebView2ControllerOptions3>()?
                    .SetDefaultBackgroundColor(BLACK)?;
                environment.CreateCoreWebView2ControllerWithOptions(window, &options, &created)
            })
            // A WebView2 from before 2025. It can't promise to write nothing down.
            .or_else(|err| match private {
                true => Err(err),
                false => environment.CreateCoreWebView2Controller(window, &created),
            })
    }
}

/// The page is a window of the app and not a browser: nothing of one is left. If any of it
/// can't be turned off, there is no page.
fn restrict(page: &ICoreWebView2) -> Result<()> {
    unsafe {
        let settings = page.Settings()?.cast::<ICoreWebView2Settings6>()?;
        settings.SetAreDevToolsEnabled(false)?;
        settings.SetAreDefaultContextMenusEnabled(false)?;
        settings.SetAreBrowserAcceleratorKeysEnabled(false)?;
        settings.SetAreHostObjectsAllowed(false)?;
        settings.SetIsStatusBarEnabled(false)?;
        settings.SetIsPasswordAutosaveEnabled(false)?;
        settings.SetIsGeneralAutofillEnabled(false)?;
        settings.SetIsZoomControlEnabled(false)?;
        settings.SetIsPinchZoomEnabled(false)?;
        settings.SetIsSwipeNavigationEnabled(false)
    }
}

/// Each handler refuses first and allows afterwards: what fails halfway stays refused.
fn listen(page: &ICoreWebView2) -> Result<()> {
    let mut token = 0;
    unsafe {
        let going = NavigationStartingEventHandler::create(Box::new(|_, args| {
            let Some(args) = args else { return Ok(()) };
            args.SetCancel(true)?;
            let url = text(|it| args.Uri(it))?;
            if current().is_some_and(|call| call.is_ours(&url)) {
                return args.SetCancel(false);
            }
            if flag(|it| args.IsUserInitiated(it))? {
                open_in_browser(url);
            }
            Ok(())
        }));
        page.add_NavigationStarting(&going, &mut token)?;

        let framed = NavigationStartingEventHandler::create(Box::new(|_, args| {
            let Some(args) = args else { return Ok(()) };
            args.SetCancel(true)?;
            let url = text(|it| args.Uri(it))?;
            let fits = current().is_some_and(|call| {
                let origin = origin_of(&url);
                call.is_ours(&url) || (origin.is_some() && origin == call.page.frames.as_deref())
            });
            args.SetCancel(!fits)
        }));
        page.add_FrameNavigationStarting(&framed, &mut token)?;

        // Another document, which doesn't listen yet.
        let loading = ContentLoadingEventHandler::create(Box::new(|_, _| {
            if let Some(call) = current() {
                call.listening.set(false);
            }
            Ok(())
        }));
        page.add_ContentLoading(&loading, &mut token)?;

        let opening = NewWindowRequestedEventHandler::create(Box::new(|_, args| {
            let Some(args) = args else { return Ok(()) };
            // Handled, with no window given: none opens.
            args.SetHandled(true)?;
            if flag(|it| args.IsUserInitiated(it))? {
                open_in_browser(text(|it| args.Uri(it))?);
            }
            Ok(())
        }));
        page.add_NewWindowRequested(&opening, &mut token)?;

        // Copying after a click isn't asked about; reading the clipboard is, and refused.
        let asking = PermissionRequestedEventHandler::create(Box::new(|_, args| {
            let Some(args) = args else { return Ok(()) };
            args.SetState(COREWEBVIEW2_PERMISSION_STATE_DENY)?;
            let url = text(|it| args.Uri(it))?;
            if !current().is_some_and(|call| call.is_ours(&url)) {
                return Ok(());
            }
            let mut kind = COREWEBVIEW2_PERMISSION_KIND::default();
            args.PermissionKind(&mut kind)?;
            if kind == COREWEBVIEW2_PERMISSION_KIND_MICROPHONE
                || kind == COREWEBVIEW2_PERMISSION_KIND_CAMERA
            {
                args.SetState(COREWEBVIEW2_PERMISSION_STATE_ALLOW)?;
            } else if kind == COREWEBVIEW2_PERMISSION_KIND_AUTOPLAY {
                // Already allowed by the arguments: refused here, the others wouldn't be heard.
                args.SetState(COREWEBVIEW2_PERMISSION_STATE_DEFAULT)?;
            }
            Ok(())
        }));
        page.add_PermissionRequested(&asking, &mut token)?;

        let filling = ContainsFullScreenElementChangedEventHandler::create(Box::new(|page, _| {
            if let (Some(call), Some(page)) = (current(), page) {
                call.fill(flag(|it| page.ContainsFullScreenElement(it))?);
            }
            Ok(())
        }));
        page.add_ContainsFullScreenElementChanged(&filling, &mut token)?;

        let speaking = WebMessageReceivedEventHandler::create(Box::new(|_, args| {
            if let (Some(call), Some(args)) = (current(), args) {
                let source = text(|it| args.Source(it))?;
                call.on_page(&source, &text(|it| args.WebMessageAsJson(it))?);
            }
            Ok(())
        }));
        page.add_WebMessageReceived(&speaking, &mut token)?;

        let failing = ProcessFailedEventHandler::create(Box::new(|_, args| {
            if let (Some(call), Some(args)) = (current(), args) {
                let mut kind = COREWEBVIEW2_PROCESS_FAILED_KIND::default();
                args.ProcessFailedKind(&mut kind)?;
                call.on_process_failed(kind);
            }
            Ok(())
        }));
        page.add_ProcessFailed(&failing, &mut token)
    }
}

fn text(read: impl FnOnce(*mut PWSTR) -> Result<()>) -> Result<String> {
    let mut value = PWSTR::null();
    read(&mut value)?;
    Ok(take_pwstr(value))
}

fn flag(read: impl FnOnce(*mut BOOL) -> Result<()>) -> Result<bool> {
    let mut value = BOOL::default();
    read(&mut value)?;
    Ok(value.as_bool())
}

/// `https://name:port` of an address as browsers write it. Compared whole, so that nothing
/// that only looks like the app's passes.
pub fn origin_of(url: &str) -> Option<&str> {
    let host = url.find("://")? + 3;
    let end = url[host..].find(['/', '\\', '?', '#']);
    Some(&url[..end.map_or(url.len(), |end| host + end)])
}

/// Only web pages. On a thread: Windows may take a while, and lets other messages in.
fn open_in_browser(url: String) {
    if !url.starts_with("https://") && !url.starts_with("http://") {
        return;
    }
    let spawned = std::thread::Builder::new()
        .name("link".into())
        .spawn(move || unsafe {
            let com = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let url = HSTRING::from(url);
            let mut request = SHELLEXECUTEINFOW {
                cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
                // The thread ends right after: everything has to be done by then.
                fMask: SEE_MASK_NOASYNC,
                lpFile: PCWSTR(url.as_ptr()),
                nShow: SW_SHOWNORMAL.0,
                ..Default::default()
            };
            if let Err(err) = ShellExecuteExW(&mut request) {
                log::warn!("couldn't open a link: {}", err.code());
            }
            if com.is_ok() {
                CoUninitialize();
            }
        });
    if let Err(err) = spawned {
        log::warn!("couldn't start a thread: {err}");
    }
}

// --- The window ------------------------------------------------------------------

/// Not shown yet, in the middle of the screen where the person is.
fn create_window(title: &HSTRING, size: (i32, i32), parent: Option<isize>) -> Result<HWND> {
    unsafe {
        let module = GetModuleHandleW(None)?;
        // Resource 1 of the executable (app.rc).
        let id = PCWSTR(std::ptr::without_provenance(1));
        let how = LR_DEFAULTSIZE | LR_SHARED;
        let icon = LoadImageW(Some(module.into()), id, IMAGE_ICON, 0, 0, how)?;
        // It fails if it is already registered, and then it is the same one.
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(on_message),
            hInstance: module.into(),
            hIcon: HICON(icon.0),
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            hbrBackground: HBRUSH(GetStockObject(BLACK_BRUSH).0),
            lpszClassName: CLASS,
            ..Default::default()
        });

        if let Some(parent) = parent {
            // The parent's thread waits for this one: nothing may ask it anything meanwhile.
            return CreateWindowExW(
                WS_EX_NOPARENTNOTIFY,
                CLASS,
                title,
                WS_CHILD | WS_CLIPSIBLINGS | WS_CLIPCHILDREN,
                0,
                0,
                1,
                1,
                Some(HWND(parent as _)),
                None,
                Some(module.into()),
                None,
            );
        }

        let monitor = MonitorFromWindow(GetForegroundWindow(), MONITOR_DEFAULTTONEAREST);
        let area = work_area(monitor);
        let (mut dpi, mut same) = (96, 96);
        let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut same);
        let (width, height) = scaled(size, dpi);
        let width = width.min(area.right - area.left);
        let height = height.min(area.bottom - area.top);
        let window = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            CLASS,
            title,
            WS_OVERLAPPEDWINDOW,
            (area.left + area.right - width) / 2,
            (area.top + area.bottom - height) / 2,
            width,
            height,
            None,
            None,
            Some(module.into()),
            None,
        )?;
        let dark = BOOL::from(true);
        let _ = DwmSetWindowAttribute(
            window,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            (&raw const dark).cast(),
            size_of::<BOOL>() as u32,
        );
        Ok(window)
    }
}

/// The screen without the taskbar.
fn work_area(monitor: HMONITOR) -> RECT {
    monitor_info(monitor).rcWork
}

/// The whole of it.
fn screen(monitor: HMONITOR) -> RECT {
    monitor_info(monitor).rcMonitor
}

fn monitor_info(monitor: HMONITOR) -> MONITORINFO {
    let any = RECT {
        left: 0,
        top: 0,
        right: 1280,
        bottom: 720,
    };
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        rcMonitor: any,
        rcWork: any,
        ..Default::default()
    };
    // It fails if the screen has just been unplugged, and leaves what there was.
    let _ = unsafe { GetMonitorInfoW(monitor, &mut info) };
    info
}

fn scaled((width, height): (i32, i32), dpi: u32) -> (i32, i32) {
    let scale = |it: i32| it * dpi as i32 / 96;
    (scale(width), scale(height))
}

#[cfg(test)]
mod tests {
    use super::origin_of;

    #[test]
    fn only_the_whole_origin_counts() {
        let app = Some("https://app.example");
        assert_eq!(origin_of("https://app.example/call/native?x=1"), app);
        assert_eq!(origin_of("https://app.example"), app);
        assert_eq!(
            origin_of("http://localhost:4310/call"),
            Some("http://localhost:4310")
        );
        for other in [
            "http://app.example/",
            "https://app.example:8443/",
            "https://app.example.evil.example/",
            "https://app.example@evil.example/",
            "https://evil.example/https://app.example/",
            "https://evil.example\\https://app.example/",
            "blob:https://app.example/1",
            "about:blank",
            "",
        ] {
            assert_ne!(origin_of(other), app, "{other}");
        }
    }
}
