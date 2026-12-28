//! The icon next to the clock. A thread of its own with a hidden window, asleep
//! in `GetMessage` until Windows has something to say.

use std::cell::{Cell, OnceCell};
use std::sync::mpsc::{SyncSender, sync_channel};
use std::thread::JoinHandle;

use anyhow::Context as _;
use futures::channel::mpsc::UnboundedSender;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BITMAPINFO, BITMAPINFOHEADER, CreateBitmap, CreateCompatibleDC, DIB_RGB_COLORS, DeleteDC,
    DeleteObject, GetDIBits,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NIM_SETVERSION,
    NIN_SELECT, NOTIFY_ICON_MESSAGE, NOTIFYICON_VERSION_4, NOTIFYICONDATAW, NOTIFYICONDATAW_0,
    Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreateIconIndirect, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyIcon,
    DestroyMenu, DispatchMessageW, GetIconInfo, GetMessageW, GetSystemMetrics, HICON, ICONINFO,
    IMAGE_ICON, LR_DEFAULTCOLOR, LoadImageW, MF_STRING, MSG, PostMessageW, PostQuitMessage,
    RegisterClassW, RegisterWindowMessageW, SM_CXSMICON, SetForegroundWindow, SetMenuDefaultItem,
    TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenu, WM_APP, WM_CLOSE, WM_CONTEXTMENU,
    WM_DESTROY, WM_NULL, WNDCLASSW, WS_EX_TOOLWINDOW, WS_POPUP,
};
use windows::core::{PCWSTR, w};

const NAME: &str = "MindfulTech Slack";
const CLASS: PCWSTR = w!("ec.mindfultech.slack.native.tray");
/// From the icon: what the mouse or the keyboard did on it.
const ICON_EVENT: u32 = WM_APP + 1;
/// From [`Tray::set_unread`]: the count.
const SET_UNREAD: u32 = WM_APP + 2;
/// Enter on the icon (`NIN_SELECT | NINF_KEY`).
const NIN_KEYSELECT: u32 = NIN_SELECT + 1;
const MENU_OPEN: usize = 1;
const MENU_QUIT: usize = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayEvent {
    Open,
    Quit,
}

pub struct Tray {
    window: isize,
    thread: Option<JoinHandle<()>>,
}

impl Tray {
    pub fn new(events: UnboundedSender<TrayEvent>) -> anyhow::Result<Self> {
        let (ready, started) = sync_channel(1);
        let thread = std::thread::Builder::new()
            .name("tray".into())
            .stack_size(256 * 1024)
            .spawn(move || run(events, &ready))?;
        let window = started.recv().context("the tray's thread ended")??;
        Ok(Self {
            window,
            thread: Some(thread),
        })
    }

    pub fn set_unread(&self, count: u32) {
        self.post(SET_UNREAD, count as usize);
    }

    fn post(&self, message: u32, value: usize) {
        let window = HWND(self.window as _);
        let _ = unsafe { PostMessageW(Some(window), message, WPARAM(value), LPARAM(0)) };
    }
}

