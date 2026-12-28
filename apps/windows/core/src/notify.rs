//! Which messages deserve the person's attention, and what the notification says. The
//! rules of the web app's desktop.ts and of the server's pushes.

use std::collections::HashSet;

use crate::model::{ChannelType, Message, SECRET_PREVIEW, dm_members, one_line};
use crate::store::{Store, local_part};

const PREVIEW_CHARS: usize = 120;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Alert {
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
        channel_id,
        parent_sk: message.parent_sk.clone(),
        title,
        body: body(message),
    })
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
    fn a_secret_never_shows_in_a_notification() {
        let mut secret = message("dm_ana_me", "Tr0ub4dor&3");
        secret.is_secret = true;
        assert_eq!(body(&secret), "🔒 Secret sent");
        let long = body(&message("dm_ana_me", &"dos\nlíneas ".repeat(40)));
        assert!(long.chars().count() <= 120 && long.ends_with('…') && !long.contains('\n'));
    }
}
