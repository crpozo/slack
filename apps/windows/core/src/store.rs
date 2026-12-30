//! What the app knows: conversations, people and messages, as the server's
//! events leave them. Pure state, so every rule here is tested without a
//! window; the interface draws it and says what it is looking at.

mod sidebar;

use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::api::normalize_for_search;
use crate::credentials::is_credential;
use crate::model::*;
use crate::notify::{Bell, mentions_me};
use crate::session::cache::{MESSAGES_PER_CHANNEL, SNAPSHOT_VERSION, Snapshot};
pub use sidebar::{ConversationRow, Glyph, Mark, RowOptions, Section, SidebarRow};

const MAX_UNREAD: u32 = 100;
/// Messages of one person this close together share one heading.
const GROUP_WINDOW_MS: i64 = 5 * 60 * 1000;
/// Someone who is typing says so every 3 seconds; this long after the last time, they stopped.
const TYPING_MS: i64 = 6_000;
const MAX_FOUND: usize = 12;

/// What an event changed, so that only that is drawn again.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Changed {
    pub sidebar: bool,
    /// The open conversation: its messages or its header.
    pub conversation: bool,
    /// The open thread: its first message or its replies.
    pub thread: bool,
    /// Who is writing in the open conversation.
    pub typing: bool,
    /// Someone wrote in a conversation this app has never heard of.
    pub unknown_channel: bool,
}

impl Changed {
    const NOTHING: Self = Self {
        sidebar: false,
        conversation: false,
        thread: false,
        typing: false,
        unknown_channel: false,
    };
    const ALL: Self = Self {
        sidebar: true,
        conversation: true,
        thread: true,
        ..Self::NOTHING
    };
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Request {
    Newest,
    Older,
}

/// A conversation's messages, or the replies of a thread.
#[derive(Default)]
struct Log {
    /// Oldest first; the ones not sent yet, last.
    messages: Vec<Message>,
    /// Where the page before `messages` starts. Known only once the server answered.
    cursor: Option<String>,
    /// The server has answered since the last (re)connection.
    fresh: bool,
    request: Option<Request>,
}

/// What the person wrote, on its way to [`Store::compose`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Draft {
    pub text: String,
    /// Those still uploading have no `key`; [`Store::attach`] brings the finished ones.
    pub attachments: Vec<Attachment>,
    /// Text only, and never in a thread: the server's rule.
    pub secret: bool,
    /// The `sk` of the message of the open conversation it answers.
    pub reply_to: Option<String>,
    /// For the open thread, not the conversation.
    pub in_thread: bool,
}

/// The open thread.
#[derive(Clone, Copy, Debug)]
pub struct Thread<'a> {
    pub parent: &'a Message,
    /// Oldest first.
    pub replies: &'a [Message],
    /// Nothing to show yet, and its first page is on its way.
    pub loading: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Person {
    pub user_id: String,
    pub name: String,
    pub email: String,
    pub online: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    Channel(String),
    /// Someone there is no conversation with yet (see [`Store::dm_with`]).
    Person(String),
}

/// A conversation or a person for Ctrl+K.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub target: Target,
    pub label: String,
    pub mark: Mark,
}

pub struct Store {
    me: SessionUser,
    channels: HashMap<String, Channel>,
    users: HashMap<String, UserProfile>,
    online: HashSet<String>,
    unread: HashMap<String, u32>,
    /// Of the unread ones in public channels, how many mention this person.
    mentions: HashMap<String, u32>,
    pinned: Vec<String>,
    channel_order: Vec<String>,
    conversations: HashMap<String, Log>,
    active: Option<String>,
    /// Where the person had read up to when they opened the conversation, if there was more.
    unread_after: Option<String>,
    /// The open thread's first message, for when the conversation's list no longer has it.
    thread: Option<Message>,
    /// By the `sk` of their first message: the open thread, and those with something unsent.
    threads: HashMap<String, Log>,
    /// Channel and person, and when they last said they were writing.
    typing: HashMap<(String, String), i64>,
    drafts: HashMap<String, String>,
    pub bell: Bell,
}

impl Store {
    pub fn new(me: SessionUser) -> Self {
        Self {
            me,
            channels: HashMap::new(),
            users: HashMap::new(),
            online: HashSet::new(),
            unread: HashMap::new(),
            mentions: HashMap::new(),
            pinned: Vec::new(),
            channel_order: Vec::new(),
            conversations: HashMap::new(),
            active: None,
            unread_after: None,
            thread: None,
            threads: HashMap::new(),
            typing: HashMap::new(),
            drafts: HashMap::new(),
            bell: Bell::default(),
        }
    }

    pub fn me(&self) -> &SessionUser {
        &self.me
    }

    pub fn active(&self) -> Option<&str> {
        self.active.as_deref()
    }

    pub fn channels(&self) -> impl Iterator<Item = &Channel> {
        self.channels.values()
    }

    /// Everyone, from outside too.
    pub fn users(&self) -> impl Iterator<Item = &UserProfile> {
        self.users.values()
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

    /// A message of the open conversation or the open thread.
    pub fn message(&self, sk: &str) -> Option<&Message> {
        // The ones not sent yet have no key.
        if sk.is_empty() {
            return None;
        }
        let thread = self.thread();
        let replies = thread.map_or(&[] as &[Message], |t| t.replies);
        let mut all = self.messages().iter().rev().chain(replies);
        all.find(|m| m.sk == sk)
            .or_else(|| thread.map(|t| t.parent).filter(|parent| parent.sk == sk))
    }

    /// The open thread, if there is one.
    pub fn thread(&self) -> Option<Thread<'_>> {
        let kept = self.thread.as_ref()?;
        let log = self.threads.get(&kept.sk)?;
        let listed = self.messages().iter().rev().find(|m| m.sk == kept.sk);
        Some(Thread {
            parent: listed.unwrap_or(kept),
            replies: &log.messages,
            loading: log.messages.is_empty() && !log.fresh,
        })
    }

