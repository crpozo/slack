//! The part of `packages/shared/src/protocol.ts` this app uses. Names and
//! shapes are the server's; fields it doesn't know are ignored, and an event
//! it doesn't know is [`ServerEvent::Unknown`], so the server can move first.

use std::collections::{BTreeMap, HashMap};

use crate::apps::recurrence::Rule;
use reqwest::Url;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::json;

pub const GENERAL_CHANNEL_ID: &str = "ch_general";
pub const MAX_TEXT_CHARS: usize = 10_000;
pub const MAX_TEXT_BYTES: usize = 24_000;
pub const MAX_ATTACHMENTS: usize = 10;
/// What a secret looks like anywhere but its own body: quotes, notifications.
pub const SECRET_PREVIEW: &str = "🔒 Secret";
const SECRET_TTL_MS: i64 = 24 * 60 * 60 * 1000;
const REPLY_PREVIEW_CHARS: usize = 140;
/// A signed URL about to expire isn't handed out: the file may still be loading when it does.
const URL_MARGIN_MS: i64 = 2 * 60 * 1000;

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
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub pin_count: u32,
    /// Absent in channels from before their names could have spaces.
    #[serde(default)]
    pub slug: Option<String>,
    /// Per person, the newest message they have seen.
    #[serde(default)]
    pub reads: HashMap<String, ReadMark>,
    #[serde(default)]
    pub created_by: String,
    #[serde(default)]
    pub created_at: i64,
    /// Of a private channel.
    #[serde(default)]
    pub members: Vec<String>,
    /// Where the sidebar lists it and how: see `store::Section`.
    #[serde(default)]
    pub is_project: bool,
    /// Absent: by its name.
    #[serde(default)]
    pub informational: Option<bool>,
    #[serde(default)]
    pub marketing: bool,
    /// 1 first, 2 second, 3 third; 0 none.
    #[serde(default)]
    pub priority: u8,
    #[serde(default, deserialize_with = "status_of")]
    pub project_status: ProjectStatus,
    /// The board of a project.
    #[serde(default)]
    pub linked_board_id: Option<String>,
    /// Of a WhatsApp conversation: who is on the other side.
    #[serde(default, deserialize_with = "if_read")]
    pub whatsapp: Option<WhatsApp>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProjectStatus {
    #[default]
    Active,
    Standby,
    Completed,
}

/// One this app doesn't know is as good as none: the channel is still a channel.
fn status_of<'de, D: Deserializer<'de>>(from: D) -> Result<ProjectStatus, D::Error> {
    let value = serde_json::Value::deserialize(from)?;
    Ok(serde_json::from_value(value).unwrap_or_default())
}

/// Something that can't be read is as good as nothing.
fn if_read<'de, D: Deserializer<'de>, T: DeserializeOwned>(from: D) -> Result<Option<T>, D::Error> {
    Ok(serde_json::from_value(serde_json::Value::deserialize(from)?).ok())
}

/// The bridge with WhatsApp: packages/shared/src/whatsapp.ts.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WhatsApp {
    /// Their number: digits, with the country's.
    pub wa_id: String,
    /// The name of their profile.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Of a conversation: when they wrote last.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_inbound_at: Option<i64>,
    /// Of a message: `in` if they wrote it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub direction: Option<String>,
}

/// Whoever writes from WhatsApp has no account: their number says who they are.
pub const WHATSAPP_AUTHOR: &str = "whatsapp:";
/// For this long after they write, WhatsApp lets us answer whatever we want.
const WHATSAPP_WINDOW_MS: i64 = 24 * 60 * 60 * 1000;

impl WhatsApp {
    pub fn number(&self) -> String {
        whatsapp_number(&self.wa_id)
    }

    pub fn called(&self) -> String {
        let name = self.name.as_deref().map(str::trim).unwrap_or_default();
        match name.is_empty() {
            true => self.number(),
            false => name.to_owned(),
        }
    }

