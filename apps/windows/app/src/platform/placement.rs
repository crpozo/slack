//! The window as Windows sees it, and the two things asked of Explorer.
//!
//! Nothing here calls into GPUI's window before returning: it handles those messages
//! at once, and would find the app already in use.

use std::path::Path;

use gpui::{Bounds, Pixels, Window, WindowBounds, point, px, size};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use serde::{Deserialize, Serialize};
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Gdi::{
    MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTONULL, MonitorFromRect,
};
use windows::Win32::System::Com::{
    COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize,
};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, GetSystemMetricsForDpi, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetFocus, SetFocus};
use windows::Win32::UI::Shell::{ILCreateFromPathW, ILFree, SHOpenFolderAndSelectItems};
use windows::Win32::UI::WindowsAndMessaging::{
    GetForegroundWindow, GetWindowPlacement, GetWindowRect, IsIconic, SM_CXPADDEDBORDER,
    SM_CXSIZEFRAME, SW_HIDE, SW_RESTORE, SW_SHOW, SW_SHOWMAXIMIZED, SW_SHOWMINIMIZED,
    SW_SHOWNORMAL, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, SetForegroundWindow, SetWindowPos,
    ShowWindow, ShowWindowAsync, WINDOWPLACEMENT, WPF_RESTORETOMAXIMIZED,
};
use windows::core::HSTRING;

use super::Activation;

/// The window's handle, for what only Windows can be asked and for the windows inside it.
pub fn handle_of(window: &Window) -> Option<isize> {
    match HasWindowHandle::window_handle(window).ok()?.as_raw() {
        RawWindowHandle::Win32(handle) => Some(handle.hwnd.get()),
        _ => None,
    }
}

/// The keyboard, back from a window inside this one. Not from another program's.
pub fn focus(window: &Window) {
    let Some(hwnd) = handle_of(window) else {
        return;
    };
    let window = HWND(hwnd as _);
    unsafe {
        if GetFocus() != window && GetForegroundWindow() == window {
            let _ = SetFocus(Some(window));
        }
    }
}

pub fn hide(window: &Window) {
    let Some(hwnd) = handle_of(window) else {
        return;
    };
    let _ = unsafe { ShowWindowAsync(HWND(hwnd as _), SW_HIDE) };
}

/// Restores it if it was minimized, and brings it to the front.
pub fn show(window: &Window, _: Activation) {
    let Some(hwnd) = handle_of(window) else {
        return;
    };
    // From another thread, `ShowWindow` waits for the window's own to be free, and it
    // must be visible before it can go to the front.
    on_a_thread("show", move || {
        let window = HWND(hwnd as _);
        unsafe {
            let command = if IsIconic(window).as_bool() {
                SW_RESTORE
            } else {
                SW_SHOW
            };
            let _ = ShowWindow(window, command);
            let _ = SetForegroundWindow(window);
        }
    });
}

/// Where the window goes when it isn't maximized, in physical pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Placement {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub maximized: bool,
}

impl Placement {
    /// As GPUI counts them: by the scale of the screen it is on, and only what is seen. Windows
    /// adds a border around it that is not, but for its last pixel.
    pub fn logical(&self) -> Bounds<Pixels> {
        let frame = RECT {
            left: self.x,
            top: self.y,
            right: self.x.saturating_add(self.width),
            bottom: self.y.saturating_add(self.height),
        };
        let (mut dpi, mut same) = (96, 96);
        let _ = unsafe {
            let monitor = MonitorFromRect(&frame, MONITOR_DEFAULTTONEAREST);
            GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut same)
        };
        let border = |part| unsafe { GetSystemMetricsForDpi(part, dpi) };
        let unseen = border(SM_CXSIZEFRAME) + border(SM_CXPADDEDBORDER) - 1;
        let to = |pixels: i32| px(pixels as f32 * 96. / dpi as f32);
        Bounds::new(
            point(to(self.x + unseen), to(self.y)),
            size(to(self.width - 2 * unseen), to(self.height - unseen)),
        )
    }
}

