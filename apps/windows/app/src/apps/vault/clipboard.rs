//! Copying a password: Windows is told to leave it out of the clipboard's history and of the
//! other devices, and it is wiped after a while unless something else was copied since.

use std::time::Duration;

use gpui::{App, Global, Subscription, Task, Window};
use slack_core::apps::vault::SHOWN_SECONDS;
use windows::Win32::Foundation::{HANDLE, HWND};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardSequenceNumber, OpenClipboard,
    RegisterClipboardFormatW, SetClipboardData,
};
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows::Win32::System::Ole::CF_UNICODETEXT;
use windows::core::{Owned, PCWSTR, w};
use zeroize::Zeroizing;

use crate::ui::handle_of;

/// Read by Windows and by the programs that keep what is copied. The first only has to be
/// there; the others say no with a zero.
const PRIVATE: [PCWSTR; 3] = [
    w!("ExcludeClipboardContentFromMonitorProcessing"),
    w!("CanIncludeInClipboardHistory"),
    w!("CanUploadToCloudClipboard"),
];
/// Another program may have the clipboard open for a moment.
const TRIES: u32 = 5;

/// The last password copied. The password itself isn't kept: what the clipboard counts says
/// whether it is still there.
struct Copied {
    _goes: Task<()>,
    _quitting: Subscription,
}

impl Global for Copied {}

/// `false`: the clipboard couldn't be used.
pub fn copy(password: &str, window: &Window, cx: &mut App) -> bool {
    let Some(count) = handle_of(window).and_then(|owner| put(password, owner)) else {
        return false;
    };
    let _goes = cx.spawn(async move |cx| {
        let timer = |seconds: u64| cx.background_executor().timer(Duration::from_secs(seconds));
        timer(SHOWN_SECONDS).await;
        while !wipe(count) {
            timer(1).await;
        }
    });
    // Nobody would wipe it afterwards.
    let _quitting = cx.on_app_quit(move |_| {
        wipe(count);
        std::future::ready(())
    });
    cx.set_global(Copied { _goes, _quitting });
    true
}

/// How many times the clipboard had changed once it had the password.
fn put(password: &str, owner: isize) -> Option<u32> {
    // Never more units than bytes: it doesn't grow, which would leave a copy behind.
    let mut text = Zeroizing::new(Vec::<u16>::with_capacity(password.len() + 1));
    text.extend(password.encode_utf16());
    text.push(0);

    let clipboard = Clipboard::open(Some(owner))?;
    // SAFETY: it is open, by this window.
    unsafe { EmptyClipboard() }.ok()?;
    for name in PRIVATE {
        // SAFETY: the names are constants, with their zero at the end.
        let format = unsafe { RegisterClipboardFormatW(name) };
        set(format, &[0, 0])?;
    }
    set(u32::from(CF_UNICODETEXT.0), &text)?;
    drop(clipboard);
    // SAFETY: it only reads a number.
    Some(unsafe { GetClipboardSequenceNumber() })
}

fn set(format: u32, data: &[u16]) -> Option<()> {
    // SAFETY: the memory has room for all of `data`, and it is ours until Windows takes it.
    unsafe {
        let memory = Owned::new(GlobalAlloc(GMEM_MOVEABLE, size_of_val(data)).ok()?);
        let at = GlobalLock(*memory);
        if at.is_null() {
            return None;
        }
        std::ptr::copy_nonoverlapping(data.as_ptr(), at.cast::<u16>(), data.len());
        // It answers with an "error" that says there is none.
        let _ = GlobalUnlock(*memory);
        SetClipboardData(format, Some(HANDLE((*memory).0))).ok()?;
        std::mem::forget(memory);
    }
    Some(())
}

/// Empties the clipboard if nothing was copied since `count`. `false`: it couldn't yet.
fn wipe(count: u32) -> bool {
    // SAFETY: it only reads a number.
    let changed = || unsafe { GetClipboardSequenceNumber() } != count;
    if changed() {
        return true;
    }
    let Some(_clipboard) = Clipboard::open(None) else {
        return false;
    };
    // Again, now that nobody else can write in it.
    // SAFETY: it is open.
    changed() || unsafe { EmptyClipboard() }.is_ok()
}

/// The clipboard, open; dropping it closes it.
struct Clipboard;

impl Clipboard {
    fn open(owner: Option<isize>) -> Option<Self> {
        let owner = owner.map(|window| HWND(window as _));
        for _ in 0..TRIES {
            // SAFETY: the window is this app's.
            if unsafe { OpenClipboard(owner) }.is_ok() {
                return Some(Self);
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        None
    }
}

impl Drop for Clipboard {
    fn drop(&mut self) {
        // SAFETY: it was opened by `open`.
        let _ = unsafe { CloseClipboard() };
    }
}
