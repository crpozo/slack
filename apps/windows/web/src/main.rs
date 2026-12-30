//! A window with a page of the web: a board, the calendar, a video of a message. It is a
//! process of its own, that the app starts when one is opened: closing it frees everything,
//! and the app itself never loads WebKit.
//!
//! `slack_core::webview` has what it is told and what it says.

#[cfg(target_os = "linux")]
mod window;

#[cfg(target_os = "linux")]
fn main() {
    window::run();
}

/// On Windows the same is done with WebView2, inside the app (`app/src/platform/webcall.rs`).
#[cfg(not(target_os = "linux"))]
fn main() {}
