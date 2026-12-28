//! What this person chose on this computer.

use gpui::{App, Global};
use serde::{Deserialize, Serialize};
use slack_core::session::data_dir;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub sounds: bool,
    pub notifications: bool,
    /// Most recent first.
    pub recent_emoji: Vec<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            sounds: true,
            notifications: true,
            recent_emoji: Vec::new(),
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
        let written = serde_json::to_vec(&settings)
            .map_err(std::io::Error::from)
            .and_then(|json| std::fs::write(Self::file()?, json));
        if let Err(err) = written {
            log::warn!("the settings weren't kept: {}", err.kind());
        }
        cx.set_global(settings);
    }

    pub fn used_emoji(cx: &mut App, emoji: &str) {
        Self::change(cx, |settings| {
            settings.recent_emoji.retain(|e| e != emoji);
            settings.recent_emoji.insert(0, emoji.to_owned());
            settings.recent_emoji.truncate(24);
        });
    }
}
