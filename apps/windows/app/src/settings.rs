//! What this person chose on this computer.

use gpui::{App, Global};
use serde::{Deserialize, Serialize};
use slack_core::session::data_dir;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub sounds: bool,
    pub notifications: bool,
    /// Of the sounds, from 0 to 1.
    pub volume: f32,
    pub light: bool,
    /// The sidebar as a rail of icons.
    pub rail: bool,
    /// The sidebar's archived channels and tools, unfolded.
    pub archived_open: bool,
    pub tools_open: bool,
    /// Of the music rooms, from 0 to 100.
    pub music_volume: u8,
    /// Where their player was left.
    pub music_place: Option<(f32, f32)>,
    /// Of the news read aloud.
    pub news_rate: f64,
    /// The chat about the news shows beside them.
    pub news_chat: bool,
    /// The last breaking story that was closed.
    pub news_alert: Option<String>,
    /// The channels that show their board beside them.
    pub boards_open: Vec<String>,
    /// How wide what goes beside the conversation is: a thread, a board.
    pub thread_width: f32,
    pub board_width: f32,
    /// How wide the sidebar is, when it isn't a rail.
    pub sidebar_width: f32,
    /// Most recent first.
    pub recent_emoji: Vec<String>,
    /// Of hands and people, from 1 (light) to 5 (dark); 0: as they come.
    pub skin_tone: u8,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            sounds: true,
            notifications: true,
            volume: 1.,
            light: false,
            rail: false,
            archived_open: false,
            tools_open: true,
            music_volume: 60,
            music_place: None,
            news_rate: 1.,
            news_chat: false,
            news_alert: None,
            boards_open: Vec::new(),
            thread_width: 400.,
            board_width: 500.,
            sidebar_width: 288.,
            recent_emoji: Vec::new(),
            skin_tone: 0,
        }
    }
}

impl Global for Settings {}

impl Settings {
    fn file() -> std::io::Result<std::path::PathBuf> {
        Ok(data_dir()?.join("settings.json"))
    }

    pub fn install(cx: &mut App) {
        let kept = Self::file()
            .and_then(std::fs::read)
            .ok()
            .and_then(|json| serde_json::from_slice(&json).ok());
        cx.set_global::<Self>(kept.unwrap_or_default());
    }

    pub fn change(cx: &mut App, change: impl FnOnce(&mut Self)) {
        let mut settings = cx.global::<Self>().clone();
        change(&mut settings);
        if settings == *cx.global::<Self>() {
            return;
        }
        cx.set_global(settings);
        Self::keep(cx);
    }

    /// On the disk, as they are now.
    pub fn keep(cx: &App) {
        let written = serde_json::to_vec(cx.global::<Self>())
            .map_err(std::io::Error::from)
            .and_then(|json| std::fs::write(Self::file()?, json));
        if let Err(err) = written {
            log::warn!("the settings weren't kept: {}", err.kind());
        }
    }

    pub fn used_emoji(cx: &mut App, emoji: &str) {
        Self::change(cx, |settings| {
            settings.recent_emoji.retain(|e| e != emoji);
            settings.recent_emoji.insert(0, emoji.to_owned());
            settings.recent_emoji.truncate(24);
        });
    }
}