    /// Where the unread messages started when the conversation was opened.
    pub fn first_unread(&self) -> Option<&str> {
        let after = self.unread_after.as_ref()?;
        self.messages()
            .iter()
            .find(|m| m.delivery.is_none() && m.sk > *after && m.user_id != self.me.user_id)
            .map(|m| m.sk.as_str())
    }

    /// Who has read this person's last message; nobody unless it is also the last of all.
    pub fn seen_by(&self) -> Vec<String> {
        let last = self.messages().last();
        let mine = last.filter(|m| m.user_id == self.me.user_id && m.delivery.is_none());
        let channel = self.active.as_ref().and_then(|id| self.channels.get(id));
        let (Some(message), Some(channel)) = (mine, channel) else {
            return Vec::new();
        };
        let mut names: Vec<String> = channel
            .reads
            .iter()
            .filter(|(user_id, mark)| **user_id != self.me.user_id && mark.sk >= message.sk)
            .map(|(user_id, _)| self.name_of(user_id))
            .collect();
        names.sort();
        names
    }

    /// Who is writing in the open conversation. Ask again a few seconds later: nobody
    /// says when they stop.
    pub fn typing(&mut self, now_ms: i64) -> Vec<String> {
        self.typing.retain(|_, at| now_ms - *at < TYPING_MS);
        let here = |channel_id: &String| self.active.as_ref() == Some(channel_id);
        let mut names: Vec<String> = self
            .typing
            .keys()
            .filter(|(channel_id, _)| here(channel_id))
            .map(|(_, user_id)| self.name_of(user_id))
            .collect();
        names.sort();
        names
    }

    /// What waits for this person by name: direct messages, private channels and mentions.
    pub fn unread_total(&self) -> u32 {
        let direct = |id: &String| {
            dm_members(id).is_some()
                || self
                    .channels
                    .get(id)
                    .is_some_and(|c| c.kind != ChannelType::Public)
        };
        let unread = self.unread.iter().filter(|(id, _)| direct(id));
        unread.map(|(_, n)| n).sum::<u32>() + self.mentions.values().sum::<u32>()
    }

    pub fn draft(&self, channel_id: &str) -> Option<&str> {
        self.drafts.get(channel_id).map(String::as_str)
    }

    pub fn set_draft(&mut self, channel_id: &str, text: String) {
        if text.trim().is_empty() {
            self.drafts.remove(channel_id);
        } else {
            self.drafts.insert(channel_id.to_owned(), text);
        }
    }

    // The server has the last word on these four; they only decide what is offered.

    /// This person's newest message here, to change it with ↑.
    pub fn my_last(&self) -> Option<&Message> {
        let mut messages = self.messages().iter().rev();
        messages.find(|m| m.user_id == self.me.user_id && !m.text.is_empty() && self.can_edit(m))
    }

    /// Whether a password sent here can be kept in the Vault: it is only the team's.
    pub fn has_vault(&self, channel_id: &str) -> bool {
        let guest = |id: &str| self.users.get(id).is_some_and(|u| u.role == Role::Guest);
        let outside = match dm_members(channel_id) {
            Some((one, other)) => guest(one) || guest(other),
            None => match self.channels.get(channel_id) {
                Some(channel) => channel.members.iter().any(|id| guest(id)),
                None => true,
            },
        };
        self.me.role != Role::Guest && !outside
    }

    pub fn can_edit(&self, message: &Message) -> bool {
        self.can_react(message)
            && message.user_id == self.me.user_id
            && message.kind.is_none()
            && !message.is_secret
            && !message.text.is_empty()
    }

    pub fn can_delete(&self, message: &Message) -> bool {
        self.can_react(message)
            && (message.user_id == self.me.user_id || self.me.role == Role::Admin)
    }

    pub fn can_react(&self, message: &Message) -> bool {
        message.delivery.is_none() && message.deleted_at.is_none() && !message.is_system()
    }

    pub fn can_pin(&self, message: &Message) -> bool {
        self.can_react(message)
            && !message.is_secret
            && self.me.role != Role::Guest
            && !self
                .channels
                .get(&message.channel_id)
                .is_some_and(|c| c.archived)
    }

    /// Everyone this person can write to, by name. Guests can't have direct messages.
    pub fn people(&self) -> Vec<Person> {
        if self.me.role == Role::Guest {
            return Vec::new();
        }
        let mut people: Vec<Person> = self
            .users
            .values()
            .filter(|u| u.user_id != self.me.user_id && u.role != Role::Guest)
            .map(|u| Person {
                user_id: u.user_id.clone(),
                name: self.name_of(&u.user_id),
                email: u.email.clone(),
                online: self.online.contains(&u.user_id),
            })
            .collect();
        people.sort_by_cached_key(|p| (normalize_for_search(&p.name), p.user_id.clone()));
        people
    }

    /// People from outside who already come in through some channel or board.
    pub fn outsiders(&self) -> Vec<Person> {
        let guests = self.users.values().filter(|u| u.role == Role::Guest);
        let mut people: Vec<Person> = guests
            .map(|u| Person {
                user_id: u.user_id.clone(),
                name: self.name_of(&u.user_id),
                email: u.email.clone(),
                online: false,
            })
            .collect();
        people.sort_by_cached_key(|p| (normalize_for_search(&p.name), p.user_id.clone()));
        people
    }

