//! What Windows gives and GPUI doesn't: the tray, one copy of the app, sounds,
//! voice messages and where the window goes.

#![cfg(windows)]

pub mod audio;
pub mod clipboard;
pub mod frame;
pub mod instance;
pub mod placement;
pub mod sound;
pub mod tray;
pub mod webcall;
