//! The web app's two themes (`apps/web/src/styles.css`), and the settings that keep a
//! window nobody touches from ever being drawn again.

use std::sync::atomic::{AtomicBool, Ordering};

use gpui::{App, Hsla, Rgba, rgb};
use gpui_base::{ColorTokens, ScrollbarMode, ScrollbarTheme, Theme, ThemeAppearance};

/// A colour of the design: what it is in the dark theme and in the light one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Token {
    dark: u32,
    light: u32,
}

const fn token(dark: u32, light: u32) -> Token {
    Token { dark, light }
}

pub const BACKGROUND: Token = token(0x1a1d21, 0xffffff);
pub const SIDEBAR: Token = token(0x1b1f24, 0xf4f5f7);
/// Other people's messages, fields and what floats over the rest.
pub const RAISED: Token = token(0x222529, 0xf4f5f7);
pub const HOVER: Token = token(0x2c2f34, 0xebedf0);
pub const BORDER: Token = token(0x35373b, 0xdddfe2);
pub const TEXT: Token = token(0xf8f8f8, 0x1d1c1d);
pub const STRONG: Token = TEXT;
pub const MUTED: Token = token(0xababad, 0x616061);
/// Fills. What is written on them is [`ON_ACCENT`].
pub const PRIMARY: Token = token(0x81c5b9, 0x81c5b9);
/// The same green as text, on the page.
pub const ACCENT: Token = token(0x81c5b9, 0x2e7468);
pub const ON_ACCENT: Token = token(0x000000, 0x000000);
pub const SKY: Token = token(0x85bfe9, 0x1264a3);
pub const WARNING: Token = token(0xf4c95c, 0x9a6700);
pub const DANGER: Token = token(0xe57373, 0xc62828);
pub const ONLINE: Token = token(0x2bac76, 0x1a7f54);
/// On sky, green, amber and red.
pub const ON_COLOR: Token = token(0x0e0d12, 0xffffff);

static LIGHT: AtomicBool = AtomicBool::new(false);

pub fn is_light() -> bool {
    LIGHT.load(Ordering::Relaxed)
}

pub fn color(token: Token) -> Rgba {
    rgb(if is_light() { token.light } else { token.dark })
}

/// The colour, this much of it (0 to 1).
pub fn tint(token: Token, alpha: f32) -> Rgba {
    Rgba {
        a: alpha,
        ..color(token)
    }
}

/// Sets the colours. The caller has the windows drawn again.
pub fn install(light: bool, cx: &mut App) {
    LIGHT.store(light, Ordering::Relaxed);
    let theme = Theme::global_mut(cx);
    let (appearance, mut colors) = match light {
        true => (ThemeAppearance::Light, ColorTokens::light()),
        false => (ThemeAppearance::Dark, ColorTokens::dark()),
    };
    let hsla = |token| Hsla::from(color(token));
    theme.appearance = appearance;
    colors.background = hsla(BACKGROUND);
    colors.foreground = hsla(TEXT);
    colors.surface = hsla(RAISED);
    colors.muted_foreground = hsla(MUTED);
    colors.primary = hsla(ACCENT);
    colors.border = hsla(BORDER);
    colors.selection = tint(PRIMARY, 0.33).into();
    theme.tokens.colors = colors;
    // A blinking caret redraws the window twice a second for as long as it has
    // the focus, which in a chat is always.
    theme.cursor_blink = gpui_base::input::CursorBlink::steady();
    // Never fades in or out.
    theme.scrollbar = ScrollbarTheme::new().with_mode(ScrollbarMode::Always);
}
