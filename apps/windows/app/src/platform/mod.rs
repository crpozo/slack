//! What the system gives and GPUI doesn't: the tray, one copy of the app, notifications, sounds,
//! voice messages, windows with a page of the web, and where the window goes. The same modules
//! with the same names for Windows (here) and for Linux (`linux/`).

#[cfg(windows)]
pub mod audio;
#[cfg(windows)]
pub mod clipboard;
#[cfg(windows)]
pub mod frame;
#[cfg(windows)]
pub mod instance;
#[cfg(windows)]
pub mod notify;
#[cfg(windows)]
pub mod placement;
#[cfg(windows)]
pub mod sound;
#[cfg(windows)]
pub mod tray;
#[cfg(windows)]
pub mod webcall;

mod ring;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub use linux::{audio, clipboard, frame, instance, notify, placement, sound, tray, webcall};

/// From the icon next to the clock, or from another copy of the app that was just opened.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TrayEvent {
    Open(Activation),
    Quit,
}

/// Where a window goes inside the app's, in pixels of the screen: its whole size, and the part of
/// it that is seen (what scrolls out of a list is cut). Only Windows can put one there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(target_os = "linux", allow(dead_code))]
pub struct Place {
    pub at: (i32, i32),
    pub size: (i32, i32),
    /// Left, top, right and bottom, from its own corner.
    pub seen: (i32, i32, i32, i32),
}

/// The right to be in front, which Wayland hands over with each click. Windows needs none.
pub type Activation = Option<String>;

/// Something unread: a dot in the lower right corner of a square icon. The pixels have their
/// alpha last, and `red` is in the same order as the rest.
fn paint_dot(pixels: &mut [[u8; 4]], size: usize, red: [f32; 3]) {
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
        for (channel, red) in pixel.iter_mut().zip(red) {
            *channel = ((red * dot + f32::from(*channel) * below) / alpha).round() as u8;
        }
        pixel[3] = (alpha * 255.).round() as u8;
    }
}
