//! The same as the modules of Windows, with what a Linux desktop has: D-Bus, PulseAudio (or
//! PipeWire, which speaks its language), GStreamer, WebKitGTK and a Chromium for the calls.

pub mod audio;
mod bus;
mod chromium;
pub mod clipboard;
pub mod frame;
pub mod instance;
pub mod notify;
pub mod placement;
pub mod sound;
pub mod tray;
pub mod webcall;
mod webkit;
mod x11;