impl Drop for Tray {
    /// Waits for the icon to be gone: Windows leaves it there if the process ends first.
    fn drop(&mut self) {
        self.post(WM_CLOSE, 0);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

thread_local! {
    /// The window's state. Never borrowed mutably: showing the menu and calling the shell
    /// both let other messages in.
    static ICON: OnceCell<Icon> = const { OnceCell::new() };
}

struct Icon {
    window: HWND,
    events: UnboundedSender<TrayEvent>,
    plain: HICON,
    dotted: HICON,
    unread: Cell<u32>,
    /// What Explorer announces when it starts again, without our icon.
    taskbar_created: u32,
}

fn run(events: UnboundedSender<TrayEvent>, ready: &SyncSender<anyhow::Result<isize>>) {
    match create(events) {
        Ok(window) => {
            let _ = ready.send(Ok(window.0 as isize));
        }
        Err(err) => {
            let _ = ready.send(Err(err));
            return;
        }
    }
    // It fails if Explorer isn't up yet; `taskbar_created` adds it then.
    ICON.with(|icon| {
        if let Some(icon) = icon.get() {
            icon.add();
        }
    });
    let mut message = MSG::default();
    unsafe {
        while GetMessageW(&mut message, None, 0, 0).0 > 0 {
            DispatchMessageW(&message);
        }
    }
}

fn create(events: UnboundedSender<TrayEvent>) -> anyhow::Result<HWND> {
    unsafe {
        let module = GetModuleHandleW(None)?;
        let size = GetSystemMetrics(SM_CXSMICON);
        // Resource 1 of the executable (app.rc).
        let id = PCWSTR(std::ptr::without_provenance(1));
        let icon = LoadImageW(
            Some(module.into()),
            id,
            IMAGE_ICON,
            size,
            size,
            LR_DEFAULTCOLOR,
        )?;
        let plain = HICON(icon.0);
        let dotted = with_dot(plain, size)?;
        // It fails if it is already registered, and then it is the same one.
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(on_message),
            hInstance: module.into(),
            lpszClassName: CLASS,
            ..Default::default()
        });
        // A window of the desktop and not a message-only one, which wouldn't hear that
        // Explorer has started again. It is never shown.
        let window = CreateWindowExW(
            WS_EX_TOOLWINDOW,
            CLASS,
            w!(""),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(module.into()),
            None,
        )?;
        let state = Icon {
            window,
            events,
            plain,
            dotted,
            unread: Cell::new(0),
            taskbar_created: RegisterWindowMessageW(w!("TaskbarCreated")),
        };
        ICON.with(|icon| {
            let _ = icon.set(state);
        });
        Ok(window)
    }
}

unsafe extern "system" fn on_message(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let handled = ICON.with(|icon| {
        icon.get()
            .is_some_and(|icon| icon.on_message(message, wparam, lparam))
    });
    if handled {
        return LRESULT(0);
    }
    // WM_CLOSE ends here, and this destroys the window.
    unsafe { DefWindowProcW(window, message, wparam, lparam) }
}

impl Icon {
    fn on_message(&self, message: u32, wparam: WPARAM, lparam: LPARAM) -> bool {
        match message {
            ICON_EVENT => match lparam.0 as u32 & 0xffff {
                NIN_SELECT | NIN_KEYSELECT => self.send(TrayEvent::Open),
                WM_CONTEXTMENU => {
                    // Signed: a screen on the left of the main one has negative positions.
                    let x = wparam.0 as u16 as i16;
                    let y = (wparam.0 >> 16) as u16 as i16;
                    self.show_menu(x.into(), y.into());
                }
                _ => {}
            },
            SET_UNREAD => {
                let count = wparam.0 as u32;
                if self.unread.replace(count) != count {
                    self.notify(NIM_MODIFY);
                }
            }
            WM_DESTROY => {
                self.notify(NIM_DELETE);
                unsafe {
                    let _ = DestroyIcon(self.plain);
                    let _ = DestroyIcon(self.dotted);
                    PostQuitMessage(0);
                }
            }
            _ if message == self.taskbar_created => self.add(),
            _ => return false,
        }
        true
    }

    fn send(&self, event: TrayEvent) {
        let _ = self.events.unbounded_send(event);
    }

    fn add(&self) {
        self.notify(NIM_ADD);
        self.notify(NIM_SETVERSION);
    }

