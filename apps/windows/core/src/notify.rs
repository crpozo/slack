//! What deserves the person's attention, and what the notification says. The rules of the web
//! app's desktop.ts and alerts.ts, and of the server's pushes; and the bell, which keeps them.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::dates::describe_when;
use crate::model::{ChannelType, Message, Role, SECRET_PREVIEW, dm_members, one_line};
use crate::store::{Store, local_part};

const PREVIEW_CHARS: usize = 120;

/// How many the bell keeps.
const KEPT: usize = 50;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AlertKind {
    #[default]
    Message,
    Task,
    Calendar,
    Music,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Alert {
    pub kind: AlertKind,
    /// The app's page it is about, as the web's address; empty for a message.
    pub path: String,
    /// The conversation; empty for what isn't a message.
    pub channel_id: String,
    /// It was a reply: the thread to open.
    pub parent_sk: Option<String>,
    pub title: String,
    pub body: String,
}

/// What to tell the person about a message that just arrived, if anything: everything in
/// DMs and private channels, only mentions in public ones. Whether they already have it in
/// front of them is for the caller to know.
pub fn alert_for(store: &Store, message: &Message) -> Option<Alert> {
    if message.user_id == store.me().user_id || message.is_system() {
        return None;
    }
    let sender = store.author_of(message);
    let channel_id = message.channel_id.clone();
    // A new DM isn't in the list yet: its id says what it is.
    let title = if dm_members(&channel_id).is_some() {
        sender
    } else {
        let channel = store.channel(&channel_id)?;
        if channel.kind == ChannelType::Public && !mentions_me(store, &message.text) {
            return None;
        }
        format!("{sender} in #{}", channel.name)
    };
    Some(Alert {
        kind: AlertKind::Message,
        path: String::new(),
        channel_id,
        parent_sk: message.parent_sk.clone(),
        title,
        body: body(message),
    })
}

/// What to tell of an event of the apps: `alerts.ts` of the web. Never of one's own doing.
pub fn alert_for_app(store: &Store, kind: &str, event: &Value) -> Option<Alert> {
    let me = store.me().user_id.as_str();
    let text = |of: &Value, key: &str| of[key].as_str().unwrap_or_default().to_owned();
    let by = text(event, "by");
    let alert = |kind, path: String, title: String, body: String| Alert {
        kind,
        path,
        title,
        body,
        ..Alert::default()
    };
    match kind {
        "board.task_created" => {
            if by.is_empty() || by == me {
                return None;
            }
            let actor = store.name_of(&by);
            let said = match event["batch"]["size"].as_u64() {
                // Of the ones an AI note added at once, only the first speaks.
                Some(_) if event["batch"]["index"].as_u64() != Some(0) => return None,
                Some(1) => format!("{actor} added a task from ✨ AI call notes to To Do"),
                Some(many) => {
                    format!("{actor} added {many} tasks from ✨ AI call notes to To Do")
                }
                None => {
                    let column = match event["task"]["status"].as_str() {
                        Some("IN_PROGRESS") => "In Progress",
                        Some("DONE") => "Done",
                        _ => "To Do",
                    };
                    format!(
                        "{actor} added “{}” to {column}",
                        text(&event["task"], "title")
                    )
                }
            };
            let board = Some(text(event, "boardName")).filter(|name| !name.is_empty());
            Some(alert(
                AlertKind::Task,
                format!("/app/tasks/{}", text(event, "boardId")),
                board.unwrap_or_else(|| "Board".into()),
                said,
            ))
        }
        "calendar.event_created" | "calendar.event_updated" => {
            if by == me {
                return None;
            }
            let it = &event["event"];
            let includes_me = || {
                let people = it["participants"].as_array().into_iter().flatten();
                people.filter_map(Value::as_str).any(|id| id == me)
            };
            let owner = match it["participants"][0].as_str() {
                Some(owner) => owner.to_owned(),
                None => text(it, "createdBy"),
            };
            let (start, end) = (text(it, "startDate"), text(it, "endDate"));
            let end = if end.is_empty() { start.clone() } else { end };
            let whole = it["allDay"].as_bool() == Some(true) && !start.is_empty();
            let when = describe_when(
                it["startAt"].as_i64().unwrap_or_default(),
                whole.then_some((start.as_str(), end.as_str())),
            );
            let made = kind == "calendar.event_created";
            let (title, body) = match it["type"].as_str()? {
                "meeting" if made && includes_me() => {
                    let title = text(it, "title");
                    let organizer = store.name_of(&by);
                    (format!("{organizer} invited you to “{title}”"), when)
                }
                "vacation" if made => {
                    let direct = it["origin"].as_str() == Some("direct");
                    if !direct || store.me().role != Role::Admin {
                        return None;
                    }
                    let days = it["days"].as_u64().unwrap_or_default();
                    let unit = if days == 1 { "day" } else { "days" };
                    (
                        format!("{} registered vacation", store.name_of(&owner)),
                        format!("{when} · {days} {unit}, no approval"),
                    )
                }
                "vacation" if owner == me => {
                    let decision = event["decision"].as_str()?;
                    let note = text(it, "decisionNote");
                    let note = match note.is_empty() {
                        true => note,
                        false => format!(" · {note}"),
                    };
                    (format!("Vacation {decision}"), format!("{when}{note}"))
                }
                _ => return None,
            };
            Some(alert(
                AlertKind::Calendar,
                "/app/calendar".into(),
                title,
                body,
            ))
        }
        "music.updated" => {
            let room = &event["room"];
            let (dj, name) = (text(room, "djName"), text(room, "name"));
            if room["djId"].as_str()? == me {
                return None;
            }
            let (title, body) = match event["news"].as_str()? {
                "created" => (
                    format!("🎵 {dj} abrió una sala de música"),
                    format!("«{name}»: únete para escuchar lo mismo."),
                ),
                "dj" => (
                    format!("🎧 {dj} es el nuevo DJ"),
                    format!("Ahora controla la música de «{name}»."),
                ),
                _ => return None,
            };
            Some(alert(AlertKind::Music, "/app/music".into(), title, body))
        }
        _ => None,
    }
}

/// One of the bell's.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Kept {
    pub alert: Alert,
    pub at: i64,
    pub read: bool,
}