    /// The names of who reads a private channel from outside the team. For the team to know:
    /// nobody when it is a guest who asks.
    pub fn outsiders_in(&self, channel_id: &str) -> Vec<String> {
        let channel = self.channels.get(channel_id);
        let private = channel.filter(|c| c.kind == ChannelType::Private);
        if self.me.role == Role::Guest {
            return Vec::new();
        }
        let members = private.map(|c| c.members.as_slice()).unwrap_or_default();
        let guest = |id: &&String| self.users.get(*id).is_some_and(|u| u.role == Role::Guest);
        members
            .iter()
            .filter(guest)
            .map(|id| self.name_of(id))
            .collect()
    }

    /// The conversation with someone, or how to ask the server for it: its answer is
    /// `ServerEvent::DmOpened` with the same request id.
    #[allow(clippy::result_large_err)]
    pub fn dm_with(&self, user_id: &str) -> Result<String, ClientAction> {
        let channel_id = dm_id(&self.me.user_id, user_id);
        if self.channels.contains_key(&channel_id) {
            return Ok(channel_id);
        }
        Err(ClientAction::OpenDm {
            with_user_id: user_id.to_owned(),
            request_id: ulid::Ulid::new().to_string(),
        })
    }

    /// Conversations and people for Ctrl+K, best first; with no query, the latest conversations.
    pub fn find(&self, query: &str) -> Vec<Found> {
        let query = normalize_for_search(query.trim());
        let open = self.channels.values().filter(|c| !c.archived);
        // How well it matches, then the latest to move.
        let mut found: Vec<((u8, Reverse<i64>, String), Found)> = open
            .filter_map(|c| {
                let label = self.label_of(&c.channel_id);
                let peer = dm_peer(&c.channel_id, &self.me.user_id);
                let email = peer.and_then(|id| self.users.get(id)).map(|u| &*u.email);
                let rank = rank(&label, email, &query)?;
                let at = Reverse(c.last_message_at.unwrap_or(0));
                let found = Found {
                    target: Target::Channel(c.channel_id.clone()),
                    mark: self.mark_of(c),
                    label,
                };
                Some(((rank, at, normalize_for_search(&found.label)), found))
            })
            .collect();
        if !query.is_empty() {
            let new = self.people().into_iter().filter(|p| {
                let channel_id = dm_id(&self.me.user_id, &p.user_id);
                !self.channels.contains_key(&channel_id)
            });
            found.extend(new.filter_map(|p| {
                let rank = rank(&p.name, Some(&p.email), &query)?;
                let key = (rank, Reverse(0), normalize_for_search(&p.name));
                let found = Found {
                    target: Target::Person(p.user_id),
                    label: p.name,
                    mark: Mark::Person { online: p.online },
                };
                Some((key, found))
            }));
        }
        found.sort_by(|(a, _), (b, _)| a.cmp(b));
        found.truncate(MAX_FOUND);
        found.into_iter().map(|(_, found)| found).collect()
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
            None if user_id.starts_with(WHATSAPP_AUTHOR) => whatsapp_number(user_id),
            None => "unknown".to_owned(),
        }
    }

    /// The author's name: someone no longer in the directory still has their email.
    pub fn author_of(&self, message: &Message) -> String {
        let theirs = message.whatsapp.as_ref();
        if let Some(them) = theirs.filter(|it| it.direction.as_deref() == Some("in"))
            && them
                .name
                .as_deref()
                .is_some_and(|name| !name.trim().is_empty())
        {
            return them.called();
        }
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

    // --- What the person does ---------------------------------------------------

    /// Opens a conversation. Its history is asked for with [`Self::load_newest`].
    pub fn open(&mut self, channel_id: &str) {
        if self.active.as_deref() == Some(channel_id) {
            return;
        }
        self.close_thread();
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
        let read = |c: &Channel| c.reads.get(&self.me.user_id).map(|mark| mark.sk.clone());
        self.unread_after = match self.unread.get(channel_id) {
            None | Some(0) => None,
            Some(_) => self
                .channels
                .get(channel_id)
                .map(|c| read(c).unwrap_or_default()),
        };
    }

    /// Opens the thread of a message of the open conversation. Its replies are asked for
    /// with [`Self::load_thread`].
    pub fn open_thread(&mut self, parent_sk: &str) {
        if self.thread.as_ref().is_some_and(|p| p.sk == parent_sk) {
            return;
        }
        let mut sent = self.messages().iter().filter(|m| m.delivery.is_none());
        let Some(parent) = sent.find(|m| m.sk == parent_sk).cloned() else {
            return;
        };
        self.close_thread();
        self.threads.entry(parent.sk.clone()).or_default();
        self.thread = Some(parent);
    }

    pub fn close_thread(&mut self) {
        let Some(parent) = self.thread.take() else {
            return;
        };
        // Its replies are read again next time; one still on its way out has to stay.
        let unsent = |log: &Log| log.messages.iter().any(|m| m.delivery.is_some());
        if !self.threads.get(&parent.sk).is_some_and(unsent) {
            self.threads.remove(&parent.sk);
        }
    }

    /// Asks for the open thread's newest replies or, once they are here, for the page
    /// before them, if there is one.
    pub fn load_thread(&mut self) -> Option<ClientAction> {
        let parent = self.thread.as_ref()?;
        let log = self.threads.get_mut(&parent.sk)?;
        if log.request.is_some() {
            return None;
        }
        let (request, cursor) = if log.fresh {
            (Request::Older, Some(log.cursor.clone()?))
        } else {
            (Request::Newest, None)
        };
        log.request = Some(request);
        Some(ClientAction::History {
            channel_id: parent.channel_id.clone(),
            cursor,
            thread: Some(parent.reference()),
        })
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
            thread: None,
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
        Some(ClientAction::History {
            channel_id,
            cursor,
            thread: None,
        })
    }

    /// Writes a message in the open conversation or thread: shown at once, as pending. Its
    /// client id, to send it with [`Self::outgoing`]. `None`: there is nothing to send, it's
    /// too long, or the server wouldn't take it (see [`Draft`]).
    pub fn compose(&mut self, draft: Draft, now_ms: i64) -> Option<String> {
        let text = draft.text.trim();
        let files = draft.attachments.len();
        if (text.is_empty() && files == 0) || files > MAX_ATTACHMENTS || text_too_long(text) {
            return None;
        }
        if draft.secret && (files > 0 || draft.in_thread) {
            return None;
        }
        let channel_id = self.active.clone()?;
        let answered = draft.reply_to.as_deref().and_then(|sk| self.message(sk));
        let reply_to = answered.map(Message::quote);
        let parent = if draft.in_thread {
            Some(self.thread.as_ref()?.reference())
        } else {
            None
        };
        let log = match &parent {
            Some(parent) => self.threads.get_mut(&parent.sk)?,
            None => self.conversations.get_mut(&channel_id)?,
        };
        let client_id = ulid::Ulid::new().to_string();
        let (parent_id, parent_sk) = parent.map(|p| (p.message_id, p.sk)).unzip();
        log.messages.push(Message {
            message_id: format!("pending:{client_id}"),
            channel_id,
            user_id: self.me.user_id.clone(),
            user_email: self.me.email.clone(),
            text: text.to_owned(),
            attachments: draft.attachments,
            created_at: now_ms,
            reply_to,
            client_id: Some(client_id.clone()),
            is_secret: draft.secret,
            parent_id,
            parent_sk,
            delivery: Some(Delivery::Pending),
            ..Message::default()
        });
        Some(client_id)
    }

    /// The files of a message not sent yet finished uploading: they replace those it had.
    pub fn attach(&mut self, client_id: &str, files: Vec<Attachment>) {
        if let Some(message) = self.unsent_mut(client_id) {
            message.attachments = files;
        }
    }

    /// The action that sends a message, or sends it again: the id is the same, so the
    /// server stores it once. `None` while a file of it is still uploading.
    pub fn outgoing(&self, client_id: &str) -> Option<ClientAction> {
        let message = self.unsent(client_id)?;
        if message.attachments.iter().any(|file| file.key.is_empty()) {
            return None;
        }
        let thread = message.parent_id.clone().zip(message.parent_sk.clone());
        Some(ClientAction::Message {
            channel_id: message.channel_id.clone(),
            text: message.text.clone(),
            client_id: client_id.to_owned(),
            attachments: message.attachments.clone(),
            is_secret: message.is_secret,
            reply_to: message.reply_to.as_ref().map(|quoted| MessageRef {
                message_id: quoted.message_id.clone(),
                sk: quoted.sk.clone(),
            }),
            thread: thread.map(|(message_id, sk)| MessageRef { message_id, sk }),
        })
    }

    /// A failed message is about to be sent again. `false`: it hadn't failed.
    pub fn retry(&mut self, client_id: &str) -> bool {
        self.deliver(client_id, Delivery::Failed, Delivery::Pending)
    }

    pub fn is_pending(&self, client_id: &str) -> bool {
        self.unsent(client_id)
            .is_some_and(|m| m.delivery == Some(Delivery::Pending))
    }

    /// Throws away a message that failed.
    pub fn discard(&mut self, client_id: &str) {
        for log in self
            .conversations
            .values_mut()
            .chain(self.threads.values_mut())
        {
            log.messages.retain(|m| {
                m.delivery != Some(Delivery::Failed) || m.client_id.as_deref() != Some(client_id)
            });
        }
    }

    /// The server refused it, or never answered. `true` if it was still waiting.
    pub fn fail(&mut self, client_id: &str) -> bool {
        self.deliver(client_id, Delivery::Pending, Delivery::Failed)
    }

    fn deliver(&mut self, client_id: &str, from: Delivery, to: Delivery) -> bool {
        match self.unsent_mut(client_id) {
            Some(message) if message.delivery == Some(from) => {
                message.delivery = Some(to);
                true
            }
            _ => false,
        }
    }

    fn unsent(&self, client_id: &str) -> Option<&Message> {
        self.conversations
            .values()
            .chain(self.threads.values())
            .flat_map(|log| log.messages.iter().rev())
            .find(|m| m.delivery.is_some() && m.client_id.as_deref() == Some(client_id))
    }

    fn unsent_mut(&mut self, client_id: &str) -> Option<&mut Message> {
        self.conversations
            .values_mut()
            .chain(self.threads.values_mut())
            .flat_map(|log| log.messages.iter_mut().rev())
            .find(|m| m.delivery.is_some() && m.client_id.as_deref() == Some(client_id))
    }

    /// Adds this person's reaction to a message, or takes it back: shown at once.
    pub fn toggle_reaction(&mut self, sk: &str, emoji: &str) -> Option<ClientAction> {
        let message = self.message(sk).filter(|m| self.can_react(m))?;
        let channel_id = message.channel_id.clone();
        let me = self.me.user_id.clone();
        let op = match message.reactions.get(emoji) {
            Some(people) if people.contains(&me) => ReactOp::Remove,
            _ => ReactOp::Add,
        };
        self.change(&channel_id, sk, |m| {
            let people = m.reactions.entry(emoji.to_owned()).or_default();
            match op {
                ReactOp::Add => people.push(me),
                ReactOp::Remove => people.retain(|id| *id != me),
            }
            m.reactions.retain(|_, people| !people.is_empty());
        });
        Some(ClientAction::React {
            channel_id,
            sk: sk.to_owned(),
            emoji: emoji.to_owned(),
            op,
        })
    }

    /// Changes the text of one of this person's messages: shown at once. `None`: it can't
    /// be changed, or it's the same.
    pub fn edit(&mut self, sk: &str, text: &str) -> Option<ClientAction> {
        let text = text.trim();
        let message = self.message(sk).filter(|m| self.can_edit(m))?;
        if text.is_empty() || text == message.text || text_too_long(text) {
            return None;
        }
        let channel_id = message.channel_id.clone();
        self.change(&channel_id, sk, |m| {
            m.text = text.to_owned();
            m.is_edited = true;
        });
        Some(ClientAction::Edit {
            channel_id,
            sk: sk.to_owned(),
            text: text.to_owned(),
        })
    }

    /// Pins a message or unpins it. Shown when the server says so: it can refuse.
    pub fn set_pinned(&mut self, sk: &str, pinned: bool) -> Option<ClientAction> {
        let message = self.message(sk).filter(|m| self.can_pin(m))?;
        (message.pinned_at.is_some() != pinned).then(|| ClientAction::Pin {
            channel_id: message.channel_id.clone(),
            sk: sk.to_owned(),
            pinned,
        })
    }

    /// The person has the end of the open conversation in front of them: nothing in
    /// it is unread, and the server is told once per newest message of someone else.
    pub fn viewed(&mut self) -> (Changed, Option<ClientAction>) {
        let Some(channel_id) = self.active.clone() else {
            return (Changed::NOTHING, None);
        };
        let had = self.unread.remove(&channel_id).is_some_and(|n| n > 0);
        self.mentions.remove(&channel_id);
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
        let conversations = self.conversations.values_mut();
        for log in conversations.chain(self.threads.values_mut()) {
            log.request = None;
            log.fresh = false;
        }
    }

    /// `viewing`: the open conversation's end is in front of the person right now.
    pub fn apply(&mut self, event: ServerEvent, viewing: bool) -> Changed {
        match event {
            ServerEvent::MessageNew { message, client_id } => {
                self.receive(message, client_id, viewing)
            }
            ServerEvent::HistoryPage {
                thread: Some(parent),
                items,
                next_cursor,
                ..
            } => match self.threads.get_mut(&parent.sk) {
                Some(log) => {
                    log.receive_page(items, next_cursor);
                    self.in_thread(&parent.sk)
                }
                // Closed before its answer came.
                None => Changed::NOTHING,
            },
            ServerEvent::HistoryPage {
                channel_id,
                mut items,
                next_cursor,
                thread: None,
            } => {
                items.retain(|m| m.parent_sk.is_none());
                let log = self.conversations.entry(channel_id.clone()).or_default();
                log.receive_page(items, next_cursor);
                self.in_conversation(&channel_id, true)
            }
            ServerEvent::ChannelList { channels, unread } => {
                self.channels = channels
                    .into_iter()
                    .map(|c| (c.channel_id.clone(), c))
                    .collect();
                if let Some(unread) = unread {
                    self.unread = unread;
                    let left = |id: &String| self.unread.get(id).is_some_and(|n| *n > 0);
                    self.mentions.retain(|id, _| left(id));
                }
                Changed::ALL
            }
            ServerEvent::ChannelChanged { channel, .. } => {
                self.channels.insert(channel.channel_id.clone(), channel);
                Changed::ALL
            }
            ServerEvent::ChannelDeleted { channel_id } => {
                self.channels.remove(&channel_id);
                self.conversations.remove(&channel_id);
                self.unread.remove(&channel_id);
                self.mentions.remove(&channel_id);
                self.drafts.remove(&channel_id);
                if self.active.as_deref() == Some(&channel_id) {
                    self.close_thread();
                    self.active = None;
                }
                let elsewhere = |m: &Message| m.channel_id != channel_id;
                self.threads
                    .retain(|_, log| log.messages.first().is_none_or(elsewhere));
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
            ServerEvent::UserConnected { user_id } => Changed {
                sidebar: self.online.insert(user_id),
                ..Changed::NOTHING
            },
            ServerEvent::UserDisconnected { user_id } => Changed {
                sidebar: self.online.remove(&user_id),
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
            } => self.change(&channel_id, &sk, |m| m.reactions = reactions),
            ServerEvent::MessageUpdated {
                channel_id,
                sk,
                text,
                is_edited,
                deleted_at,
                reply_to,
                meeting,
                ai_notes,
            } => self.change(&channel_id, &sk, |m| {
                m.text = text;
                m.is_edited |= is_edited;
                if meeting.is_some() {
                    m.meeting = meeting;
                }
                if let Some(notes) = ai_notes {
                    m.ai_notes = Some(*notes);
                }
                if reply_to.is_some() {
                    m.reply_to = reply_to;
                }
                if deleted_at.is_some() {
                    m.deleted_at = deleted_at;
                    m.text.clear();
                    m.attachments.clear();
                    m.reactions.clear();
                    m.reply_to = None;
                    m.kind = None;
                    m.is_edited = false;
                    m.is_secret = false;
                }
            }),
            ServerEvent::MessageDeleted { channel_id, sk } => self.remove(&channel_id, &sk),
            ServerEvent::MessageThreadUpdated {
                channel_id,
                sk,
                reply_count,
                reply_user_ids,
            } => self.change(&channel_id, &sk, |m| {
                m.reply_count = reply_count;
                m.reply_user_ids = reply_user_ids;
            }),
            ServerEvent::MessagePinned {
                channel_id,
                sk,
                pinned_at,
            } => self.change(&channel_id, &sk, |m| m.pinned_at = pinned_at),
            ServerEvent::UserTyping {
                channel_id,
                user_id,
            } => {
                if user_id == self.me.user_id {
                    return Changed::NOTHING;
                }
                let typing = self.active.as_ref() == Some(&channel_id);
                self.typing.insert((channel_id, user_id), now_ms());
                Changed {
                    typing,
                    ..Changed::NOTHING
                }
            }
            ServerEvent::Error { request_id, .. } => {
                let failed = request_id.is_some_and(|id| self.fail(&id));
                Changed {
                    conversation: failed,
                    thread: failed,
                    ..Changed::NOTHING
                }
            }
            // Whoever asked for these was told: they change nothing here.
            ServerEvent::DmOpened { .. }
            | ServerEvent::PresignResult { .. }
            | ServerEvent::Unknown => Changed::NOTHING,
        }
    }

    fn in_conversation(&self, channel_id: &str, changed: bool) -> Changed {
        Changed {
            conversation: changed && self.active.as_deref() == Some(channel_id),
            ..Changed::NOTHING
        }
    }

    fn in_thread(&self, parent_sk: &str) -> Changed {
        Changed {
            thread: self.thread.as_ref().is_some_and(|p| p.sk == parent_sk),
            ..Changed::NOTHING
        }
    }

    /// Changes a message wherever it is: its conversation's list or a thread.
    fn change(&mut self, channel_id: &str, sk: &str, change: impl FnOnce(&mut Message)) -> Changed {
        let parent = parent_sk_of(sk);
        let log = match parent {
            Some(parent) => self.threads.get_mut(parent),
            None => self.conversations.get_mut(channel_id),
        };
        let listed = log.and_then(|log| log.messages.iter_mut().rev().find(|m| m.sk == sk));
        let kept = self.thread.as_mut().filter(|m| m.sk == sk);
        let Some(message) = listed.or(kept) else {
            return Changed::NOTHING;
        };
        change(message);
        // A thread shows its first message too.
        Changed {
            thread: self.in_thread(parent.unwrap_or(sk)).thread,
            ..self.in_conversation(channel_id, parent.is_none())
        }
    }

    /// A message was deleted for good (one with replies stays, empty: see `MessageUpdated`).
    fn remove(&mut self, channel_id: &str, sk: &str) -> Changed {
        if let Some(parent) = parent_sk_of(sk) {
            if let Some(log) = self.threads.get_mut(parent) {
                log.messages.retain(|m| m.sk != sk);
            }
            return self.in_thread(parent);
        }
        let mut changed = self.in_thread(sk);
        if changed.thread {
            self.close_thread();
        }
        let Some(log) = self.conversations.get_mut(channel_id) else {
            return changed;
        };
        let Some(at) = log.messages.iter().rposition(|m| m.sk == sk) else {
            return changed;
        };
        let gone = log.messages.remove(at);
        // Still counted as unread here: it no longer is.
        let read = self
            .channels
            .get(channel_id)
            .and_then(|c| c.reads.get(&self.me.user_id))
            .is_some_and(|mark| mark.sk >= gone.sk);
        if let Some(unread) = self.unread.get_mut(channel_id)
            && *unread > 0
            && !read
            && gone.user_id != self.me.user_id
        {
            *unread -= 1;
            if *unread == 0 {
                self.mentions.remove(channel_id);
            }
            changed.sidebar = true;
        }
        Changed {
            conversation: self.active.as_deref() == Some(channel_id),
            ..changed
        }
    }

    fn receive(&mut self, message: Message, client_id: Option<String>, viewing: bool) -> Changed {
        let channel_id = message.channel_id.clone();
        let mine = message.user_id == self.me.user_id;
        let active = self.active.as_deref() == Some(&channel_id);
        let client_id = client_id.or_else(|| message.client_id.clone());
        // What they were writing is this.
        let wrote = (channel_id.clone(), message.user_id.clone());
        let mut changed = Changed {
            sidebar: true,
            typing: self.typing.remove(&wrote).is_some() && active,
            unknown_channel: !self.channels.contains_key(&channel_id),
            ..Changed::NOTHING
        };
        if let Some(channel) = self.channels.get_mut(&channel_id) {
            channel.last_message_at = channel.last_message_at.max(Some(message.created_at));
        }
        // A reply lives in its thread. In the conversation it only shows as a count on the
        // first message, which has its own event.
        let parent = message.parent_sk.as_deref();
        if let Some(parent) = parent.or_else(|| parent_sk_of(&message.sk)) {
            changed.thread = self.in_thread(parent).thread;
            if let Some(log) = self.threads.get_mut(parent) {
                log.receive(message, client_id);
            }
            return changed;
        }
        let public = |c: &Channel| c.kind == ChannelType::Public;
        let mention =
            self.channels.get(&channel_id).is_some_and(public) && mentions_me(self, &message.text);
        let system = message.is_system();
        let log = self.conversations.entry(channel_id.clone()).or_default();
        let known = log.receive(message, client_id);
        if mine || (active && viewing) {
            self.unread.remove(&channel_id);
            self.mentions.remove(&channel_id);
        } else if !known && !system {
            if mention {
                *self.mentions.entry(channel_id.clone()).or_default() += 1;
            }
            let unread = self.unread.entry(channel_id).or_default();
            *unread = (*unread + 1).min(MAX_UNREAD);
        }
        changed.conversation = active;
        changed
    }

    fn receive_read(&mut self, channel_id: String, user_id: String, mark: ReadMark) -> Changed {
        let mine = user_id == self.me.user_id;
        let Some(channel) = self.channels.get_mut(&channel_id) else {
            return Changed::NOTHING;
        };
        let sk = mark.sk.clone();
        channel.reads.insert(user_id, mark);
        if !mine {
            // "Seen by…" under this person's last message.
            let last = self
                .conversations
                .get(&channel_id)
                .and_then(|log| log.messages.last());
            let seen = last.is_some_and(|m| m.user_id == self.me.user_id && m.sk <= sk);
            return self.in_conversation(&channel_id, seen);
        }
        self.bell.read_channel(&channel_id);
        // Read on another device: what is left is what came after, as far as we know.
        let left = self.conversations.get(&channel_id).map_or(0, |c| {
            let after =
                |m: &&Message| m.delivery.is_none() && m.sk > sk && m.user_id != self.me.user_id;
            c.messages.iter().rev().take_while(after).count() as u32
        });
        if left == 0 {
            self.mentions.remove(&channel_id);
        }
        let before = self.unread.insert(channel_id, left).unwrap_or(0);
        Changed {
            sidebar: before != left,
            ..Changed::NOTHING
        }
    }

    // --- What stays on the device -----------------------------------------------

    pub fn snapshot(&self) -> Snapshot {
        let keep = |c: &Log| -> Vec<Message> {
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
            // Nor a password somebody was about to send.
            drafts: self
                .drafts
                .iter()
                .filter(|(_, text)| !is_credential(text))
                .map(|(id, text)| (id.clone(), text.clone()))
                .collect(),
            bell: self.bell.clone(),
        }
    }

    pub fn restore(&mut self, snapshot: Snapshot) {
        let by_id = |c: Channel| (c.channel_id.clone(), c);
        self.channels = snapshot.channels.into_iter().map(by_id).collect();
        let by_id = |u: UserProfile| (u.user_id.clone(), u);
        self.users = snapshot.users.into_iter().map(by_id).collect();
        self.pinned = snapshot.pinned;
        self.channel_order = snapshot.channel_order;
        self.drafts = snapshot.drafts;
        self.bell = snapshot.bell;
        for (channel_id, messages) in snapshot.messages {
            self.conversations.entry(channel_id).or_default().messages = messages;
        }
    }
}

impl Log {
    /// A message the server has: in its place, instead of the copy shown while it was sent.
    /// Whether it was already here.
    fn receive(&mut self, message: Message, client_id: Option<String>) -> bool {
        let known = self
            .messages
            .iter()
            .any(|m| m.message_id == message.message_id);
        self.messages
            .retain(|m| m.delivery.is_none() || m.client_id != client_id);
        insert(&mut self.messages, message);
        known
    }

    fn receive_page(&mut self, items: Vec<Message>, next_cursor: Option<String>) {
        let older = self.request.take() == Some(Request::Older);
        // A message confirmed only by this page (its event was lost with the socket).
        let confirmed: HashSet<_> = items.iter().filter_map(|m| m.client_id.clone()).collect();
        self.messages.retain(|m| {
            m.delivery.is_none()
                || !m
                    .client_id
                    .as_ref()
                    .is_some_and(|id| confirmed.contains(id))
        });
        if older {
            self.cursor = next_cursor;
        } else {
            // The newest page is the truth from its first message on: what isn't in it
            // was deleted. What came before stays only if nothing can be missing between.
            let first = items.first().map(|m| m.sk.clone()).unwrap_or_default();
            let joined = self.cursor.is_some()
                && self
                    .messages
                    .iter()
                    .any(|m| m.delivery.is_none() && m.sk >= first);
            self.messages
                .retain(|m| m.delivery.is_some() || (joined && m.sk < first));
            if !joined || !self.messages.iter().any(|m| m.delivery.is_none()) {
                self.cursor = next_cursor;
            }
            self.fresh = true;
        }
        for message in items {
            insert(&mut self.messages, message);
        }
    }
}

/// How well a name answers a query already normalized: 0 is best, `None` not at all.
fn rank(label: &str, email: Option<&str>, query: &str) -> Option<u8> {
    let label = normalize_for_search(label);
    if label.starts_with(query) {
        return Some(0);
    }
    // Every word of the query starts one of the name's: "ana per" finds "Pérez, Ana".
    let words = || label.split(|c: char| !c.is_alphanumeric());
    let starts = |part: &str| words().any(|word| word.starts_with(part));
    if query.split_whitespace().all(starts) {
        return Some(1);
    }
    if label.contains(query) {
        return Some(2);
    }
    let email = email.map(normalize_for_search)?;
    email.starts_with(query).then_some(3)
}

fn now_ms() -> i64 {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    now.map_or(0, |since| since.as_millis() as i64)
}

/// Whether `message` continues `previous`'s group: same person, same day, minutes apart.
pub fn is_grouped(previous: Option<&Message>, message: &Message, same_day: bool) -> bool {
    previous.is_some_and(|p| {
        same_day
            && !p.is_system()
            && !message.is_system()
            && p.user_id == message.user_id
            && message.created_at - p.created_at < GROUP_WINDOW_MS
    })
}

pub(crate) fn local_part(email: &str) -> &str {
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

    fn write(text: &str) -> Draft {
        Draft {
            text: text.into(),
            ..Draft::default()
        }
    }

    fn reply(parent: &str, n: i64, user: &str) -> serde_json::Value {
        let mut reply = message(n, user);
        reply["sk"] = json!(format!("thread#{parent}#{n:013}#x"));
        reply["parentSk"] = json!(parent);
        reply
    }

    #[test]
    fn a_reply_lives_in_its_thread_and_the_channel_only_has_a_count() {
        let mut store = store();
        store.apply(page(1, 2, None), true);
        let parent = store.messages()[1].sk.clone();
        store.viewed();
        store.open_thread(&parent);
        assert!(store.thread().unwrap().loading);
        assert!(matches!(store.load_thread(),
            Some(ClientAction::History { thread: Some(t), cursor: None, .. }) if t.sk == parent));
        let items = [reply(&parent, 3, "ana")];
        store.apply(
            event(
                json!({ "type": "history.page", "channelId": DM, "items": items,
                "thread": { "messageId": "m2", "sk": parent }, "nextCursor": null }),
            ),
            true,
        );

        let mine = Draft {
            in_thread: true,
            ..write("voy")
        };
        let client_id = store.compose(mine, 4).unwrap();
        assert_eq!(store.thread().unwrap().replies.len(), 2);
        assert!(matches!(store.outgoing(&client_id),
            Some(ClientAction::Message { thread: Some(t), .. })
                if t.sk == parent && t.message_id == "m2"));
        let confirmed = json!({ "type": "message.new", "clientId": client_id,
            "message": reply(&parent, 4, ME) });
        assert!(store.apply(event(confirmed), true).thread);
        let theirs = json!({ "type": "message.new", "message": reply(&parent, 5, "ana") });
        let changed = store.apply(event(theirs), false);
        assert!(changed.thread && !changed.conversation);
        store.apply(
            event(
                json!({ "type": "message.thread_updated", "channelId": DM, "sk": parent,
                "replyCount": 3, "replyUserIds": [ME, "ana"] }),
            ),
            true,
        );

        let thread = store.thread().unwrap();
        let replies: Vec<_> = thread.replies.iter().map(|m| &*m.message_id).collect();
        assert_eq!(replies, ["m3", "m4", "m5"]);
        assert_eq!(thread.parent.reply_count, 3);
        assert_eq!(ids(&store), ["m1", "m2"]);
        assert_eq!(store.unread_total(), 0);

        // An edit finds it in the thread.
        let sk = store.thread().unwrap().replies[1].sk.clone();
        assert!(store.edit(&sk, "voy ya").is_some());
        assert_eq!(store.message(&sk).unwrap().text, "voy ya");
        store.close_thread();
        assert!(store.thread().is_none() && store.threads.is_empty());
    }

    #[test]
    fn a_reaction_toggles_and_the_servers_word_is_final() {
        let mut store = store();
        store.apply(page(1, 1, None), true);
        let sk = store.messages()[0].sk.clone();
        let react = |store: &mut Store| match store.toggle_reaction(&sk, "👍") {
            Some(ClientAction::React { op, .. }) => op,
            other => panic!("{other:?}"),
        };
        assert_eq!(react(&mut store), ReactOp::Add);
        assert_eq!(store.messages()[0].reactions["👍"], [ME]);
        assert_eq!(react(&mut store), ReactOp::Remove);
        assert!(store.messages()[0].reactions.is_empty());

        react(&mut store);
        let said = json!({ "type": "message.reaction", "channelId": DM, "sk": sk,
            "messageId": "m1", "reactions": { "🎉": ["ana"] } });
        assert!(store.apply(event(said), true).conversation);
        let reactions = &store.messages()[0].reactions;
        assert_eq!((reactions.len(), &*reactions["🎉"][0]), (1, "ana"));
    }

    #[test]
    fn a_message_with_files_waits_for_them() {
        let mut store = store();
        store.apply(page(1, 1, None), true);
        let file = |key: &str| Attachment {
            key: key.into(),
            name: "plano.pdf".into(),
            size: 10,
            ..Attachment::default()
        };
        let draft = Draft {
            attachments: vec![file("")],
            reply_to: Some(store.messages()[0].sk.clone()),
            ..Draft::default()
        };
        assert_eq!(store.compose(write("  "), 2), None);
        let secret = Draft {
            secret: true,
            ..draft.clone()
        };
        assert_eq!(store.compose(secret, 2), None, "secrets are text only");

        let client_id = store.compose(draft, 2).unwrap();
        assert_eq!(store.messages()[1].attachments[0].name, "plano.pdf");
        assert_eq!(store.outgoing(&client_id), None);
        store.attach(&client_id, vec![file("k1")]);
        let Some(ClientAction::Message {
            attachments,
            reply_to,
            ..
        }) = store.outgoing(&client_id)
        else {
            panic!("not sent")
        };
        assert_eq!(attachments, [file("k1")]);
        assert_eq!(reply_to.unwrap().message_id, "m1");
        store.discard(&client_id);
        assert!(
            store.is_pending(&client_id),
            "only a failed one is thrown away"
        );
        store.fail(&client_id);
        store.discard(&client_id);
        assert_eq!(ids(&store), ["m1"]);
    }

    #[test]
    fn a_dm_is_opened_or_asked_for() {
        let store = store();
        assert_eq!(store.dm_with("ana"), Ok(DM.to_owned()));
        assert!(matches!(store.dm_with("zoe"),
            Err(ClientAction::OpenDm { with_user_id, .. }) if with_user_id == "zoe"));
        assert_eq!(dm_id("b", "a"), dm_id("a", "b"));
    }

    #[test]
    fn a_sent_message_is_shown_once_and_replaced_by_the_servers() {
        let mut store = store();
        store.apply(page(1, 2, None), true);
        let client_id = store.compose(write(" ¿Mañana? "), 5).unwrap();
        assert_eq!(store.messages().last().unwrap().text, "¿Mañana?");
        assert!(store.is_pending(&client_id));
        assert!(!store.retry(&client_id), "it hasn't failed");
        assert!(store.fail(&client_id));
        assert!(store.retry(&client_id));
        assert!(matches!(store.outgoing(&client_id),
            Some(ClientAction::Message { client_id: id, .. }) if id == client_id));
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
        store.compose(write("sin enviar"), 3);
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
