//! Rooms where the team hears the same thing at the same time: packages/shared/src/music.ts.
//! The server says what plays and since when; each person's player follows that clock.

use reqwest::{Method, Url};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::api::{Api, ApiError};
use crate::model::{Role, readable};

pub const MAX_ROOM_NAME: usize = 60;
/// Whoever listens says so this often, or the room takes them for gone.
pub const HEARTBEAT_SECONDS: u64 = 60;
pub const REACTIONS: [&str; 8] = ["🔥", "❤️", "🙌", "💃", "🤘", "😂", "😴", "👎"];

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Track {
    pub id: String,
    /// Of YouTube.
    pub video_id: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub added_by_name: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Listener {
    pub user_id: String,
    #[serde(default)]
    pub name: String,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Room {
    pub room_id: String,
    #[serde(default)]
    pub name: String,
    pub dj_id: String,
    #[serde(default)]
    pub dj_name: String,
    #[serde(default, deserialize_with = "readable")]
    pub queue: Vec<Track>,
    /// The one that is on.
    #[serde(default)]
    pub track_id: Option<String>,
    #[serde(default)]
    pub playing: bool,
    /// Where the track was at the server's time `at`.
    #[serde(default)]
    pub position_ms: i64,
    #[serde(default)]
    pub at: i64,
    #[serde(default, deserialize_with = "readable")]
    pub listeners: Vec<Listener>,
}

impl Room {
    pub fn track(&self) -> Option<&Track> {
        let on = self.track_id.as_deref()?;
        self.queue.iter().find(|track| track.id == on)
    }

    /// Where its track is now, by the server's clock.
    pub fn position(&self, server_now: i64) -> i64 {
        match self.playing {
            true => (self.position_ms + server_now - self.at).max(0),
            false => self.position_ms,
        }
    }

    pub fn has(&self, user_id: &str) -> bool {
        self.listeners.iter().any(|it| it.user_id == user_id)
    }

    /// The DJ decides what plays, and an admin can always step in.
    pub fn is_led_by(&self, user_id: &str, role: Role) -> bool {
        role != Role::Guest && (self.dj_id == user_id || role == Role::Admin)
    }
}

pub enum Control<'a> {
    Play,
    Pause,
    Seek(i64),
    Next,
    Select(&'a str),
    Add(&'a str),
    Remove(&'a str),
    /// This person's player got to the end of the track.
    Ended(&'a str),
    /// Its DJ isn't there.
    Claim,
    React(&'a str),
}

impl Control<'_> {
    fn body(&self) -> Value {
        match self {
            Self::Play => json!({ "action": "play" }),
            Self::Pause => json!({ "action": "pause" }),
            Self::Seek(ms) => json!({ "action": "seek", "positionMs": ms }),
            Self::Next => json!({ "action": "next" }),
            Self::Select(id) => json!({ "action": "select", "trackId": id }),
            Self::Add(url) => json!({ "action": "add", "url": url }),
            Self::Remove(id) => json!({ "action": "remove", "trackId": id }),
            Self::Ended(id) => json!({ "action": "ended", "trackId": id }),
            Self::Claim => json!({ "action": "claim" }),
            Self::React(emoji) => json!({ "action": "react", "emoji": emoji }),
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Rooms {
    #[serde(deserialize_with = "readable")]
    pub rooms: Vec<Room>,
    pub server_now: i64,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OneRoom {
    pub room: Room,
    pub server_now: i64,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Reaction {
    pub room_id: String,
    #[serde(default)]
    pub name: String,
    pub emoji: String,
}

/// What `music.updated` brings.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Updated {
    #[serde(default)]
    pub room: Option<Room>,
    #[serde(default)]
    pub removed: Option<String>,
    #[serde(default)]
    pub reaction: Option<Reaction>,
    #[serde(default)]
    pub server_now: i64,
}

/// Who came into the room or left it: `Ana se unió · Luis salió`.
pub fn who_moved(before: &[Listener], now: &[Listener]) -> Option<String> {
    let missing = |from: &[Listener], of: &[Listener]| -> Vec<String> {
        let gone = of
            .iter()
            .filter(|it| !from.iter().any(|other| other.user_id == it.user_id));
        gone.map(|it| it.name.clone()).collect()
    };
    let (came, left) = (missing(before, now), missing(now, before));
    let say = |names: &[String], one: &str, many: &str| {
        let verb = if names.len() == 1 { one } else { many };
        (!names.is_empty()).then(|| format!("{} {verb}", names.join(", ")))
    };
    let parts = [
        say(&came, "se unió", "se unieron"),
        say(&left, "salió", "salieron"),
    ];
    let parts: Vec<String> = parts.into_iter().flatten().collect();
    (!parts.is_empty()).then(|| parts.join(" · "))
}

/// Whether a link is a video's of YouTube. The server reads it again.
pub fn is_youtube(link: &str) -> bool {
    let Ok(url) = Url::parse(link.trim()) else {
        return false;
    };
    let host = url.host_str().unwrap_or_default().to_ascii_lowercase();
    let host = ["www.", "m.", "music."]
        .iter()
        .find_map(|start| host.strip_prefix(start))
        .unwrap_or(&host);
    let mut parts = url.path_segments().into_iter().flatten();
    let id = match host {
        "youtu.be" => parts.next().map(str::to_owned),
        "youtube.com" | "youtube-nocookie.com" => match parts.next() {
            Some("watch") => url
                .query_pairs()
                .find(|(key, _)| key == "v")
                .map(|(_, id)| id.into_owned()),
            Some("shorts" | "embed" | "live" | "v") => parts.next().map(str::to_owned),
            _ => None,
        },
        _ => None,
    };
    let fits = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_');
    matches!(url.scheme(), "https" | "http")
        && id.is_some_and(|id| id.len() == 11 && id.chars().all(fits))
}

impl Api {
    pub async fn music(&self) -> Result<Rooms, ApiError> {
        self.call(Method::GET, &["music"], &[], None).await
    }

    pub async fn create_room(&self, name: &str) -> Result<OneRoom, ApiError> {
        let body = json!({ "name": name });
        self.call(Method::POST, &["music"], &[], Some(body)).await
    }

    pub async fn remove_room(&self, room_id: &str) -> Result<(), ApiError> {
        self.tell(Method::DELETE, &["music", room_id], None).await
    }

    /// Also to say that one is still there.
    pub async fn join_room(&self, room_id: &str) -> Result<OneRoom, ApiError> {
        self.call(Method::POST, &["music", room_id, "join"], &[], None)
            .await
    }

    pub async fn leave_room(&self, room_id: &str) -> Result<OneRoom, ApiError> {
        self.call(Method::POST, &["music", room_id, "leave"], &[], None)
            .await
    }

    pub async fn control_room(
        &self,
        room_id: &str,
        control: Control<'_>,
    ) -> Result<OneRoom, ApiError> {
        let path = ["music", room_id, "control"];
        self.call(Method::POST, &path, &[], Some(control.body()))
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn everyone_is_at_the_same_second() {
        let mut room = Room {
            dj_id: "ana".into(),
            playing: true,
            position_ms: 10_000,
            at: 1_000_000,
            ..Room::default()
        };
        assert_eq!(room.position(1_005_000), 15_000);
        assert_eq!(room.position(980_000), 0);
        room.playing = false;
        assert_eq!(room.position(1_005_000), 10_000);
        assert!(room.is_led_by("ana", Role::Member) && room.is_led_by("yo", Role::Admin));
        assert!(!room.is_led_by("yo", Role::Member) && !room.is_led_by("ana", Role::Guest));
    }

    #[test]
    fn who_comes_and_goes_is_said_once() {
        let of = |names: &[&str]| -> Vec<Listener> {
            let one = |name: &&str| Listener {
                user_id: name.to_lowercase(),
                name: (*name).into(),
            };
            names.iter().map(one).collect()
        };
        assert_eq!(who_moved(&of(&["Ana"]), &of(&["Ana"])), None);
        assert_eq!(
            who_moved(&of(&["Ana", "Luis"]), &of(&["Ana", "Zoë", "Iván"])).unwrap(),
            "Zoë, Iván se unieron · Luis salió"
        );
    }

    #[test]
    fn the_links_that_play() {
        for link in [
            "https://www.youtube.com/watch?v=jNQXAC9IVRw&t=3",
            "https://youtu.be/jNQXAC9IVRw",
            "https://music.youtube.com/watch?v=jNQXAC9IVRw",
            "https://youtube.com/shorts/jNQXAC9IVRw",
        ] {
            assert!(is_youtube(link), "{link}");
        }
        for link in [
            "https://vimeo.com/1",
            "jNQXAC9IVRw",
            "https://youtu.be/corto",
            "",
        ] {
            assert!(!is_youtube(link), "{link}");
        }
    }
}
