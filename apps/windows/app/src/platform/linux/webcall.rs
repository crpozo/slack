//! The windows with a page of the web: a call, one of the web's apps, or a video. Each exists
//! only while it is used, and none of them runs inside the app: WebKitGTK shows the pages, in a
//! process of ours (`webkit.rs`), and a Chromium the calls (`chromium.rs`), because the WebKit
//! of the distributions comes without WebRTC.

use std::path::PathBuf;

use futures::channel::mpsc::UnboundedSender;
use serde_json::Value;

use super::{chromium, webkit};
use crate::platform::Place;

// Width and height, in pixels at 100 %.
pub const NORMAL: (i32, i32) = (960, 640);
/// For a whole app of the web.
pub const LARGE: (i32, i32) = (1240, 820);

pub struct Page {
    pub url: String,
    pub title: String,
    pub size: (i32, i32),
    /// Runs before anything of each document. It can be read by whoever is in the page: no
    /// secrets here.
    pub script: Option<String>,
    /// Nothing of it is written to the disk, and it shares nothing with the others. Always so
    /// but in a call, which remembers its camera and its microphone.
    pub private: bool,
    /// Another origin whose pages may be framed in this one.
    pub frames: Option<String>,
    /// Never: Wayland lets no program put its window inside another's.
    pub parent: Option<isize>,
}

pub enum CallEvent {
    /// Each message of the page, as it is.
    Page(Value),
    /// The person closed the window. It stays until [`CallWindow`] is dropped.
    CloseAsked,
    /// The window doesn't exist any more, whatever the reason. The last one.
    Gone,
    /// There is no browser, or it died: a short text for the person.
    Failed(String),
}

/// Dropping it closes the window and frees everything, without waiting for it.
pub struct CallWindow(Shown);

enum Shown {
    Page(webkit::Window),
    Call(chromium::Window),
}

impl CallWindow {
    /// The window comes a moment later, and so do its failures ([`CallEvent::Failed`]). `data`:
    /// the folder where the browser of the calls keeps its things.
    pub fn open(
        page: Page,
        data: PathBuf,
        events: UnboundedSender<CallEvent>,
    ) -> anyhow::Result<Self> {
        Ok(Self(match page.private {
            true => Shown::Page(webkit::Window::open(page, events)?),
            false => Shown::Call(chromium::Window::open(page, data, events)?),
        }))
    }

    /// In order. Until the page has said something, and so listens, they wait.
    pub fn post(&self, message: &Value) {
        match &self.0 {
            Shown::Page(window) => window.post(message),
            Shown::Call(window) => window.post(message),
        }
    }

    /// Small, over the other windows and in the corner of its screen; or back where it was.
    pub fn set_small(&self, on: bool) {
        if let Shown::Call(window) = &self.0 {
            window.set_small(on);
        }
    }

    /// Also shows it, if it was minimized or hidden.
    pub fn focus(&self) {
        match &self.0 {
            Shown::Page(window) => window.focus(),
            Shown::Call(window) => window.focus(),
        }
    }

    /// Only for one inside another.
    pub fn place(&self, _: Option<Place>) {}

    /// The page goes on: it may still be sending the notes of the call.
    pub fn hide(&self) {
        match &self.0 {
            Shown::Page(window) => window.hide(),
            Shown::Call(window) => window.hide(),
        }
    }
}