/// What the bell shows, the newest first. Part of the copy kept on the device.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Bell(Vec<Kept>);

impl Bell {
    pub fn all(&self) -> &[Kept] {
        &self.0
    }

    pub fn unread(&self) -> usize {
        self.0.iter().filter(|it| !it.read).count()
    }

    /// `read`: it happened in front of the person.
    pub fn add(&mut self, alert: Alert, at: i64, read: bool) {
        self.0.insert(0, Kept { alert, at, read });
        self.0.truncate(KEPT);
    }

    pub fn clear(&mut self) {
        self.0.clear();
    }

    /// Whether anything changed.
    pub fn read_all(&mut self) -> bool {
        self.read(|_| true)
    }

    /// The conversation was read, here or on another device.
    pub fn read_channel(&mut self, channel_id: &str) -> bool {
        self.read(|alert| alert.channel_id == channel_id)
    }

    fn read(&mut self, which: impl Fn(&Alert) -> bool) -> bool {
        let mut changed = false;
        for it in self.0.iter_mut().filter(|it| !it.read && which(&it.alert)) {
            it.read = true;
            changed = true;
        }
        changed
    }
}

fn body(message: &Message) -> String {
    if message.is_secret {
        return format!("{SECRET_PREVIEW} sent");
    }
    let text = one_line(&message.text, PREVIEW_CHARS);
    if !text.is_empty() {
        return text;
    }
    let files = &message.attachments;
    if files.iter().any(|f| f.content_type.starts_with("audio/")) {
        "🎤 Voice message".into()
    } else if !files.is_empty() {
        "📎 Sent a file".into()
    } else {
        "New message".into()
    }
}

/// `@ana.maria`: the display name without spaces, or the email's local part.
pub(crate) fn mentions_me(store: &Store, text: &str) -> bool {
    let handles = mentions(text);
    if handles.is_empty() {
        return false;
    }
    let me = store.me();
    let name: String = store.name_of(&me.user_id).split_whitespace().collect();
    handles.contains(&name.to_lowercase())
        || handles.contains(&local_part(&me.email).to_lowercase())
}