    /// Until when it can be answered; `None`: they never wrote.
    pub fn open_until(&self) -> Option<i64> {
        self.last_inbound_at.map(|at| at + WHATSAPP_WINDOW_MS)
    }

    pub fn is_open(&self, now_ms: i64) -> bool {
        self.open_until().is_some_and(|end| now_ms < end)
    }
}

/// `+593991234567`
pub fn whatsapp_number(id: &str) -> String {
    let digits: String = id.chars().filter(char::is_ascii_digit).collect();
    format!("+{digits}")
}

/// What can be changed of a channel from the sidebar; what isn't here stays.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChannelChange {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Empty clears it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub topic: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub archived: Option<bool>,
    /// `true` comes with its `board`; `false` unlinks it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_project: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub board: Option<ProjectBoard>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub informational: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub marketing: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub priority: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project_status: Option<ProjectStatus>,
}

/// The board a channel gets on becoming a project: a new one with its name, or one there is.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "mode", rename_all = "lowercase")]
pub enum ProjectBoard {
    Create,
    #[serde(rename_all = "camelCase")]
    Link {
        board_id: String,
    },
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

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Attachment {
    /// Empty while the file is still uploading.
    #[serde(default)]
    pub key: String,
    pub name: String,
    #[serde(default)]
    pub size: u64,
    #[serde(default)]
    pub content_type: String,
    /// Voice messages.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    /// Images: a smaller copy, uploaded next to the original.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thumb_key: Option<String>,
    /// Images: the size of what the list shows, to keep its place before it loads.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<u32>,
    /// Signed by the server, for a few hours (see [`is_usable_url`]). Never sent, never logged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thumb_url: Option<String>,
}

/// How the server is told which message: one being answered, or a thread's first.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MessageRef {
    pub message_id: String,
    pub sk: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReplySnapshot {
    #[serde(default)]
    pub message_id: String,
    #[serde(default)]
    pub sk: String,
    pub user_id: String,
    #[serde(default)]
    pub preview: String,
    #[serde(default)]
    pub has_attachments: bool,
    #[serde(default)]
    pub deleted: bool,
}

/// How an optimistic message is doing; the server's own have none.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Delivery {
    Pending,
    Failed,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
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
    /// What a voice message says, once someone has asked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transcript: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub meeting: Option<Meeting>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ai_notes: Option<AiNotes>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vault: Option<VaultCard>,
    /// It came from WhatsApp or went there.
    #[serde(
        default,
        deserialize_with = "if_read",
        skip_serializing_if = "Option::is_none"
    )]
    pub whatsapp: Option<WhatsApp>,
    /// `whatsapp`: its author wrote it from their own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub via: Option<String>,
    /// Set on thread replies, which never belong in the channel's own list.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_sk: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<String>,
    #[serde(default)]
    pub reply_count: u32,
    /// The last few people who replied, newest last.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reply_user_ids: Vec<String>,
    /// Pinned to its channel: when.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pinned_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pinned_by: Option<String>,
    /// Epoch **seconds**; secrets only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deleted_at: Option<i64>,
    #[serde(skip)]
    pub delivery: Option<Delivery>,
}

/// A meeting's card, as the server keeps it up to date.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Meeting {
    pub event_id: String,
    pub title: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub all_day: bool,
    #[serde(default)]
    pub start_at: i64,
    #[serde(default)]
    pub end_at: i64,
    #[serde(default)]
    pub participants: Vec<String>,
    /// Of what lasts whole days: the first and the last, `YYYY-MM-DD`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_date: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_date: Option<String>,
    #[serde(
        default,
        deserialize_with = "if_read",
        skip_serializing_if = "Option::is_none"
    )]
    pub recurrence: Option<Rule>,
    /// The dates of the series that were cancelled.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exceptions: Vec<String>,
    #[serde(default)]
    pub cancelled: bool,
}

/// The notes the AI wrote of a call.
pub use crate::apps::notes::CallNotes as AiNotes;

/// A secret of the Vault, shared: never the password, only its name.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VaultCard {
    #[serde(default)]
    pub secret_id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub website: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
}