    fn notify(&self, message: NOTIFY_ICON_MESSAGE) {
        let unread = self.unread.get();
        let tip = match unread {
            0 => NAME.to_owned(),
            _ => format!("{NAME}: {unread} unread"),
        };
        let mut data = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.window,
            uID: 1,
            uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP,
            uCallbackMessage: ICON_EVENT,
            hIcon: if unread > 0 { self.dotted } else { self.plain },
            Anonymous: NOTIFYICONDATAW_0 {
                uVersion: NOTIFYICON_VERSION_4,
            },
            ..Default::default()
        };
        // The last one stays 0: it ends the text.
        let room = data.szTip.len() - 1;
        for (to, unit) in data.szTip[..room].iter_mut().zip(tip.encode_utf16()) {
            *to = unit;
        }
        let _ = unsafe { Shell_NotifyIconW(message, &data) };
    }

    fn show_menu(&self, x: i32, y: i32) {
        let picked = unsafe {
            let Ok(menu) = CreatePopupMenu() else { return };
            let _ = AppendMenuW(menu, MF_STRING, MENU_OPEN, w!("Open"));
            let _ = AppendMenuW(menu, MF_STRING, MENU_QUIT, w!("Quit"));
            let _ = SetMenuDefaultItem(menu, MENU_OPEN as u32, 0);
            // Without this and the empty message after it, a click elsewhere doesn't close it.
            let _ = SetForegroundWindow(self.window);
            let flags = TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON;
            let picked = TrackPopupMenu(menu, flags, x, y, None, self.window, None);
            let _ = PostMessageW(Some(self.window), WM_NULL, WPARAM(0), LPARAM(0));
            let _ = DestroyMenu(menu);
            picked.0 as usize
        };
        match picked {
            MENU_OPEN => self.send(TrayEvent::Open),
            MENU_QUIT => self.send(TrayEvent::Quit),
            _ => {}
        }
    }
}

/// A copy of `icon` with a red dot in its lower right corner.
fn with_dot(icon: HICON, size: i32) -> anyhow::Result<HICON> {
    // Blue, green, red and alpha, from the top left.
    let mut pixels = vec![[0_u8; 4]; (size * size) as usize];
    let rows = unsafe {
        let mut parts = ICONINFO::default();
        GetIconInfo(icon, &mut parts)?;
        let mut format = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: size,
                biHeight: -size,
                biPlanes: 1,
                biBitCount: 32,
                ..Default::default()
            },
            ..Default::default()
        };
        let context = CreateCompatibleDC(None);
        let rows = GetDIBits(
            context,
            parts.hbmColor,
            0,
            size as u32,
            Some(pixels.as_mut_ptr().cast()),
            &mut format,
            DIB_RGB_COLORS,
        );
        let _ = DeleteDC(context);
        let _ = DeleteObject(parts.hbmColor.into());
        let _ = DeleteObject(parts.hbmMask.into());
        rows
    };
    anyhow::ensure!(rows == size, "the icon can't be read");
    paint_dot(&mut pixels, size as usize);
    // All zeros: the alpha of each pixel decides. Its rows take whole 16-bit words.
    let mask = vec![0_u8; ((size + 15) / 16 * 2 * size) as usize];
    unsafe {
        let mask = CreateBitmap(size, size, 1, 1, Some(mask.as_ptr().cast()));
        let color = CreateBitmap(size, size, 1, 32, Some(pixels.as_ptr().cast()));
        let icon = CreateIconIndirect(&ICONINFO {
            fIcon: true.into(),
            hbmMask: mask,
            hbmColor: color,
            ..Default::default()
        });
        let _ = DeleteObject(mask.into());
        let _ = DeleteObject(color.into());
        Ok(icon?)
    }
}

fn paint_dot(pixels: &mut [[u8; 4]], size: usize) {
    const RED: [f32; 3] = [60., 60., 235.];
    let radius = size as f32 * 0.28;
    let center = size as f32 - radius;
    for (i, pixel) in pixels.iter_mut().enumerate() {
        let x = (i % size) as f32 + 0.5 - center;
        let y = (i / size) as f32 + 0.5 - center;
        // How much of the pixel the dot covers: its edge is smooth.
        let dot = (radius + 0.5 - x.hypot(y)).clamp(0., 1.);
        if dot == 0. {
            continue;
        }
        let below = f32::from(pixel[3]) / 255. * (1. - dot);
        let alpha = dot + below;
        for (channel, red) in pixel.iter_mut().zip(RED) {
            *channel = ((red * dot + f32::from(*channel) * below) / alpha).round() as u8;
        }
        pixel[3] = (alpha * 255.).round() as u8;
    }
}
