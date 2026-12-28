//! The web app's icons and logo, inside the program. The icons are `icons.tsx`'s and
//! lucide's (ISC licence), one file each.

use std::borrow::Cow;

use gpui::{AssetSource, SharedString, Styled as _, Svg, px, svg};

use crate::theme::{self, color};

macro_rules! icons {
    ($($icon:ident = $file:literal),* $(,)?) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum Icon {
            $($icon),*
        }

        impl Icon {
            fn path(self) -> &'static str {
                match self {
                    $(Self::$icon => concat!("icons/", $file, ".svg")),*
                }
            }
        }

        const FILES: &[(&str, &[u8])] = &[
            (LOGO, include_bytes!("../assets/logo.png")),
            $((
                concat!("icons/", $file, ".svg"),
                include_bytes!(concat!("../assets/icons/", $file, ".svg")),
            )),*
        ];
    };
}

pub const LOGO: &str = "logo.png";

icons! {
    Alert = "alert",
    Archive = "archive",
    ArrowDown = "arrow-down",
    ArrowLeft = "arrow-left",
    ArrowRight = "arrow-right",
    ArrowUp = "arrow-up",
    Bell = "bell",
    Book = "book",
    Bot = "bot",
    Briefcase = "briefcase",
    Browser = "browser",
    Calendar = "calendar",
    Captions = "captions",
    Chart = "chart",
    Check = "check",
    Building = "building",
    CheckCheck = "check-check",
    CheckCircle = "check-circle",
    ChevronDown = "chevron-down",
    ChevronLeft = "chevron-left",
    ChevronRight = "chevron-right",
    ChevronUp = "chevron-up",
    Circle = "circle",
    Clock = "clock",
    Close = "close",
    Code = "code",
    Coins = "coins",
    Compass = "compass",
    Copy = "copy",
    Cpu = "cpu",
    Database = "database",
    Download = "download",
    External = "external",
    Eye = "eye",
    EyeOff = "eye-off",
    File = "file",
    Filter = "filter",
    Fingerprint = "fingerprint",
    Flag = "flag",
    Folder = "folder",
    Github = "github",
    Globe = "globe",
    Grid = "grid",
    Grip = "grip",
    Hash = "hash",
    Headphones = "headphones",
    Heart = "heart",
    History = "history",
    Image = "image",
    Info = "info",
    Kanban = "kanban",
    Key = "key",
    Layers = "layers",
    LifeBuoy = "life-buoy",
    Link = "link",
    List = "list",
    Lock = "lock",
    LogOut = "log-out",
    Mail = "mail",
    Markdown = "markdown",
    Maximize = "maximize",
    Megaphone = "megaphone",
    Message = "message",
    Mic = "mic",
    Monitor = "monitor",
    Moon = "moon",
    More = "more",
    Music = "music",
    Newspaper = "newspaper",
    PanelClose = "panel-close",
    PanelOpen = "panel-open",
    Paperclip = "paperclip",
    Pause = "pause",
    PenTool = "pen-tool",
    Pencil = "pencil",
    Phone = "phone",
    Pin = "pin",
    PinOff = "pin-off",
    Play = "play",
    Plus = "plus",
    Puzzle = "puzzle",
    Quote = "quote",
    Refresh = "refresh",
    Repeat = "repeat",
    Reply = "reply",
    Rocket = "rocket",
    Sales = "sales",
    Search = "search",
    Send = "send",
    Settings = "settings",
    Share = "share",
    SkipBack = "skip-back",
    SkipForward = "skip-forward",
    Smartphone = "smartphone",
    Smile = "smile",
    SmilePlus = "smile-plus",
    Sparkles = "sparkles",
    Speaker = "speaker",
    Star = "star",
    Stop = "stop",
    Sun = "sun",
    Table = "table",
    Tag = "tag",
    Target = "target",
    Terminal = "terminal",
    Tools = "tools",
    Trash = "trash",
    TrendingUp = "trending-up",
    Umbrella = "umbrella",
    Undo = "undo",
    Upload = "upload",
    User = "user",
    UserMinus = "user-minus",
    UserPlus = "user-plus",
    Users = "users",
    Video = "video",
    Wand = "wand",
    Whatsapp = "whatsapp",
    Zap = "zap",
}

/// An icon, in grey unless told another colour: it doesn't take the one of the text around it.
pub fn icon(icon: Icon, side: f32) -> Svg {
    svg()
        .path(icon.path())
        .size(px(side))
        .flex_none()
        .text_color(color(theme::MUTED))
}

pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> gpui::Result<Option<Cow<'static, [u8]>>> {
        let file = FILES.iter().find(|(name, _)| *name == path);
        Ok(file.map(|(_, bytes)| Cow::Borrowed(*bytes)))
    }

    fn list(&self, path: &str) -> gpui::Result<Vec<SharedString>> {
        let names = FILES.iter().map(|(name, _)| *name);
        Ok(names
            .filter(|name| name.starts_with(path))
            .map(Into::into)
            .collect())
    }
}