/// Also right for a window that is hidden or minimized.
pub fn save(window: &Window, path: &Path) {
    let Some(hwnd) = handle_of(window) else {
        return;
    };
    let mut found = WINDOWPLACEMENT {
        length: size_of::<WINDOWPLACEMENT>() as u32,
        ..Default::default()
    };
    if unsafe { GetWindowPlacement(HWND(hwnd as _), &mut found) }.is_err() {
        return;
    }
    let is = |command: i32| found.showCmd == command as u32;
    let mut frame = found.rcNormalPosition;
    if is(SW_SHOWNORMAL.0) {
        // The other one doesn't count a taskbar at the top or on the left: the window would
        // move a little each time.
        let _ = unsafe { GetWindowRect(HWND(hwnd as _), &mut frame) };
    }
    let placement = Placement {
        x: frame.left,
        y: frame.top,
        width: frame.right - frame.left,
        height: frame.bottom - frame.top,
        maximized: is(SW_SHOWMAXIMIZED.0)
            || is(SW_SHOWMINIMIZED.0) && found.flags.0 & WPF_RESTORETOMAXIMIZED.0 != 0,
    };
    let written = serde_json::to_vec(&placement)
        .map_err(std::io::Error::from)
        .and_then(|json| std::fs::write(path, json));
    if let Err(err) = written {
        log::warn!("couldn't keep the window's position: {}", err.kind());
    }
}

/// `None` too if its screen is gone.
pub fn restore(path: &Path) -> Option<Placement> {
    let placement: Placement = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
    if placement.width <= 0 || placement.height <= 0 {
        return None;
    }
    // Its title bar has to be on a screen, or nobody could move it.
    let title_bar = RECT {
        left: placement.x,
        top: placement.y,
        right: placement.x.saturating_add(placement.width),
        bottom: placement.y.saturating_add(32),
    };
    let monitor = unsafe { MonitorFromRect(&title_bar, MONITOR_DEFAULTTONULL) };
    (!monitor.is_invalid()).then_some(placement)
}

impl Placement {
    /// What it opens with. One that isn't maximized is opened anywhere and then moved: GPUI's
    /// positions depend on each screen's scale.
    pub fn bounds(&self) -> Option<WindowBounds> {
        let maximized = self.maximized;
        maximized.then(|| WindowBounds::Maximized(self.logical()))
    }

    /// The window still hasn't been shown.
    pub fn apply(self, window: &Window) {
        if let Some(hwnd) = handle_of(window).filter(|_| !self.maximized) {
            move_to(hwnd, self);
        }
    }
}

/// Moves the window there, also before it is first shown. Not for one that opens maximized:
/// this may arrive after it is shown, and would leave it with the size it has when it isn't.
fn move_to(hwnd: isize, to: Placement) {
    on_a_thread("place", move || {
        let window = HWND(hwnd as _);
        let flags = SWP_NOZORDER | SWP_NOACTIVATE;
        unsafe {
            // First to its screen: if the scale is another there, the size changes on arrival.
            let _ = SetWindowPos(window, None, to.x, to.y, 0, 0, flags | SWP_NOSIZE);
            let _ = SetWindowPos(window, None, to.x, to.y, to.width, to.height, flags);
        }
    });
}

/// Opens Explorer with the file selected.
pub fn reveal(path: &Path) {
    let path = path.to_owned();
    on_a_thread("reveal", move || {
        with_com(|| {
            if let Err(err) = select_in_explorer(&path) {
                log::warn!("couldn't show the file in its folder: {}", err.code());
            }
        });
    });
}

fn select_in_explorer(path: &Path) -> windows::core::Result<()> {
    unsafe {
        let item = ILCreateFromPathW(&HSTRING::from(path));
        if item.is_null() {
            return Err(windows::core::Error::from_thread());
        }
        // With no items inside it, what is given is the file: its folder opens.
        let shown = SHOpenFolderAndSelectItems(item, None, 0);
        ILFree(Some(item.cast_const()));
        shown
    }
}

/// Explorer's calls can take seconds and let other messages in meanwhile.
fn on_a_thread(name: &str, work: impl FnOnce() + Send + 'static) {
    let spawned = std::thread::Builder::new().name(name.into()).spawn(work);
    if let Err(err) = spawned {
        log::warn!("couldn't start a thread: {err}");
    }
}

fn with_com(work: impl FnOnce()) {
    unsafe {
        let started = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
        work();
        if started.is_ok() {
            CoUninitialize();
        }
    }
}
