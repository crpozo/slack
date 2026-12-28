//! The part of `packages/shared/src/protocol.ts` this app uses. Names and
//! shapes are the server's; fields it doesn't know are ignored, and an event
//! it doesn't know is [`ServerEvent::Unknown`], so the server can move first.

use std::collections::{BTreeMap, HashMap};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer, Serialize};

pub const GENERAL_CHANNEL_ID: &str = "ch_general";
pub const MAX_TEXT_CHARS: usize = 10_000;
pub const MAX_TEXT_BYTES: usize = 24_000;
const SECRET_TTL_MS: i64 = 24 * 60 * 60 * 1000;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    #[default]
    Member,
    Admin,
    Guest,
}

/// Who is signed in, as the id token says.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionUser {
    pub user_id: String,
    pub email: String,
    pub role: Role,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ChannelType {
    Public,
    Private,
    Dm,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Channel {
    pub channel_id: String,
    pub name: String,
    #[serde(rename = "type")]
    pub kind: ChannelType,
    #[serde(default)]
    pub archived: bool,
    #[serde(default)]
    pub last_message_at: Option<i64>,
    #[serde(default)]
    pub topic: Option<String>,
    /// Per person, the newest message they have seen.
    #[serde(default)]
    pub reads: HashMap<String, ReadMark>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ReadMark {
    pub sk: String,
    #[serde(default)]
    pub at: i64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UserProfile {
    pub user_id: String,
    pub email: String,
    pub display_name: String,
    #[serde(default)]
    pub role: Role,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Attachment {
    pub name: String,
    #[serde(default)]
    pub size: u64,
    #[serde(default)]
    pub content_type: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReplySnapshot {
    pub user_id: String,
    #[serde(default)]
    pub preview: String,
    #[serde(default)]
    pub deleted: bool,
}

/// How an optimistic message is doing; the server's own have none.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Delivery {
    Pending,
    Failed,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Message {
    pub message_id: String,
    pub channel_id: String,
    /// Sort key, `<epoch ms>#<ulid>`: ordering by it is ordering by time.
    pub sk: String,
    pub user_id: String,
    #[serde(default)]
    pub user_email: String,
    #[serde(default)]
    pub text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<Attachment>,
    pub created_at: i64,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub reactions: BTreeMap<String, Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_to: Option<ReplySnapshot>,
    #[serde(default)]
    pub is_edited: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_id: Option<String>,
    #[serde(default)]
    pub is_secret: bool,
    /// `meeting`, `ai_notes`, `vault` or `system`; absent for ordinary messages.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    /// Set on thread replies, which never belong in the channel's own list.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_sk: Option<String>,
    #[serde(default)]
    pub reply_count: u32,
    /// Epoch **seconds**; secrets only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deleted_at: Option<i64>,
    #[serde(skip)]
    pub delivery: Option<Delivery>,
}

impl Message {
    /// A secret nobody may read any more (the server deletes it a little later).
    pub fn is_expired(&self, now_ms: i64) -> bool {
        self.expires_at
            .is_some_and(|at| now_ms >= (at * 1000).min(self.created_at + SECRET_TTL_MS))
    }
}

/// The two people of a DM's id, or `None` for a channel.
pub fn dm_members(channel_id: &str) -> Option<(&str, &str)> {
    let (a, b) = channel_id.strip_prefix("dm_")?.split_once('_')?;
    (!a.is_empty() && !b.is_empty() && !b.contains('_')).then_some((a, b))
}

/// The other person of a DM (yourself in a DM with yourself).
pub fn dm_peer<'a>(channel_id: &'a str, me: &str) -> Option<&'a str> {
    let (a, b) = dm_members(channel_id)?;
    Some(if a == me { b } else { a })
}

/// Whether the server would refuse `text` for its length.
pub fn text_too_long(text: &str) -> bool {
    // The server counts UTF-16 units, like JavaScript's `length`.
    text.encode_utf16().count() > MAX_TEXT_CHARS || text.len() > MAX_TEXT_BYTES
}

// --- What the server sends ----------------------------------------------------

#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "type", rename_all_fields = "camelCase")]
pub enum ServerEvent {
    #[serde(rename = "message.new")]
    MessageNew {
        message: Message,
        #[serde(default)]
        client_id: Option<String>,
    },
    #[serde(rename = "history.page")]
    HistoryPage {
        channel_id: String,
        /// Present when the page is a thread's replies.
        #[serde(default)]
        thread: Option<serde_json::Value>,
        #[serde(deserialize_with = "readable")]
        items: Vec<Message>,
        next_cursor: Option<String>,
    },
    #[serde(rename = "channel.list")]
    ChannelList {
        #[serde(deserialize_with = "readable")]
        channels: Vec<Channel>,
        #[serde(default)]
        unread: Option<HashMap<String, u32>>,
    },
    #[serde(rename = "channel.created", alias = "channel.updated")]
    ChannelChanged { channel: Channel },
    #[serde(rename = "channel.deleted")]
    ChannelDeleted { channel_id: String },
    #[serde(rename = "channel.read")]
    ChannelRead {
        channel_id: String,
        user_id: String,
        sk: String,
        #[serde(default)]
        at: i64,
    },
    #[serde(rename = "user.list")]
    UserList {
        #[serde(deserialize_with = "readable")]
        users: Vec<UserProfile>,
        #[serde(default)]
        online: Option<Vec<String>>,
    },
    #[serde(rename = "user.updated")]
    UserUpdated { user: UserProfile },
    #[serde(rename = "user.connected")]
    UserConnected { user_id: String },
    #[serde(rename = "user.disconnected")]
    UserDisconnected { user_id: String },
    #[serde(rename = "user.prefs")]
    UserPrefs {
        #[serde(default)]
        pinned: Vec<String>,
        #[serde(default)]
        channel_order: Option<Vec<String>>,
    },
    #[serde(rename = "message.reaction")]
    MessageReaction {
        channel_id: String,
        sk: String,
        reactions: BTreeMap<String, Vec<String>>,
    },
    #[serde(rename = "message.updated")]
    MessageUpdated {
        channel_id: String,
        sk: String,
        text: String,
        #[serde(default)]
        is_edited: bool,
        #[serde(default)]
        deleted_at: Option<i64>,
        #[serde(default)]
        reply_to: Option<ReplySnapshot>,
    },
    #[serde(rename = "message.deleted")]
    MessageDeleted { channel_id: String, sk: String },
    #[serde(rename = "message.thread_updated")]
    MessageThreadUpdated {
        channel_id: String,
        sk: String,
        reply_count: u32,
    },
    #[serde(rename = "error")]
    Error {
        #[serde(default)]
        code: String,
        #[serde(default)]
        message: Option<String>,
        /// For a message that was refused: the `client_id` it was sent with.
        #[serde(default)]
        request_id: Option<String>,
    },
    /// Calls, boards, the calendar…: not this version's business.
    #[serde(other)]
    Unknown,
}

/// The items this app understands: one odd row must not take the whole list with it.
fn readable<'de, D: Deserializer<'de>, T: DeserializeOwned>(from: D) -> Result<Vec<T>, D::Error> {
    let items = Vec::<serde_json::Value>::deserialize(from)?;
    let all = items.len();
    let read: Vec<T> = items
        .into_iter()
        .filter_map(|item| serde_json::from_value(item).ok())
        .collect();
    if read.len() < all {
        log::warn!("skipped {} malformed items of a list", all - read.len());
    }
    Ok(read)
}

// --- What this app sends ------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(
    tag = "action",
    rename_all = "lowercase",
    rename_all_fields = "camelCase"
)]
pub enum ClientAction {
    Message {
        channel_id: String,
        text: String,
        client_id: String,
    },
    History {
        channel_id: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        cursor: Option<String>,
    },
    Channel {
        op: ListOp,
    },
    User {
        op: ListOp,
    },
    Read {
        channel_id: String,
        sk: String,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ListOp {
    List,
}

impl ClientAction {
    /// While offline, a queued frame is replaced by a newer one with its key:
    /// retrying a message must not send it twice on reconnect.
    pub fn queue_key(&self) -> String {
        match self {
            Self::Message { client_id, .. } => format!("message:{client_id}"),
            Self::History { channel_id, cursor } => {
                format!("history:{channel_id}:{}", cursor.as_deref().unwrap_or(""))
            }
            Self::Channel { .. } => "channel.list".into(),
            Self::User { .. } => "user.list".into(),
            Self::Read { channel_id, .. } => format!("read:{channel_id}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_odd_row_does_not_take_the_list_with_it() {
        let event = r#"{ "type": "channel.list", "channels": [
            { "channelId": "ch_1", "name": "Diseño", "type": "public", "reads": {}, "new": 1 },
            { "channelId": "ch_2", "name": null, "type": "hologram" }] }"#;
        let Ok(ServerEvent::ChannelList { channels, unread }) = serde_json::from_str(event) else {
            panic!("the whole list was lost")
        };
        assert_eq!((channels.len(), unread), (1, None));
    }
}
