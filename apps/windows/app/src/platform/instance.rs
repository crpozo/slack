//! One copy of the app per person signed in to Windows.

use futures::channel::mpsc::UnboundedSender;
use windows::Win32::Foundation::{
    CloseHandle, E_ACCESSDENIED, ERROR_ALREADY_EXISTS, GetLastError, HANDLE, WAIT_OBJECT_0,
};
use windows::Win32::System::Threading::{
    CreateEventW, INFINITE, OpenMutexW, SYNCHRONIZATION_SYNCHRONIZE, SetEvent, WaitForSingleObject,
};
use windows::Win32::UI::WindowsAndMessaging::{ASFW_ANY, AllowSetForegroundWindow};
use windows::core::{PCWSTR, w};

use super::TrayEvent;

/// Whoever creates it is the first copy; the others only set it. `Local`: of this session.
const SHOW: PCWSTR = w!(r"Local\ec.mindfultech.slack.native.show");
/// Against a server on this computer it is another app: it runs beside the real one.
const SHOW_LOCAL: PCWSTR = w!(r"Local\ec.mindfultech.slack.native.local.show");
/// `<identifier>-sim`, from tauri-plugin-single-instance.
const OLD_APP: PCWSTR = w!("ec.mindfultech.slack-sim");

/// This is the only copy. It holds until the process ends, not until it is dropped.
pub struct Instance {
    show: Option<HANDLE>,
}

/// `None`: another one runs, and it was asked to show itself.
pub fn acquire() -> Option<Instance> {
    let name = match std::env::var_os(slack_core::config::LOCAL_SERVER_VAR) {
        Some(_) => SHOW_LOCAL,
        None => SHOW,
    };
    let (show, last_error) = unsafe {
        let show = CreateEventW(None, false, false, name);
        (show, GetLastError())
    };
    let show = match show {
        Ok(show) => show,
        Err(err) => {
            log::warn!("couldn't tell whether the app is already open: {err}");
            return Some(Instance { show: None });
        }
    };
    if last_error != ERROR_ALREADY_EXISTS {
        return Some(Instance { show: Some(show) });
    }
    unsafe {
        // The person just opened this copy, so it may hand over the right to be in front.
        let _ = AllowSetForegroundWindow(ASFW_ANY);
        let _ = SetEvent(show);
        let _ = CloseHandle(show);
    }
    None
}

impl Instance {
    /// Sends [`TrayEvent::Open`] each time the app is opened again, also if that
    /// happened before this call. Its thread sleeps in between.
    pub fn on_show(&self, sender: UnboundedSender<TrayEvent>) {
        let Some(show) = self.show else { return };
        let show = show.0 as isize;
        let spawned = std::thread::Builder::new()
            .name("instance".into())
            .stack_size(256 * 1024)
            .spawn(move || {
                let show = HANDLE(show as _);
                while unsafe { WaitForSingleObject(show, INFINITE) } == WAIT_OBJECT_0 {
                    if sender.unbounded_send(TrayEvent::Open(None)).is_err() {
                        break;
                    }
                }
            });
        if let Err(err) = spawned {
            log::warn!("opening the app again won't show it: {err}");
        }
    }
}

/// The Tauri app (apps/desktop) is open. Only looks: creating its mutex would make it
/// believe it is already running.
pub fn old_app_running() -> bool {
    match unsafe { OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, false, OLD_APP) } {
        Ok(mutex) => {
            let _ = unsafe { CloseHandle(mutex) };
            true
        }
        // It is there, but runs as administrator.
        Err(err) => err.code() == E_ACCESSDENIED,
    }
}