impl Message {
    /// A secret nobody may read any more (the server deletes it a little later).
    pub fn is_expired(&self, now_ms: i64) -> bool {
        self.expires_at
            .is_some_and(|at| now_ms >= (at * 1000).min(self.created_at + SECRET_TTL_MS))
    }

    /// "Someone was added…": a line of the conversation, not something a person wrote.
    pub fn is_system(&self) -> bool {
        self.kind.as_deref() == Some("system")
    }

    pub fn reference(&self) -> MessageRef {
        MessageRef {
            message_id: self.message_id.clone(),
            sk: self.sk.clone(),
        }
    }

    /// What an answer to this message shows of it, until the server's own copy arrives.
    pub fn quote(&self) -> ReplySnapshot {
        ReplySnapshot {
            message_id: self.message_id.clone(),
            sk: self.sk.clone(),
            user_id: self.user_id.clone(),
            preview: if self.is_secret {
                SECRET_PREVIEW.to_owned()
            } else {
                one_line(&self.text, REPLY_PREVIEW_CHARS)
            },
            has_attachments: !self.attachments.is_empty(),
            deleted: false,
        }
    }
}

/// `text` in one line of at most `max` characters, with "…" where it was cut.
pub(crate) fn one_line(text: &str, max: usize) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= max {
        return flat;
    }
    let kept: String = flat.chars().take(max - 1).collect();
    format!("{}…", kept.trim_end())
}

/// The first message of the thread a reply belongs to: replies are stored
/// under `thread#<parent sk>#<epoch ms>#<ulid>`.
pub fn parent_sk_of(sk: &str) -> Option<&str> {
    let (rest, _ulid) = sk.strip_prefix("thread#")?.rsplit_once('#')?;
    let (parent, _ms) = rest.rsplit_once('#')?;
    (!parent.is_empty()).then_some(parent)
}

/// Whether a signed URL will still work for a while.
pub fn is_usable_url(url: &str, now_ms: i64) -> bool {
    signed_until(url).is_some_and(|until| until - URL_MARGIN_MS > now_ms)
}

/// When a signed URL stops working (epoch ms), from its `X-Amz-Date` and `X-Amz-Expires`.
fn signed_until(url: &str) -> Option<i64> {
    let url = Url::parse(url).ok()?;
    let param = |name: &str| {
        let found = url.query_pairs().find(|(key, _)| key == name);
        found.map(|(_, value)| value.into_owned())
    };
    let seconds: u32 = param("X-Amz-Expires")?.parse().ok()?;
    // 20261103T140000Z
    let signed = param("X-Amz-Date")?;
    let (date, clock) = signed.strip_suffix('Z')?.split_once('T')?;
    if date.len() != 8 || clock.len() != 6 {
        return None;
    }
    let two = |text: &str, at: usize| text.get(at..at + 2)?.parse::<u8>().ok();
    let month = time::Month::try_from(two(date, 4)?).ok()?;
    let day = time::Date::from_calendar_date(date.get(..4)?.parse().ok()?, month, two(date, 6)?);
    let at = day
        .ok()?
        .with_hms(two(clock, 0)?, two(clock, 2)?, two(clock, 4)?);
    Some((at.ok()?.assume_utc().unix_timestamp() + i64::from(seconds)) * 1000)
}

/// The two people of a DM's id, or `None` for a channel.
pub fn dm_members(channel_id: &str) -> Option<(&str, &str)> {
    let (a, b) = channel_id.strip_prefix("dm_")?.split_once('_')?;
    (!a.is_empty() && !b.is_empty() && !b.contains('_')).then_some((a, b))
}

