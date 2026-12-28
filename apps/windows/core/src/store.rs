//! What the app knows: conversations, people and messages, as the server's
//! events leave them. Pure state, so every rule here is tested without a
//! window; the interface draws it and says what it is looking at.

use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};

use crate::model::*;
use crate::session::cache::{MESSAGES_PER_CHANNEL, SNAPSHOT_VERSION, Snapshot};

const MAX_UNREAD: u32 = 100;
/// Messages of one person this close together share one heading.
const GROUP_WINDOW_MS: i64 = 5 * 60 * 1000;

/// What an event changed, so that only that is drawn again.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Changed {
    pub sidebar: bool,
    /// The open conversation: its messages or its header.
    pub conversation: bool,
    /// Someone wrote in a conversation this app has never heard of.
    pub unknown_channel: bool,
}

impl Changed {
    const NOTHING: Self = Self {
        sidebar: false,
        conversation: false,
        unknown_channel: false,
    };
    const ALL: Self = Self {
        sidebar: true,
        conversation: true,
        unknown_channel: false,
    };
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Request {
    Newest,
    Older,
}

#[derive(Default)]
struct Conversation {
    /// Oldest first; the ones not sent yet, last.
    messages: Vec<Message>,
    /// Where the page before `messages` starts. Known only once the server answered.
    cursor: Option<String>,
    /// The server has answered since the last (re)connection.
    fresh: bool,
    request: Option<Request>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SidebarRow {
    Section(&'static str),
    Conversation {
        channel_id: String,
        label: String,
        dm: bool,
        private: bool,
        online: bool,
        unread: u32,
        active: bool,
    },
}

pub struct Store {
    me: SessionUser,
    channels: HashMap<String, Channel>,
    users: HashMap<String, UserProfile>,
    online: HashSet<String>,
    unread: HashMap<String, u32>,
    pinned: Vec<String>,
    channel_order: Vec<String>,
    conversations: HashMap<String, Conversation>,
    active: Option<String>,
}

impl Store {
    pub fn new(me: SessionUser) -> Self {
        Self {
            me,
            channels: HashMap::new(),
            users: HashMap::new(),
            online: HashSet::new(),
            unread: HashMap::new(),
            pinned: Vec::new(),
            channel_order: Vec::new(),
            conversations: HashMap::new(),
            active: None,
        }
    }

    pub fn me(&self) -> &SessionUser {
        &self.me
    }

    pub fn active(&self) -> Option<&str> {
        self.active.as_deref()
    }

    pub fn channel(&self, channel_id: &str) -> Option<&Channel> {
        self.channels.get(channel_id)
    }

    pub fn has_channels(&self) -> bool {
        !self.channels.is_empty()
    }

    /// The open conversation's messages, oldest first.
    pub fn messages(&self) -> &[Message] {
        self.active
            .as_ref()
            .and_then(|id| self.conversations.get(id))
            .map_or(&[], |c| &c.messages)
    }

    /// The open conversation has nothing to show yet and its first page is on its way.
    pub fn is_loading(&self) -> bool {
        self.active
            .as_ref()
            .and_then(|id| self.conversations.get(id))
            .is_some_and(|c| c.messages.is_empty() && !c.fresh)
    }

    pub fn name_of(&self, user_id: &str) -> String {
        match self.users.get(user_id) {
            Some(user) if !user.display_name.is_empty() => user.display_name.clone(),
            Some(user) => local_part(&user.email).to_owned(),
            None if user_id == self.me.user_id => local_part(&self.me.email).to_owned(),
            None => "unknown".to_owned(),
        }
    }

    /// The author's name: someone no longer in the directory still has their email.
    pub fn author_of(&self, message: &Message) -> String {
        if self.users.contains_key(&message.user_id) || message.user_email.is_empty() {
            self.name_of(&message.user_id)
        } else {
            local_part(&message.user_email).to_owned()
        }
    }

    pub fn label_of(&self, channel_id: &str) -> String {
        match dm_peer(channel_id, &self.me.user_id) {
            Some(peer) if peer == self.me.user_id => format!("{} (you)", self.name_of(peer)),
            Some(peer) => self.name_of(peer),
            None => self
                .channels
                .get(channel_id)
                .map_or_else(|| channel_id.to_owned(), |c| c.name.clone()),
        }
    }

    pub fn sidebar(&self) -> Vec<SidebarRow> {
        let mut open: Vec<&Channel> = self.channels.values().filter(|c| !c.archived).collect();
        let place = |c: &Channel| {
            self.channel_order
                .iter()
                .position(|id| *id == c.channel_id)
                .unwrap_or(usize::MAX)
        };
        // Yours first if you ordered them, then the latest to move. #general stays on top.
        open.sort_by_cached_key(|c| {
            (
                c.channel_id != GENERAL_CHANNEL_ID,
                place(c),
                Reverse(c.last_message_at.unwrap_or(0)),
                c.channel_id.clone(),
            )
        });
        let is_pinned = |c: &&Channel| self.pinned.contains(&c.channel_id);
        let is_dm = |c: &&Channel| c.kind == ChannelType::Dm;
        let mut pinned: Vec<&Channel> = open.iter().copied().filter(is_pinned).collect();
        pinned.sort_by_key(|c| self.pinned.iter().position(|id| *id == c.channel_id));

        let mut rows = Vec::with_capacity(open.len() + 3);
        let mut section = |title, channels: Vec<&Channel>| {
            if channels.is_empty() {
                return;
            }
            rows.push(SidebarRow::Section(title));
            rows.extend(channels.into_iter().map(|c| self.sidebar_row(c)));
        };
        let rest = |c: &&Channel| !is_pinned(c);
        section("Pinned", pinned);
        let channels = open.iter().copied().filter(|c| rest(c) && !is_dm(c));
        section("Channels", channels.collect());
        let dms = open.iter().copied().filter(|c| rest(c) && is_dm(c));
        section("Direct messages", dms.collect());
        rows
    }

    fn sidebar_row(&self, channel: &Channel) -> SidebarRow {
        let id = &channel.channel_id;
        SidebarRow::Conversation {
            channel_id: id.clone(),
            label: self.label_of(id),
            dm: channel.kind == ChannelType::Dm,
            private: channel.kind == ChannelType::Private,
            online: dm_peer(id, &self.me.user_id).is_some_and(|peer| self.online.contains(peer)),
            unread: self.unread.get(id).copied().unwrap_or(0),
            active: self.active.as_ref() == Some(id),
        }
    }

    // --- What the person does ---------------------------------------------------

    /// Opens a conversation. Its history is asked for with [`Self::load_newest`].
    pub fn open(&mut self, channel_id: &str) {
        if self.active.as_deref() == Some(channel_id) {
            return;
        }
        // The one left behind keeps a page: going back is instant, and the
        // older pages somebody scrolled through don't pile up in memory.
        if let Some(left) = self
            .active
            .take()
            .and_then(|id| self.conversations.get_mut(&id))
        {
            let confirmed = left
                .messages
                .iter()
                .filter(|m| m.delivery.is_none())
                .count();
            if confirmed > MESSAGES_PER_CHANNEL {
                left.messages.drain(..confirmed - MESSAGES_PER_CHANNEL);
                left.messages.shrink_to_fit();
                left.cursor = None;
                left.fresh = false;
            }
        }
        self.active = Some(channel_id.to_owned());
        self.conversations.entry(channel_id.to_owned()).or_default();
    }

    /// Asks for the newest page of the open conversation, unless it is up to date.
    pub fn load_newest(&mut self) -> Option<ClientAction> {
        let channel_id = self.active.clone()?;
        let conversation = self.conversations.get_mut(&channel_id)?;
        if conversation.fresh || conversation.request.is_some() {
            return None;
        }
        conversation.request = Some(Request::Newest);
        Some(ClientAction::History {
            channel_id,
            cursor: None,
        })
    }

    /// Asks for the page before the oldest message shown, if there is one.
    pub fn load_older(&mut self) -> Option<ClientAction> {
        let channel_id = self.active.clone()?;
        let conversation = self.conversations.get_mut(&channel_id)?;
        if !conversation.fresh || conversation.request.is_some() {
            return None;
        }
        let cursor = Some(conversation.cursor.clone()?);
        conversation.request = Some(Request::Older);
        Some(ClientAction::History { channel_id, cursor })
    }

    /// Writes a message in the open conversation: shown at once, as pending.
    pub fn compose(&mut self, text: &str, now_ms: i64) -> Option<ClientAction> {
        let text = text.trim();
        let channel_id = self.active.clone()?;
        if text.is_empty() || text_too_long(text) {
            return None;
        }
        let client_id = ulid::Ulid::new().to_string();
        let conversation = self.conversations.get_mut(&channel_id)?;
        conversation.messages.push(Message {
            message_id: format!("pending:{client_id}"),
            channel_id: channel_id.clone(),
            sk: String::new(),
            user_id: self.me.user_id.clone(),
            user_email: self.me.email.clone(),
            text: text.to_owned(),
            attachments: Vec::new(),
            created_at: now_ms,
            reactions: Default::default(),
            reply_to: None,
            is_edited: false,
            client_id: Some(client_id.clone()),
            is_secret: false,
            kind: None,
            parent_sk: None,
            reply_count: 0,
            expires_at: None,
            deleted_at: None,
            delivery: Some(Delivery::Pending),
        });
        Some(ClientAction::Message {
            channel_id,
            text: text.to_owned(),
            client_id,
        })
    }

    /// Sends a failed message again, with the same id: the server stores it once.
    pub fn retry(&mut self, client_id: &str) -> Option<ClientAction> {
        let message = self.pending(client_id)?;
        message.delivery = Some(Delivery::Pending);
        Some(ClientAction::Message {
            channel_id: message.channel_id.clone(),
            text: message.text.clone(),
            client_id: client_id.to_owned(),
        })
    }

    /// The server refused it, or never answered. `true` if it was still waiting.
    pub fn fail(&mut self, client_id: &str) -> bool {
        match self.pending(client_id) {
            Some(message) if message.delivery == Some(Delivery::Pending) => {
                message.delivery = Some(Delivery::Failed);
                true
            }
            _ => false,
        }
    }

    fn pending(&mut self, client_id: &str) -> Option<&mut Message> {
        self.conversations
            .values_mut()
            .flat_map(|c| c.messages.iter_mut().rev())
            .find(|m| m.delivery.is_some() && m.client_id.as_deref() == Some(client_id))
    }

    /// The person has the end of the open conversation in front of them: nothing in
    /// it is unread, and the server is told once per newest message of someone else.
    pub fn viewed(&mut self) -> (Changed, Option<ClientAction>) {
        let Some(channel_id) = self.active.clone() else {
            return (Changed::NOTHING, None);
        };
        let had = self.unread.remove(&channel_id).is_some_and(|n| n > 0);
        let changed = Changed {
            sidebar: had,
            ..Changed::NOTHING
        };
        let me = &self.me.user_id;
        let latest = self.conversations.get(&channel_id).and_then(|c| {
            let theirs = |m: &&Message| m.delivery.is_none() && m.user_id != *me;
            c.messages.iter().rev().find(theirs)
        });
        let (Some(latest), Some(channel)) = (latest, self.channels.get_mut(&channel_id)) else {
            return (changed, None);
        };
        if channel
            .reads
            .get(me)
            .is_some_and(|mark| mark.sk >= latest.sk)
        {
            return (changed, None);
        }
        let mark = ReadMark {
            sk: latest.sk.clone(),
            at: latest.created_at,
        };
        channel.reads.insert(me.clone(), mark);
        let sk = latest.sk.clone();
        (changed, Some(ClientAction::Read { channel_id, sk }))
    }

    // --- What the server says ---------------------------------------------------

    /// The socket is new: what was asked for on the old one will never be answered,
    /// and what happened meanwhile is unknown until each conversation is read again.
    pub fn reconnected(&mut self) {
        for conversation in self.conversations.values_mut() {
            conversation.request = None;
            conversation.fresh = false;
        }
    }

    /// `viewing`: the open conversation's end is in front of the person right now.
    pub fn apply(&mut self, event: ServerEvent, viewing: bool) -> Changed {
        match event {
            ServerEvent::MessageNew { message, client_id } => {
                self.receive(message, client_id, viewing)
            }
            ServerEvent::HistoryPage {
                thread: Some(_), ..
            } => Changed::NOTHING,
            ServerEvent::HistoryPage {
                channel_id,
                items,
                next_cursor,
                ..
            } => self.receive_page(&channel_id, items, next_cursor),
            ServerEvent::ChannelList { channels, unread } => {
                self.channels = channels
                    .into_iter()
                    .map(|c| (c.channel_id.clone(), c))
                    .collect();
                if let Some(unread) = unread {
                    self.unread = unread;
                }
                Changed::ALL
            }
            ServerEvent::ChannelChanged { channel } => {
                self.channels.insert(channel.channel_id.clone(), channel);
                Changed::ALL
            }
            ServerEvent::ChannelDeleted { channel_id } => {
                self.channels.remove(&channel_id);
                self.conversations.remove(&channel_id);
                self.unread.remove(&channel_id);
                if self.active.as_deref() == Some(&channel_id) {
                    self.active = None;
                }
                Changed::ALL
            }
            ServerEvent::ChannelRead {
                channel_id,
                user_id,
                sk,
                at,
            } => self.receive_read(channel_id, user_id, ReadMark { sk, at }),
            ServerEvent::UserList { users, online } => {
                self.users = users.into_iter().map(|u| (u.user_id.clone(), u)).collect();
                if let Some(online) = online {
                    self.online = online.into_iter().collect();
                }
                Changed::ALL
            }
            ServerEvent::UserUpdated { user } => {
                self.users.insert(user.user_id.clone(), user);
                Changed::ALL
            }
            ServerEvent::UserConnected { user_id } => {
                let shown = self.has_dm_with(&user_id);
                Changed {
                    sidebar: self.online.insert(user_id) && shown,
                    ..Changed::NOTHING
                }
            }
            ServerEvent::UserDisconnected { user_id } => Changed {
                sidebar: self.online.remove(&user_id) && self.has_dm_with(&user_id),
                ..Changed::NOTHING
            },
            ServerEvent::UserPrefs {
                pinned,
                channel_order,
            } => {
                self.pinned = pinned;
                if let Some(order) = channel_order {
                    self.channel_order = order;
                }
                Changed {
                    sidebar: true,
                    ..Changed::NOTHING
                }
            }
            ServerEvent::MessageReaction {
                channel_id,
                sk,
                reactions,
            } => self.edit(&channel_id, &sk, |m| m.reactions = reactions),
            ServerEvent::MessageUpdated {
                channel_id,
                sk,
                text,
                is_edited,
                deleted_at,
                reply_to,
            } => self.edit(&channel_id, &sk, |m| {
                m.text = text;
                m.is_edited |= is_edited;
                if reply_to.is_some() {
                    m.reply_to = reply_to;
                }
                if deleted_at.is_some() {
                    m.deleted_at = deleted_at;
                    m.text.clear();
                    m.attachments.clear();
                    m.reactions.clear();
                }
            }),
            ServerEvent::MessageDeleted { channel_id, sk } => {
                let Some(conversation) = self.conversations.get_mut(&channel_id) else {
                    return Changed::NOTHING;
                };
                let before = conversation.messages.len();
                conversation.messages.retain(|m| m.sk != sk);
                let gone = conversation.messages.len() != before;
                self.in_conversation(&channel_id, gone)
            }
            ServerEvent::MessageThreadUpdated {
                channel_id,
                sk,
                reply_count,
            } => self.edit(&channel_id, &sk, |m| m.reply_count = reply_count),
            ServerEvent::Error { request_id, .. } => {
                let failed = request_id.is_some_and(|id| self.fail(&id));
                Changed {
                    conversation: failed,
                    ..Changed::NOTHING
                }
            }
            ServerEvent::Unknown => Changed::NOTHING,
        }
    }

    fn in_conversation(&self, channel_id: &str, changed: bool) -> Changed {
        Changed {
            conversation: changed && self.active.as_deref() == Some(channel_id),
            ..Changed::NOTHING
        }
    }

    fn has_dm_with(&self, user_id: &str) -> bool {
        self.channels
            .keys()
            .any(|id| dm_peer(id, &self.me.user_id) == Some(user_id))
    }

    fn edit(&mut self, channel_id: &str, sk: &str, change: impl FnOnce(&mut Message)) -> Changed {
        let message = self
            .conversations
            .get_mut(channel_id)
            .and_then(|c| c.messages.iter_mut().rev().find(|m| m.sk == sk));
        let found = message.map(change).is_some();
        self.in_conversation(channel_id, found)
    }

    fn receive(&mut self, message: Message, client_id: Option<String>, viewing: bool) -> Changed {
        let channel_id = message.channel_id.clone();
        // A thread's replies only show as a count, which has its own event.
        if message.parent_sk.is_some() {
            return Changed::NOTHING;
        }
        let mine = message.user_id == self.me.user_id;
        let active = self.active.as_deref() == Some(&channel_id);
        if let Some(channel) = self.channels.get_mut(&channel_id) {
            channel.last_message_at = channel.last_message_at.max(Some(message.created_at));
        }
        let conversation = self.conversations.entry(channel_id.clone()).or_default();
        let known = conversation
            .messages
            .iter()
            .any(|m| m.message_id == message.message_id);
        if !known {
            let unread = self.unread.entry(channel_id.clone()).or_default();
            *unread = match (mine, active && viewing) {
                (true, _) | (_, true) => 0,
                _ => (*unread + 1).min(MAX_UNREAD),
            };
        }
        let client_id = client_id.or_else(|| message.client_id.clone());
        conversation
            .messages
            .retain(|m| m.delivery.is_none() || m.client_id != client_id);
        insert(&mut conversation.messages, message);
        Changed {
            sidebar: true,
            conversation: active,
            unknown_channel: !self.channels.contains_key(&channel_id),
        }
    }

    fn receive_page(
        &mut self,
        channel_id: &str,
        items: Vec<Message>,
        next_cursor: Option<String>,
    ) -> Changed {
        let conversation = self.conversations.entry(channel_id.to_owned()).or_default();
        let older = conversation.request.take() == Some(Request::Older);
        // A message confirmed only by this page (its event was lost with the socket).
        let confirmed: HashSet<_> = items.iter().filter_map(|m| m.client_id.clone()).collect();
        conversation.messages.retain(|m| {
            m.delivery.is_none()
                || !m
                    .client_id
                    .as_ref()
                    .is_some_and(|id| confirmed.contains(id))
        });
        if older {
            conversation.cursor = next_cursor;
        } else {
            // The newest page is the truth from its first message on: what isn't in it
            // was deleted. What came before stays only if nothing can be missing between.
            let first = items.first().map(|m| m.sk.clone()).unwrap_or_default();
            let joined = conversation.cursor.is_some()
                && conversation
                    .messages
                    .iter()
                    .any(|m| m.delivery.is_none() && m.sk >= first);
            conversation
                .messages
                .retain(|m| m.delivery.is_some() || (joined && m.sk < first));
            if !joined || !conversation.messages.iter().any(|m| m.delivery.is_none()) {
                conversation.cursor = next_cursor;
            }
            conversation.fresh = true;
        }
        for message in items {
            if message.parent_sk.is_none() {
                insert(&mut conversation.messages, message);
            }
        }
        self.in_conversation(channel_id, true)
    }

    fn receive_read(&mut self, channel_id: String, user_id: String, mark: ReadMark) -> Changed {
        let mine = user_id == self.me.user_id;
        let Some(channel) = self.channels.get_mut(&channel_id) else {
            return Changed::NOTHING;
        };
        let sk = mark.sk.clone();
        channel.reads.insert(user_id, mark);
        if !mine {
            return Changed::NOTHING;
        }
        // Read on another device: what is left is what came after, as far as we know.
        let left = self.conversations.get(&channel_id).map_or(0, |c| {
            let after =
                |m: &&Message| m.delivery.is_none() && m.sk > sk && m.user_id != self.me.user_id;
            c.messages.iter().rev().take_while(after).count() as u32
        });
        let before = self.unread.insert(channel_id, left).unwrap_or(0);
        Changed {
            sidebar: before != left,
            ..Changed::NOTHING
        }
    }

    // --- What stays on the device -----------------------------------------------

    pub fn snapshot(&self) -> Snapshot {
        let keep = |c: &Conversation| -> Vec<Message> {
            let mut kept: Vec<Message> = c
                .messages
                .iter()
                .rev()
                .filter(|m| m.delivery.is_none() && !m.is_secret)
                .take(MESSAGES_PER_CHANNEL)
                .cloned()
                .collect();
            kept.reverse();
            kept
        };
        Snapshot {
            version: SNAPSHOT_VERSION,
            channels: self.channels.values().cloned().collect(),
            users: self.users.values().cloned().collect(),
            pinned: self.pinned.clone(),
            channel_order: self.channel_order.clone(),
            messages: self
                .conversations
                .iter()
                .map(|(id, c)| (id.clone(), keep(c)))
                .filter(|(_, kept)| !kept.is_empty())
                .collect(),
        }
    }

    pub fn restore(&mut self, snapshot: Snapshot) {
        let by_id = |c: Channel| (c.channel_id.clone(), c);
        self.channels = snapshot.channels.into_iter().map(by_id).collect();
        let by_id = |u: UserProfile| (u.user_id.clone(), u);
        self.users = snapshot.users.into_iter().map(by_id).collect();
        self.pinned = snapshot.pinned;
        self.channel_order = snapshot.channel_order;
        for (channel_id, messages) in snapshot.messages {
            self.conversations.entry(channel_id).or_default().messages = messages;
        }
    }
}

/// Whether `message` continues `previous`'s group: same person, same day, minutes apart.
pub fn is_grouped(previous: Option<&Message>, message: &Message, same_day: bool) -> bool {
    let system = |m: &Message| m.kind.as_deref() == Some("system");
    previous.is_some_and(|p| {
        same_day
            && !system(p)
            && !system(message)
            && p.user_id == message.user_id
            && message.created_at - p.created_at < GROUP_WINDOW_MS
    })
}

fn local_part(email: &str) -> &str {
    email.split('@').next().unwrap_or(email)
}

/// Puts a confirmed message in its place, over an older copy of itself.
fn insert(messages: &mut Vec<Message>, message: Message) {
    // Almost always the newest: look from the end.
    let confirmed = messages
        .iter()
        .rposition(|m| m.delivery.is_none())
        .map_or(0, |i| i + 1);
    let at = messages[..confirmed].partition_point(|m| m.sk < message.sk);
    if at < confirmed && messages[at].message_id == message.message_id {
        messages[at] = message;
    } else {
        messages.insert(at, message);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const ME: &str = "me";
    const DM: &str = "dm_ana_me";

    fn event(value: serde_json::Value) -> ServerEvent {
        serde_json::from_value(value).unwrap()
    }

    fn message(n: i64, user: &str) -> serde_json::Value {
        json!({ "messageId": format!("m{n}"), "channelId": DM, "sk": format!("{:013}#x", n),
            "userId": user, "userEmail": "", "text": format!("texto {n}"), "attachments": [],
            "createdAt": n })
    }

    fn page(from: i64, to: i64, next: Option<&str>) -> ServerEvent {
        let items: Vec<_> = (from..=to).map(|n| message(n, "ana")).collect();
        event(
            json!({ "type": "history.page", "channelId": DM, "items": items,
            "nextCursor": next }),
        )
    }

    fn store() -> Store {
        let mut store = Store::new(SessionUser {
            user_id: ME.into(),
            email: "yo@example.test".into(),
            role: Role::Member,
        });
        store.apply(
            event(
                json!({ "type": "channel.list", "unread": { DM: 2 }, "channels": [
                { "channelId": DM, "name": DM, "type": "dm" },
                { "channelId": "ch_general", "name": "general", "type": "public" }] }),
            ),
            false,
        );
        store.open(DM);
        store.load_newest().unwrap();
        store
    }

    fn ids(store: &Store) -> Vec<&str> {
        store
            .messages()
            .iter()
            .map(|m| m.message_id.as_str())
            .collect()
    }

    #[test]
    fn a_sent_message_is_shown_once_and_replaced_by_the_servers() {
        let mut store = store();
        store.apply(page(1, 2, None), true);
        let Some(ClientAction::Message { client_id, .. }) = store.compose(" ¿Mañana? ", 5) else {
            panic!("not sent")
        };
        assert_eq!(store.messages().last().unwrap().text, "¿Mañana?");
        assert!(store.fail(&client_id));
        assert!(store.retry(&client_id).is_some());
        let mut mine = message(3, ME);
        mine["clientId"] = json!(client_id);
        let confirmed = json!({ "type": "message.new", "message": mine, "clientId": client_id });
        // Told twice (the retry crossed the confirmation): still one.
        store.apply(event(confirmed.clone()), true);
        store.apply(event(confirmed), true);
        assert_eq!(ids(&store), ["m1", "m2", "m3"]);
        assert!(!store.fail(&client_id));
    }

    #[test]
    fn older_pages_join_and_a_gap_drops_what_came_before_it() {
        let mut store = store();
        store.apply(page(5, 6, Some("c5")), true);
        assert!(matches!(store.load_older(),
            Some(ClientAction::History { cursor: Some(c), .. }) if c == "c5"));
        assert_eq!(store.load_older(), None, "one request at a time");
        store.apply(page(3, 4, Some("c3")), true);
        assert_eq!(ids(&store), ["m3", "m4", "m5", "m6"]);

        // Back from a short cut: m6 was deleted meanwhile, m7 is new, m3 and m4 stay.
        store.reconnected();
        store.load_newest().unwrap();
        let items = [message(5, "ana"), message(7, "ana")];
        store.apply(
            event(
                json!({ "type": "history.page", "channelId": DM, "items": items,
                "nextCursor": "c5" }),
            ),
            true,
        );
        assert_eq!(ids(&store), ["m3", "m4", "m5", "m7"]);

        // Back from a long one: there may be more between, so only the new page is certain.
        store.reconnected();
        store.load_newest().unwrap();
        store.apply(page(20, 21, Some("c20")), true);
        assert_eq!(ids(&store), ["m20", "m21"]);
    }

    #[test]
    fn unread_counts_until_seen_and_the_server_is_told_once() {
        let mut store = store();
        store.apply(page(1, 2, None), false);
        let new = json!({ "type": "message.new", "message": message(3, "ana"), "clientId": "x" });
        store.apply(event(new), false);
        let unread = |s: &Store| s.unread.get(DM).copied().unwrap_or(0);
        assert_eq!(unread(&store), 3);
        let (changed, action) = store.viewed();
        assert!(changed.sidebar);
        assert!(
            matches!(action, Some(ClientAction::Read { sk, .. }) if sk.starts_with("0000000000003"))
        );
        assert_eq!(store.viewed(), (Changed::NOTHING, None));
        assert_eq!(unread(&store), 0);
    }

    #[test]
    fn the_snapshot_has_no_secrets_and_nothing_unsent() {
        let mut store = store();
        store.apply(page(1, 1, None), true);
        let mut secret = message(2, "ana");
        secret["isSecret"] = json!(true);
        store.apply(
            event(json!({ "type": "message.new", "message": secret })),
            true,
        );
        store.compose("sin enviar", 3);
        let kept = store.snapshot();
        assert_eq!(kept.messages[DM].len(), 1);
        let mut again = Store::new(store.me().clone());
        again.restore(kept);
        again.open(DM);
        assert_eq!(ids(&again), ["m1"]);
        assert!(
            again.load_newest().is_some(),
            "what was kept is still read again"
        );
    }
}
