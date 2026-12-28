//! The web app's dark theme, and the settings that keep a window nobody
//! touches from ever being drawn again.

use gpui::{App, Hsla, Rgba, rgb, rgba};
use gpui_base::{ColorTokens, ScrollbarMode, ScrollbarTheme, Theme, ThemeAppearance};

pub const BACKGROUND: u32 = 0x1a1d21;
pub const SIDEBAR: u32 = 0x15171b;
pub const RAISED: u32 = 0x222529;
pub const HOVER: u32 = 0x26292e;
pub const BORDER: u32 = 0x2f3338;
pub const TEXT: u32 = 0xd6d8db;
pub const STRONG: u32 = 0xf4f5f6;
pub const MUTED: u32 = 0x9a9da3;
pub const ACCENT: u32 = 0x81c5b9;
pub const ON_ACCENT: u32 = 0x0e1512;
pub const DANGER: u32 = 0xe5667d;
pub const ONLINE: u32 = 0x40b375;

pub fn color(hex: u32) -> Rgba {
    rgb(hex)
}

pub fn install(cx: &mut App) {
    let theme = Theme::global_mut(cx);
    theme.appearance = ThemeAppearance::Dark;
    let mut colors = ColorTokens::dark();
    let hsla = |hex: u32| Hsla::from(rgb(hex));
    colors.background = hsla(BACKGROUND);
    colors.foreground = hsla(TEXT);
    colors.surface = hsla(RAISED);
    colors.muted_foreground = hsla(MUTED);
    colors.primary = hsla(ACCENT);
    colors.border = hsla(BORDER);
    colors.selection = rgba(0x81c5b955).into();
    theme.tokens.colors = colors;
    // A blinking caret redraws the window twice a second for as long as it has
    // the focus, which in a chat is always.
    theme.cursor_blink = gpui_base::input::CursorBlink::steady();
    // Never fades in or out.
    theme.scrollbar = ScrollbarTheme::new().with_mode(ScrollbarMode::Always);
}