/// The id of the DM between two people, whichever asks: the server's `dmChannelId`.
pub fn dm_id(a: &str, b: &str) -> String {
    let (first, second) = if a <= b { (a, b) } else { (b, a) };
    format!("dm_{first}_{second}")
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
        /// Present when the page is a thread's replies: the message they hang from.
        #[serde(default)]
        thread: Option<MessageRef>,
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
    ChannelChanged {
        channel: Channel,
        /// Of the `ClientAction::CreateChannel` it answers.
        #[serde(default)]
        request_id: Option<String>,
    },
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
        #[serde(default)]
        meeting: Option<Meeting>,
        #[serde(default)]
        ai_notes: Option<Box<AiNotes>>,
    },
    #[serde(rename = "message.deleted")]
    MessageDeleted { channel_id: String, sk: String },
    #[serde(rename = "message.thread_updated")]
    MessageThreadUpdated {
        channel_id: String,
        sk: String,
        reply_count: u32,
        #[serde(default)]
        reply_user_ids: Vec<String>,
    },
    #[serde(rename = "message.pinned")]
    MessagePinned {
        channel_id: String,
        sk: String,
        /// Absent when it was unpinned.
        #[serde(default)]
        pinned_at: Option<i64>,
    },
    #[serde(rename = "user.typing")]
    UserTyping { channel_id: String, user_id: String },
    /// The answer to `ClientAction::OpenDm`; the DM is already in the `channel.list` before it.
    #[serde(rename = "channel.dm_opened")]
    DmOpened {
        channel_id: String,
        #[serde(default)]
        request_id: Option<String>,
    },
    /// For `presign::Presigner`. The URL is a secret.
    #[serde(rename = "presign.result")]
    PresignResult {
        url: String,
        key: String,
        request_id: String,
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
pub(crate) fn readable<'de, D: Deserializer<'de>, T: DeserializeOwned>(
    from: D,
) -> Result<Vec<T>, D::Error> {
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

/// What to tell the person about an error of the server's.
pub fn error_text(code: &str, message: Option<&str>) -> String {
    match code {
        "UNAUTHORIZED" => "Your session expired. Please sign in again.",
        "CHANNEL_NOT_FOUND" => "That channel doesn't exist or you don't have access.",
        "FILE_NOT_FOUND" => "That file no longer exists.",
        // Most say why ("This channel is archived"); the rest, this.
        "FORBIDDEN" => message.unwrap_or("You don't have permission to do that."),
        "USER_NOT_FOUND" => "This user is no longer available.",
        "MESSAGE_NOT_FOUND" => "That message no longer exists.",
        "RATE_LIMITED" => "Slow down a little and try again in a moment.",
        "INTERNAL_ERROR" => "Something went wrong on the server. Please try again.",
        _ => message.unwrap_or("That request isn't valid."),
    }
    .to_owned()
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
        #[serde(skip_serializing_if = "Vec::is_empty", serialize_with = "unsigned")]
        attachments: Vec<Attachment>,
        #[serde(skip_serializing_if = "is_false")]
        is_secret: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        reply_to: Option<MessageRef>,
        /// The message whose thread this is a reply in.
        #[serde(skip_serializing_if = "Option::is_none")]
        thread: Option<MessageRef>,
    },
    History {
        channel_id: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        cursor: Option<String>,
        /// The replies to this message instead of the channel's messages.
        #[serde(skip_serializing_if = "Option::is_none")]
        thread: Option<MessageRef>,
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
    React {
        channel_id: String,
        sk: String,
        emoji: String,
        op: ReactOp,
    },
    Edit {
        channel_id: String,
        sk: String,
        text: String,
    },
    Typing {
        channel_id: String,
    },
    Pin {
        channel_id: String,
        sk: String,
        pinned: bool,
    },
    /// What the others see. Answered to everyone by `ServerEvent::UserUpdated`.
    #[serde(rename = "user", serialize_with = "rename_me")]
    RenameMe {
        display_name: String,
    },
    /// The bell was opened here: the other devices' forget their count too.
    #[serde(rename = "user", serialize_with = "alerts_read")]
    AlertsRead {},
    /// Pins a conversation to the top of this person's sidebar.
    #[serde(rename = "user", serialize_with = "pin_chat")]
    PinChat {
        channel_id: String,
        pinned: bool,
    },
    #[serde(rename = "user", serialize_with = "order_channels")]
    OrderChannels {
        channel_order: Vec<String>,
    },
    #[serde(rename = "channel", serialize_with = "change_channel")]
    ChangeChannel {
        channel_id: String,
        change: ChannelChange,
    },
    /// Answered by `ServerEvent::ChannelChanged`, or an error, with the same request id.
    #[serde(rename = "channel", serialize_with = "create_channel")]
    CreateChannel {
        name: String,
        private: bool,
        /// A project, with this board.
        project: Option<ProjectBoard>,
        request_id: String,
    },
    #[serde(rename = "channel", serialize_with = "invite")]
    Invite {
        channel_id: String,
        user_ids: Vec<String>,
    },
    #[serde(rename = "channel", serialize_with = "remove_member")]
    RemoveMember {
        channel_id: String,
        user_id: String,
    },
    /// A channel, or a direct conversation for both people.
    #[serde(rename = "channel", serialize_with = "delete_channel")]
    DeleteChannel {
        channel_id: String,
    },
    /// Answered by `ServerEvent::DmOpened`.
    #[serde(rename = "channel", serialize_with = "open_dm")]
    OpenDm {
        with_user_id: String,
        request_id: String,
    },
    /// See `presign::Presigner`, which sends these two and waits for their answers.
    #[serde(rename = "presign", serialize_with = "presign_put")]
    PresignPut {
        request_id: String,
        channel_id: String,
        name: String,
        content_type: String,
        size: u64,
    },
    #[serde(rename = "presign", serialize_with = "presign_get")]
    PresignGet {
        request_id: String,
        key: String,
        /// The name to save it under; without it, the file opens in place.
        download: Option<String>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ListOp {
    List,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ReactOp {
    Add,
    Remove,
}

fn is_false(value: &bool) -> bool {
    !value
}

/// The files of a message without the server's signed URLs, which never go back to it.
fn unsigned<S: Serializer>(files: &[Attachment], to: S) -> Result<S::Ok, S::Error> {
    to.collect_seq(files.iter().map(|file| Attachment {
        url: None,
        thumb_url: None,
        ..file.clone()
    }))
}

// Several actions of the protocol share a name and differ in their `op`.

fn rename_me<S: Serializer>(display_name: &str, to: S) -> Result<S::Ok, S::Error> {
    json!({ "op": "update", "displayName": display_name }).serialize(to)
}

fn alerts_read<S: Serializer>(to: S) -> Result<S::Ok, S::Error> {
    json!({ "op": "alerts_read" }).serialize(to)
}

fn pin_chat<S: Serializer>(channel_id: &str, pinned: &bool, to: S) -> Result<S::Ok, S::Error> {
    json!({ "op": "pin", "channelId": channel_id, "pinned": pinned }).serialize(to)
}

fn order_channels<S: Serializer>(channel_order: &[String], to: S) -> Result<S::Ok, S::Error> {
    json!({ "op": "order", "channelOrder": channel_order }).serialize(to)
}

fn change_channel<S: Serializer>(
    channel_id: &str,
    change: &ChannelChange,
    to: S,
) -> Result<S::Ok, S::Error> {
    let mut body = json!(change);
    body["op"] = json!("update");
    body["channelId"] = json!(channel_id);
    body.serialize(to)
}

fn create_channel<S: Serializer>(
    name: &str,
    private: &bool,
    project: &Option<ProjectBoard>,
    request_id: &str,
    to: S,
) -> Result<S::Ok, S::Error> {
    let visibility = if *private { "private" } else { "public" };
    let mut body = json!({ "op": "create", "name": name, "visibility": visibility,
        "requestId": request_id });
    if let Some(board) = project {
        body["isProject"] = json!(true);
        body["board"] = json!(board);
    }
    body.serialize(to)
}

fn invite<S: Serializer>(channel_id: &str, user_ids: &[String], to: S) -> Result<S::Ok, S::Error> {
    json!({ "op": "invite", "channelId": channel_id, "userIds": user_ids }).serialize(to)
}

fn remove_member<S: Serializer>(channel_id: &str, user_id: &str, to: S) -> Result<S::Ok, S::Error> {
    json!({ "op": "remove", "channelId": channel_id, "userId": user_id }).serialize(to)
}

fn delete_channel<S: Serializer>(channel_id: &str, to: S) -> Result<S::Ok, S::Error> {
    json!({ "op": "delete", "channelId": channel_id }).serialize(to)
}

fn open_dm<S: Serializer>(with_user_id: &str, request_id: &str, to: S) -> Result<S::Ok, S::Error> {
    json!({ "op": "dm", "withUserId": with_user_id, "requestId": request_id }).serialize(to)
}

fn presign_put<S: Serializer>(
    request_id: &str,
    channel_id: &str,
    name: &str,
    content_type: &str,
    size: &u64,
    to: S,
) -> Result<S::Ok, S::Error> {
    json!({ "op": "put", "requestId": request_id, "channelId": channel_id, "name": name,
        "contentType": content_type, "size": size })
    .serialize(to)
}

fn presign_get<S: Serializer>(
    request_id: &str,
    key: &str,
    download: &Option<String>,
    to: S,
) -> Result<S::Ok, S::Error> {
    let mut body = json!({ "op": "get", "requestId": request_id, "key": key });
    if let Some(name) = download {
        body["download"] = json!(name);
    }
    body.serialize(to)
}

impl ClientAction {
    /// While offline, a queued frame is replaced by a newer one with its key:
    /// retrying a message must not send it twice on reconnect.
    pub fn queue_key(&self) -> String {
        match self {
            Self::Message { client_id, .. } => format!("message:{client_id}"),
            Self::History {
                channel_id,
                cursor,
                thread,
            } => format!(
                "history:{channel_id}:{}:{}",
                thread.as_ref().map_or("", |parent| &parent.sk),
                cursor.as_deref().unwrap_or("")
            ),
            Self::Channel { .. } => "channel.list".into(),
            Self::User { .. } => "user.list".into(),
            Self::Read { channel_id, .. } => format!("read:{channel_id}"),
            // Added and taken back while offline: only the last one counts.
            Self::React {
                channel_id,
                sk,
                emoji,
                ..
            } => format!("react:{channel_id}:{sk}:{emoji}"),
            Self::Edit { channel_id, sk, .. } => format!("edit:{channel_id}:{sk}"),
            Self::Typing { channel_id } => format!("typing:{channel_id}"),
            Self::Pin { channel_id, sk, .. } => format!("pin:{channel_id}:{sk}"),
            Self::RenameMe { .. } => "rename-me".into(),
            Self::AlertsRead {} => "alerts-read".into(),
            Self::PinChat { channel_id, .. } => format!("pin-chat:{channel_id}"),
            Self::OrderChannels { .. } => "order".into(),
            // Each thing on its own: a new status doesn't take back a new priority.
            Self::ChangeChannel { channel_id, change } => format!(
                "channel:{channel_id}:{}{}{}{}{}",
                change.priority.is_some(),
                change.project_status.is_some(),
                change.marketing.is_some() || change.informational.is_some(),
                change.archived.is_some(),
                change.name.is_some()
                    || change.topic.is_some()
                    || change.description.is_some()
                    || change.is_project.is_some()
            ),
            Self::CreateChannel { request_id, .. } => format!("create:{request_id}"),
            Self::Invite {
                channel_id,
                user_ids,
            } => format!("invite:{channel_id}:{}", user_ids.join(",")),
            Self::RemoveMember {
                channel_id,
                user_id,
            } => format!("remove:{channel_id}:{user_id}"),
            Self::DeleteChannel { channel_id } => format!("delete:{channel_id}"),
            Self::OpenDm { with_user_id, .. } => format!("dm:{with_user_id}"),
            Self::PresignPut { request_id, .. } | Self::PresignGet { request_id, .. } => {
                format!("presign:{request_id}")
            }
        }
    }

    /// Only means something now: with the socket closed it is dropped, not queued.
    pub fn is_fleeting(&self) -> bool {
        matches!(self, Self::Typing { .. })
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

    #[test]
    fn actions_are_written_as_the_server_reads_them() {
        let written = |action: &ClientAction| serde_json::to_value(action).unwrap();
        let mut message = ClientAction::Message {
            channel_id: "ch_1".into(),
            text: "hola".into(),
            client_id: "c1".into(),
            attachments: Vec::new(),
            is_secret: false,
            reply_to: None,
            thread: None,
        };
        assert_eq!(
            written(&message),
            json!({ "action": "message", "channelId": "ch_1", "text": "hola", "clientId": "c1" })
        );
        if let ClientAction::Message { attachments, .. } = &mut message {
            attachments.push(Attachment {
                key: "k".into(),
                name: "a.png".into(),
                size: 1,
                content_type: "image/png".into(),
                url: Some("https://signed.test".into()),
                thumb_url: Some("https://signed.test".into()),
                ..Default::default()
            });
        }
        assert_eq!(
            written(&message)["attachments"],
            json!([{ "key": "k", "name": "a.png", "size": 1, "contentType": "image/png" }])
        );
        assert_eq!(
            written(&ClientAction::ChangeChannel {
                channel_id: "ch_1".into(),
                change: ChannelChange {
                    project_status: Some(ProjectStatus::Standby),
                    ..Default::default()
                },
            }),
            json!({ "action": "channel", "op": "update", "channelId": "ch_1",
                "projectStatus": "standby" })
        );
        assert_eq!(
            written(&ClientAction::OpenDm {
                with_user_id: "ana".into(),
                request_id: "r1".into(),
            }),
            json!({ "action": "channel", "op": "dm", "withUserId": "ana", "requestId": "r1" })
        );
        assert_eq!(
            written(&ClientAction::PresignGet {
                request_id: "r1".into(),
                key: "k".into(),
                download: None,
            }),
            json!({ "action": "presign", "op": "get", "requestId": "r1", "key": "k" })
        );
    }

    #[test]
    fn a_project_says_which_board_it_gets() {
        let written = |action: &ClientAction| serde_json::to_value(action).unwrap();
        let link = ProjectBoard::Link {
            board_id: "b_1".into(),
        };
        let made = ClientAction::CreateChannel {
            name: "Web".into(),
            private: true,
            project: Some(link.clone()),
            request_id: "r".into(),
        };
        assert_eq!(
            written(&made),
            json!({ "action": "channel", "op": "create", "name": "Web", "visibility": "private",
                "requestId": "r", "isProject": true,
                "board": { "mode": "link", "boardId": "b_1" } })
        );
        let change = |is_project, board| ClientAction::ChangeChannel {
            channel_id: "ch_1".into(),
            change: ChannelChange {
                is_project: Some(is_project),
                board,
                ..Default::default()
            },
        };
        assert_eq!(
            written(&change(true, Some(ProjectBoard::Create))),
            json!({ "action": "channel", "op": "update", "channelId": "ch_1", "isProject": true,
                "board": { "mode": "create" } })
        );
        assert_eq!(
            written(&change(false, None)),
            json!({ "action": "channel", "op": "update", "channelId": "ch_1",
                "isProject": false })
        );
    }

    #[test]
    fn a_signed_url_is_used_until_two_minutes_before_it_expires() {
        let url = "https://files.test/k?X-Amz-Date=20261103T140000Z&X-Amz-Expires=10800";
        let expires = 1_793_725_200_000; // 2026-11-03 17:00 UTC
        assert!(is_usable_url(url, expires - URL_MARGIN_MS - 1));
        assert!(!is_usable_url(url, expires - URL_MARGIN_MS));
        assert!(!is_usable_url("https://files.test/k", 0));
        assert!(!is_usable_url("nope", 0));
    }

    #[test]
    fn a_reply_names_its_thread() {
        assert_eq!(parent_sk_of("thread#1#a#2#b"), Some("1#a"));
        assert_eq!(parent_sk_of("1#a"), None);
    }
}