/// The `@handles` of a text, in lowercase. Not the `@` of an email address.
fn mentions(text: &str) -> HashSet<String> {
    let in_handle = |c: char| c.is_alphanumeric() || matches!(c, '.' | '_' | '-');
    let mut handles = HashSet::new();
    let mut before = None;
    for (at, c) in text.char_indices() {
        if c == '@' && !before.is_some_and(|b| in_handle(b) || b == '@') {
            let rest = &text[at + 1..];
            let end = rest.find(|c: char| !in_handle(c)).unwrap_or(rest.len());
            // "@ana." at the end of a sentence means "ana".
            let handle = rest[..end].trim_end_matches(['.', '_', '-']);
            if !handle.is_empty() {
                handles.insert(handle.to_lowercase());
            }
        }
        before = Some(c);
    }
    handles
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::model::{Role, SessionUser};

    fn store() -> Store {
        let mut store = Store::new(SessionUser {
            user_id: "me".into(),
            email: "yo@example.test".into(),
            role: Role::Member,
        });
        for event in [
            json!({ "type": "channel.list", "channels": [
                { "channelId": "ch_pub", "name": "general", "type": "public" },
                { "channelId": "ch_priv", "name": "equipo", "type": "private" }] }),
            json!({ "type": "user.list", "users": [
                { "userId": "me", "email": "yo@example.test", "displayName": "Yo Mismo" },
                { "userId": "ana", "email": "ana@example.test", "displayName": "Ana" }] }),
        ] {
            store.apply(serde_json::from_value(event).unwrap(), false);
        }
        store
    }

    fn message(channel_id: &str, text: &str) -> Message {
        Message {
            message_id: "m1".into(),
            channel_id: channel_id.into(),
            sk: "1#x".into(),
            user_id: "ana".into(),
            text: text.into(),
            created_at: 1,
            ..Message::default()
        }
    }

    #[test]
    fn who_gets_told() {
        let store = store();
        let told = |channel: &str, text: &str| alert_for(&store, &message(channel, text));
        // Public channels: only by name.
        assert_eq!(told("ch_pub", "hola a todos"), None);
        assert_eq!(told("ch_pub", "escribe a yo@example.test o a x@yo"), None);
        assert_eq!(
            told("ch_pub", "¿@YoMismo?").unwrap().title,
            "Ana in #general"
        );
        assert!(told("ch_pub", "gracias, @yo.").is_some());
        // Private channels and DMs, even one not in the list yet: everything.
        assert_eq!(told("ch_priv", "hola").unwrap().title, "Ana in #equipo");
        assert_eq!(told("dm_ana_me", "hola").unwrap().title, "Ana");
        assert_eq!(told("ch_unknown", "@yo"), None);

        let mut mine = message("dm_ana_me", "hola");
        mine.user_id = "me".into();
        assert_eq!(alert_for(&store, &mine), None);
        let mut system = message("ch_priv", "Ana added Luis");
        system.kind = Some("system".into());
        assert_eq!(alert_for(&store, &system), None);
        let mut reply = message("ch_priv", "voy");
        reply.parent_sk = Some("0#p".into());
        let alert = alert_for(&store, &reply).unwrap();
        assert_eq!(alert.parent_sk.as_deref(), Some("0#p"));
    }

    #[test]
    fn who_gets_told_of_the_apps() {
        let store = store();
        let told = |event: Value| {
            let kind = event["type"].as_str().unwrap().to_owned();
            alert_for_app(&store, &kind, &event)
        };
        let task = |by: &str, batch: Value| {
            json!({ "type": "board.task_created", "boardId": "b_1", "boardName": "Web",
                "by": by, "batch": batch, "task": { "title": "Portada", "status": "TODO" } })
        };
        let alert = told(task("ana", Value::Null)).unwrap();
        assert_eq!(
            (alert.title.as_str(), alert.path.as_str()),
            ("Web", "/app/tasks/b_1")
        );
        assert_eq!(alert.body, "Ana added “Portada” to To Do");
        assert_eq!(told(task("me", Value::Null)), None);
        assert_eq!(told(task("ana", json!({ "index": 1, "size": 3 }))), None);
        let batch = told(task("ana", json!({ "index": 0, "size": 3 }))).unwrap();
        assert_eq!(
            batch.body,
            "Ana added 3 tasks from ✨ AI call notes to To Do"
        );

        let meeting = |people: Value| {
            json!({ "type": "calendar.event_created", "by": "ana", "event": {
                "type": "meeting", "title": "Revisión", "participants": people,
                "allDay": false, "startAt": 1_798_515_000_000_i64 } })
        };
        let alert = told(meeting(json!(["ana", "me"]))).unwrap();
        assert_eq!(alert.title, "Ana invited you to “Revisión”");
        assert_eq!(alert.body, "Dec 28, 10:30 PM");
        assert_eq!(told(meeting(json!(["ana"]))), None);
        let decided = json!({ "type": "calendar.event_updated", "by": "ana",
            "decision": "approved", "event": { "type": "vacation", "participants": ["me"],
                "allDay": true, "startDate": "2026-12-28", "endDate": "2026-12-30" } });
        let alert = told(decided).unwrap();
        assert_eq!(alert.title, "Vacation approved");
        assert_eq!(alert.body, "2026-12-28 → 2026-12-30");

        let room = json!({ "type": "music.updated", "news": "created",
            "room": { "djId": "ana", "djName": "Ana", "name": "Foco" } });
        assert!(told(room).unwrap().title.contains("Ana abrió una sala"));
        // A room that only changes its song says nothing.
        let song = json!({ "type": "music.updated", "room": { "djId": "ana" } });
        assert_eq!(told(song), None);
    }

    #[test]
    fn the_bell_forgets_what_was_read_and_what_is_old() {
        let of = |channel_id: &str| Alert {
            channel_id: channel_id.into(),
            ..Alert::default()
        };
        let mut bell = Bell::default();
        bell.add(of("ch_a"), 1, false);
        bell.add(of("ch_b"), 2, false);
        bell.add(of("ch_b"), 3, true);
        assert_eq!((bell.unread(), bell.all()[0].at), (2, 3));
        assert!(bell.read_channel("ch_a") && !bell.read_channel("ch_a"));
        assert!(bell.read_all() && bell.unread() == 0);
        (0..KEPT as i64).for_each(|at| bell.add(of("ch_a"), 10 + at, false));
        assert_eq!(bell.all().len(), KEPT);
        assert_eq!(bell.all().last().unwrap().at, 10);
    }

    #[test]
    fn a_secret_never_shows_in_a_notification() {
        let mut secret = message("dm_ana_me", "Tr0ub4dor&3");
        secret.is_secret = true;
        assert_eq!(body(&secret), "🔒 Secret sent");
        let long = body(&message("dm_ana_me", &"dos\nlíneas ".repeat(40)));
        assert!(long.chars().count() <= 120 && long.ends_with('…') && !long.contains('\n'));
    }
}
