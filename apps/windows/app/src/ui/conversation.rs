//! A list of messages with its header and its composer: the open conversation, or the
//! thread beside it.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::hash::{DefaultHasher, Hash as _, Hasher as _};
use std::rc::Rc;
use std::time::Duration;

use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, EventEmitter, FollowMode, FontWeight,
    InteractiveElement as _, IntoElement, ListAlignment, ListOffset, ListState, ParentElement as _,
    Pixels, Point, Render, SharedString, StatefulInteractiveElement as _, Styled as _,
    Subscription, Task, Window, anchored, canvas, deferred, div, list, px,
};
use gpui_base::{Scrollbar, TextSelection};
use slack_core::links::{self, Video};
use slack_core::model::{Attachment, Channel, ChannelChange, ChannelType, Message, Role, WhatsApp};
use slack_core::store::{Mark, Store, is_grouped};

use super::attachments::Actions;
use super::composer::{ComposerEvent, ComposerView};
use super::details::Tab;
use super::emoji::{EmojiEvent, EmojiPicker};
use super::images::Images;
use super::kit::{self, quiet};
use super::spot::Spot;
use super::{Cover, icon_button, message, sidebar, tip, when};
use crate::apps::notes::Asks;
use crate::apps::vault::SecretCard;
use crate::apps::{AppEvent, Host};
use crate::assets::{Icon, icon};
use crate::chat::{Chat, ChatEvent, now_ms};
use crate::settings::Settings;
use crate::theme::{self, Token, color, tint};
use crate::webapps::{WebApps, WebEvent, Which};

/// Ask for the page before when this few rows are left above.
const OLDER_AHEAD: usize = 12;
/// How long a message that was jumped to stays marked.
const MARKED: Duration = Duration::from_secs(3);
/// Narrower than this, some of the header's buttons go to its menu.
const NARROW: f32 = 660.;
/// Under a video, its name and its buttons.
const BUTTONS: f32 = 34.;
/// How often it looks if a video is drawn, and how many times.
const TRIES: usize = 10;
const DRAWN: Duration = Duration::from_millis(60);
/// Someone who stops writing without sending is forgotten after this.
const TYPING: Duration = Duration::from_secs(6);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Channel,
    Thread,
}

impl Side {
    fn messages(self, store: &Store) -> Vec<&Message> {
        match self {
            Side::Channel => store.messages().iter().collect(),
            Side::Thread => store.thread().map_or_else(Vec::new, |thread| {
                std::iter::once(thread.parent)
                    .chain(thread.replies)
                    .collect()
            }),
        }
    }

    fn message(self, store: &Store, index: usize) -> Option<&Message> {
        match self {
            Side::Channel => store.messages().get(index),
            Side::Thread => {
                let thread = store.thread()?;
                match index.checked_sub(1) {
                    None => Some(thread.parent),
                    Some(reply) => thread.replies.get(reply),
                }
            }
        }
    }
}

pub enum ConversationEvent {
    /// Show this file, whatever it is. A video plays where the message leaves a hole for
    /// it, by this id.
    View {
        file: Attachment,
        id: String,
    },
    /// Call the other person, or join or start the channel's call.
    Call {
        channel_id: String,
        video: bool,
    },
    YouTube {
        id: String,
        video: Video,
    },
    /// A page of the web app, by its path.
    Web(String),
    /// The conversation's files, pins and people.
    Details(Tab),
    Edit(String),
    /// A board for a channel that has none.
    SetUp(String),
    Invite(String),
    /// A meeting with who is in this conversation.
    Schedule(String),
    /// A password of the Vault, for this conversation.
    Vault(String),
    /// Its AI.
    Assistant(String),
    /// Its hours of work.
    Hours(String),
    /// Something of the notes of a call, which this message has.
    Notes(Box<Message>, Asks),
    /// Shows its board beside it, or hides it.
    Board(String),
}

enum Row {
    Day(SharedString),
    /// What came while the person was away starts here.
    New,
    Message {
        index: usize,
        /// Under the previous one's heading.
        grouped: bool,
    },
}

/// What is open over a message, where it was clicked.
struct Menu {
    sk: String,
    at: Point<Pixels>,
    /// The text that was selected.
    selection: String,
    kind: MenuKind,
}

enum MenuKind {
    Actions { deleting: bool },
    Emoji(Entity<EmojiPicker>, #[allow(dead_code)] Subscription),
}

pub struct ConversationView {
    pub(super) chat: Entity<Chat>,
    pub(super) side: Side,
    images: Entity<Images>,
    list: ListState,
    /// What each row shows, as a number: a row is laid out again when its own changes.
    keys: Vec<u64>,
    /// Which row each one is, whatever it shows: how the scroll finds its place again.
    ids: Vec<u64>,
    rows: Vec<Row>,
    composer: Entity<ComposerView>,
    /// Secrets the person asked to see, until they leave the conversation.
    revealed: HashSet<String>,
    menu: Option<Menu>,
    /// Where the header's own menu was opened.
    more: Option<Point<Pixels>>,
    /// The message jumped to.
    marked: Option<(String, Task<()>)>,
    typing: Vec<String>,
    /// Whether the other person of a direct message is connected.
    online: bool,
    /// How many people are in this channel's call.
    in_call: usize,
    /// Plays the videos inside the app. Absent without a server.
    player: Option<(Entity<WebApps>, Subscription)>,
    spot: Spot,
    /// How wide a message's text can be, and how tall the list is.
    room: (f32, f32),
    secrets: HashMap<String, (Entity<SecretCard>, Subscription)>,
    /// There is something beside it: the header keeps only what matters most.
    narrow: bool,
    /// When the card of a meeting will say something else.
    meeting_at: Option<i64>,
    _meeting: Task<()>,
    _reveal: Task<()>,
    _typing: Task<()>,
    _subscriptions: [Subscription; 4],
}

impl EventEmitter<ConversationEvent> for ConversationView {}

impl ConversationView {
    pub fn new(
        chat: Entity<Chat>,
        images: Entity<Images>,
        side: Side,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let composer = cx.new(|cx| ComposerView::new(chat.clone(), side, window, cx));
        let _subscriptions = [
            cx.subscribe_in(&chat, window, |this, _, event, window, cx| {
                this.on_chat(event, window, cx)
            }),
            cx.subscribe(&composer, |this, _, event, cx| {
                let store = &this.chat.read(cx).store;
                let id = store.active().unwrap_or_default().to_owned();
                match event {
                    ComposerEvent::Sent => this.list.scroll_to_end(),
                    ComposerEvent::Schedule => cx.emit(ConversationEvent::Schedule(id)),
                    ComposerEvent::Vault => cx.emit(ConversationEvent::Vault(id)),
                    ComposerEvent::Go(path) => cx.emit(ConversationEvent::Web(path.clone())),
                }
            }),
            // A picture arrived: the space was already kept for it, so nothing moves.
            cx.observe(&images, |_, _, cx| cx.notify()),
            // Something opened over the conversation, or closed: a video makes room for it.
            cx.observe_global::<Cover>(|this, cx| {
                if this.plays_here(cx) {
                    cx.notify();
                }
            }),
        ];
        let list = ListState::new(0, ListAlignment::Bottom, px(400.));
        list.set_follow_mode(FollowMode::Tail);
        let view = cx.weak_entity();
        list.set_scroll_handler(move |event, _, cx| {
            let (start, end) = (event.visible_range.start, event.visible_range.end);
            let (count, at_end) = (event.count, event.is_following_tail);
            let _ = view.update(cx, |this, cx| {
                this.menu = None;
                this.more = None;
                let side = this.side;
                this.chat.update(cx, |chat, cx| match side {
                    Side::Channel => {
                        chat.set_at_end(at_end, cx);
                        if start < OLDER_AHEAD {
                            chat.load_older();
                        }
                    }
                    // A thread is read from its beginning, so its pages are at the end.
                    Side::Thread if end + OLDER_AHEAD > count => chat.load_replies(),
                    Side::Thread => {}
                });
            });
        });
        let mut this = Self {
            chat,
            side,
            images,
            list,
            keys: Vec::new(),
            ids: Vec::new(),
            rows: Vec::new(),
            composer,
            revealed: HashSet::new(),
            menu: None,
            more: None,
            marked: None,
            typing: Vec::new(),
            online: false,
            in_call: 0,
            player: None,
            spot: Spot::default(),
            room: (0., 0.),
            secrets: HashMap::new(),
            narrow: false,
            meeting_at: None,
            _meeting: Task::ready(()),
            _reveal: Task::ready(()),
            _typing: Task::ready(()),
            _subscriptions,
        };
        this.opened(cx);
        this
    }

    pub fn set_in_call(&mut self, people: usize, cx: &mut Context<Self>) {
        if self.in_call != people {
            self.in_call = people;
            cx.notify();
        }
    }

    pub fn set_player(&mut self, player: Entity<WebApps>, cx: &mut Context<Self>) {
        let events = cx.subscribe(&player, |this, _, event, cx| {
            if matches!(event, WebEvent::Playing) {
                this.sync(cx);
                if this.plays_here(cx) {
                    this.reveal_video(cx);
                }
            }
        });
        self.player = Some((player, events));
    }

    /// The video that plays inside the app, if there is one.
    fn playing(&self, cx: &gpui::App) -> Option<String> {
        let (player, _) = self.player.as_ref()?;
        player.read(cx).playing().map(str::to_owned)
    }

    fn plays_here(&self, cx: &gpui::App) -> bool {
        let side = format!("{:?}/", self.side);
        self.playing(cx).is_some_and(|id| id.starts_with(&side))
    }

    /// A video grows when it plays: all of it on screen, once it is known where it ended up.
    fn reveal_video(&mut self, cx: &mut Context<Self>) {
        self.spot.forget();
        self._reveal = cx.spawn(async move |this, cx| {
            for _ in 0..TRIES {
                cx.background_executor().timer(DRAWN).await;
                match this.update(cx, |this, cx| this.bring_video(cx)) {
                    Ok(false) => {}
                    Ok(true) | Err(_) => break,
                }
            }
        });
    }

    /// False: the video isn't drawn yet.
    fn bring_video(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(video) = self.spot.last() else {
            return false;
        };
        let list = self.list.viewport_bounds();
        let below = video.bottom() + px(BUTTONS) - list.bottom();
        let above = video.top() - list.top();
        if below > px(0.) {
            self.list.scroll_by(below);
        } else if above < px(0.) {
            // At its end, the list counts from there and not from what is seen first.
            let at_end = self.list.logical_scroll_top().item_ix >= self.list.item_count();
            let from = if at_end { list.size.height } else { px(0.) };
            self.list.scroll_by(above - from);
        }
        cx.notify();
        true
    }

    /// What the apps work with; `None` without a server.
    fn host(&self, cx: &App) -> Option<Host> {
        let chat = self.chat.read(cx);
        Some(Host {
            chat: self.chat.clone(),
            images: self.images.clone(),
            api: chat.api()?,
            background: chat.background().clone(),
        })
    }

    /// The card of a message's secret: it lives while the conversation is open.
    fn secret_of(
        &mut self,
        message: &Message,
        cx: &mut Context<Self>,
    ) -> Option<Entity<SecretCard>> {
        let secret = message.vault.clone()?;
        if let Some((card, _)) = self.secrets.get(&message.message_id) {
            return Some(card.clone());
        }
        let host = self.host(cx)?;
        let mine = message.user_id == host.me(cx);
        let card = cx.new(|cx| {
            SecretCard::new(
                host,
                secret.secret_id,
                secret.name,
                secret.username,
                secret.website,
                mine,
                cx,
            )
        });
        let events = cx.subscribe(&card, |this, _, event, cx| match event {
            AppEvent::Toast(text) => {
                let text = text.clone();
                this.chat
                    .update(cx, |_, cx| cx.emit(ChatEvent::Toast(text)));
            }
            AppEvent::Go(path) => cx.emit(ConversationEvent::Web(path.clone())),
            _ => {}
        });
        self.secrets
            .insert(message.message_id.clone(), (card.clone(), events));
        Some(card)
    }

    /// Closes the menu that is open. False: none was.
    pub(super) fn dismiss(&mut self, cx: &mut Context<Self>) -> bool {
        let open = self.menu.take().is_some() | self.more.take().is_some();
        if open {
            cx.notify();
        }
        open
    }

    pub(super) fn stop(&mut self, cx: &mut Context<Self>) {
        if self.plays_here(cx)
            && let Some((player, _)) = &self.player
        {
            player.update(cx, |player, cx| player.stop(cx));
        }
    }

    pub(super) fn pop_out(&mut self, cx: &mut Context<Self>) {
        if let Some((player, _)) = &self.player {
            player.update(cx, |player, cx| player.pop_out(cx));
        }
    }

    pub fn composer(&self) -> &Entity<ComposerView> {
        &self.composer
    }

    fn on_chat(&mut self, event: &ChatEvent, _: &mut Window, cx: &mut Context<Self>) {
        match (event, self.side) {
            (ChatEvent::Opened, Side::Channel) | (ChatEvent::ThreadOpened, Side::Thread) => {
                self.opened(cx)
            }
            (ChatEvent::Conversation, Side::Channel) | (ChatEvent::Thread, Side::Thread) => {
                self.sync(cx)
            }
            (ChatEvent::Jump(sk), Side::Channel) => self.jump(sk.clone(), cx),
            (ChatEvent::Typing, Side::Channel) => self.sync_typing(cx),
            (ChatEvent::Sidebar, Side::Channel) => {
                let store = &self.chat.read(cx).store;
                let online = store.active().is_some_and(|id| store.is_online(id));
                if online != self.online {
                    self.online = online;
                    cx.notify();
                }
            }
            (ChatEvent::Extras, _) => self.sync(cx),
            (ChatEvent::Audio, _) => {
                let has_audio = |m: &&Message| {
                    let audio = |a: &Attachment| a.content_type.starts_with("audio/");
                    m.attachments.iter().any(audio)
                };
                let store = &self.chat.read(cx).store;
                if self.side.messages(store).iter().any(has_audio) {
                    cx.notify();
                }
            }
            _ => {}
        }
    }

    fn opened(&mut self, cx: &mut Context<Self>) {
        self.stop(cx);
        self.revealed.clear();
        self.secrets.clear();
        self.menu = None;
        self.marked = None;
        self.typing.clear();
        self.keys.clear();
        self.ids.clear();
        self.rows.clear();
        self.list.reset(0);
        if self.side == Side::Channel {
            self.images.update(cx, |images, cx| images.clear(cx));
        }
        self.sync(cx);
        self.list.scroll_to_end();
    }

    fn jump(&mut self, sk: String, cx: &mut Context<Self>) {
        let store = &self.chat.read(cx).store;
        let messages = self.side.messages(store);
        let Some(target) = messages.iter().position(|m| m.sk == sk) else {
            return;
        };
        let row = self
            .rows
            .iter()
            .position(|row| matches!(row, Row::Message { index, .. } if *index == target));
        if let Some(row) = row {
            // A little above it, for context.
            self.list.scroll_to(ListOffset {
                item_ix: row.saturating_sub(3),
                offset_in_item: px(0.),
            });
        }
        let fades = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(MARKED).await;
            let _ = this.update(cx, |this, cx| {
                this.marked = None;
                cx.notify();
            });
        });
        self.marked = Some((sk, fades));
        cx.notify();
    }

    fn sync_typing(&mut self, cx: &mut Context<Self>) {
        let typing = self.chat.update(cx, |chat, _| chat.store.typing(now_ms()));
        if typing != self.typing {
            self.typing = typing;
            cx.notify();
        }
        if !self.typing.is_empty() {
            self._typing = cx.spawn(async move |this, cx| {
                cx.background_executor().timer(TYPING).await;
                let _ = this.update(cx, |this, cx| this.sync_typing(cx));
            });
        }
    }

    /// Brings the rows up to date, touching only the ones that changed: the rest keep
    /// their measured height, and the scroll stays where the person left it.
    fn sync(&mut self, cx: &mut Context<Self>) {
        let store = &self.chat.read(cx).store;
        let messages = self.side.messages(store);
        let today = when::day_of(now_ms());
        let first_unread = match self.side {
            Side::Channel => store.first_unread(),
            Side::Thread => None,
        };
        let mut rows = Vec::with_capacity(messages.len() + 8);
        let mut keys = Vec::with_capacity(messages.len() + 8);
        let mut ids = Vec::with_capacity(messages.len() + 8);
        let id_of = |what: &str| {
            let mut hasher = DefaultHasher::new();
            what.hash(&mut hasher);
            hasher.finish()
        };
        let mut previous: Option<(&Message, time::Date)> = None;
        let playing = self.playing(cx).unwrap_or_default();
        for (index, message) in messages.iter().enumerate() {
            let day = when::day_of(message.created_at);
            let same_day = previous.is_some_and(|(_, d)| d == day);
            if !same_day {
                let label = when::day_label(day, today);
                let mut hasher = DefaultHasher::new();
                label.hash(&mut hasher);
                let id = hasher.finish();
                keys.push(id);
                ids.push(id);
                rows.push(Row::Day(label.into()));
            }
            let new = first_unread == Some(message.sk.as_str());
            if new {
                keys.push(1);
                ids.push(1);
                rows.push(Row::New);
            }
            let grouped = !new && is_grouped(previous.map(|(m, _)| m), message, same_day);
            let revealed = self.revealed.contains(&message.message_id);
            let author = store.author_of(message);
            let chat = self.chat.read(cx);
            let link = message::preview_link(message);
            let extras = (
                link.is_some_and(|link| chat.preview(&link).is_some()),
                chat.is_transcribing(&message.sk),
                !playing.is_empty()
                    && playing.starts_with(&message::stage_prefix(self.side, &message.message_id)),
            );
            keys.push(message::key(message, &author, grouped, revealed, extras));
            ids.push(id_of(&message.message_id));
            rows.push(Row::Message { index, grouped });
            previous = Some((message, day));
        }

        let same = |(a, b): &(&u64, &u64)| a == b;
        let head = self.keys.iter().zip(&keys).take_while(same).count();
        let tail = self.keys[head..]
            .iter()
            .rev()
            .zip(keys[head..].iter().rev())
            .take_while(same)
            .count();
        let (old, new) = (self.keys.len() - tail, keys.len() - tail);
        if head != old || head != new {
            let top = self.list.logical_scroll_top();
            let reading = self.ids.get(top.item_ix).copied();
            self.list.splice(head..old, new - head);
            // Older messages arrived and others changed at once: the list only sees one
            // stretch of new rows, and would go to where it starts.
            let place = reading.and_then(|id| ids.iter().position(|it| *it == id));
            if let (Some(item_ix), false) = (place, self.list.is_following_tail()) {
                self.list.scroll_to(ListOffset { item_ix, ..top });
            }
        }
        self.ids = ids;
        self.keys = keys;
        self.rows = rows;
        self.wait_for_meetings(cx);
        cx.notify();
    }

    /// A card says that its meeting starts without anything else happening: one timer, to the
    /// first of the loaded ones that has something to say.
    fn wait_for_meetings(&mut self, cx: &mut Context<Self>) {
        let now = now_ms();
        let messages = self.side.messages(&self.chat.read(cx).store);
        let next = messages
            .iter()
            .filter_map(|message| message::turns_at(message, now))
            .min();
        if next == self.meeting_at {
            return;
        }
        self.meeting_at = next;
        self._meeting = match next {
            None => Task::ready(()),
            Some(at) => cx.spawn(async move |this, cx| {
                let wait = Duration::from_millis((at - now).max(0) as u64 + 250);
                cx.background_executor().timer(wait).await;
                let _ = this.update(cx, |this, cx| {
                    this.meeting_at = None;
                    this.wait_for_meetings(cx);
                    // The card may be taller now, with its button.
                    this.list.remeasure();
                    cx.notify();
                });
            }),
        };
    }

    // --- What the message's own buttons do -------------------------------------------------

    pub(super) fn reveal(&mut self, message_id: &str, cx: &mut Context<Self>) {
        if !self.revealed.remove(message_id) {
            self.revealed.insert(message_id.to_owned());
        }
        self.sync(cx);
    }

    pub(super) fn retry(&mut self, client_id: &str, cx: &mut Context<Self>) {
        let in_thread = self.side == Side::Thread;
        self.chat
            .update(cx, |chat, cx| chat.retry(client_id, in_thread, cx));
    }

    pub(super) fn open_menu(
        &mut self,
        sk: String,
        at: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.menu = Some(Menu {
            sk,
            at,
            selection: TextSelection::selected_text(window, cx),
            kind: MenuKind::Actions { deleting: false },
        });
        cx.notify();
    }

    pub(super) fn open_emoji(
        &mut self,
        sk: String,
        at: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let recent = cx.global::<Settings>().recent_emoji.clone();
        let picker = cx.new(|cx| EmojiPicker::new(recent, window, cx));
        let events = cx.subscribe_in(&picker, window, |this, _, event, window, cx| {
            let menu = this.menu.take();
            if let (EmojiEvent::Pick(emoji), Some(menu)) = (event, menu) {
                this.react(&menu.sk, emoji, cx);
            }
            this.composer
                .update(cx, |composer, cx| composer.focus(window, cx));
            cx.notify();
        });
        self.menu = Some(Menu {
            sk,
            at,
            selection: String::new(),
            kind: MenuKind::Emoji(picker, events),
        });
        cx.notify();
    }

    pub(super) fn react(&mut self, sk: &str, emoji: &str, cx: &mut Context<Self>) {
        Settings::used_emoji(cx, emoji);
        self.chat.update(cx, |chat, cx| chat.react(sk, emoji, cx));
    }

    pub(super) fn open_thread(&mut self, sk: &str, cx: &mut Context<Self>) {
        self.chat.update(cx, |chat, cx| chat.open_thread(sk, cx));
    }

    pub(super) fn reply(&mut self, sk: String, window: &mut Window, cx: &mut Context<Self>) {
        self.composer
            .update(cx, |composer, cx| composer.reply(sk, window, cx));
    }

    pub(super) fn jump_back(&mut self, sk: &str, cx: &mut Context<Self>) {
        let channel_id = self.chat.read(cx).store.active().map(str::to_owned);
        if let Some(channel_id) = channel_id {
            self.chat
                .update(cx, |chat, cx| chat.jump_to(&channel_id, sk, None, cx));
        }
    }

    fn file_actions(&self, message_id: &str, cx: &Context<Self>) -> Actions {
        let (side, message_id) = (self.side, message_id.to_owned());
        let on = |act: fn(&mut Chat, &Attachment, &mut Context<Chat>)| {
            let chat = self.chat.clone();
            Rc::new(move |file: &Attachment, _: &mut Window, cx: &mut App| {
                chat.update(cx, |chat, cx| act(chat, file, cx))
            })
        };
        let (view, seek, rate) = (cx.weak_entity(), self.chat.clone(), self.chat.clone());
        Actions {
            view: Rc::new(move |file, _, cx| {
                let file = file.clone();
                let id = message::stage_id(side, &message_id, &file.key);
                let _ = view.update(cx, |_, cx| cx.emit(ConversationEvent::View { file, id }));
            }),
            save: on(|chat, file, cx| chat.save_file(file, cx)),
            toggle_audio: on(Chat::toggle_audio),
            seek_audio: Rc::new(move |file, to, _, cx| {
                seek.update(cx, |chat, cx| chat.seek_audio(file, to, cx))
            }),
            cycle_rate: Rc::new(move |_, cx| rate.update(cx, |chat, cx| chat.cycle_rate(cx))),
            audio: self.chat.read(cx).audio(),
        }
    }

    // --- Drawing -------------------------------------------------------------------------

    fn row(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        match self.rows.get(ix) {
            Some(Row::Day(label)) => rule(label.clone(), theme::BORDER, theme::MUTED),
            Some(Row::New) => rule("New".into(), theme::DANGER, theme::DANGER),
            Some(Row::Message { index, grouped }) => {
                // Cloned out of the store: its parts are drawn with the app's context.
                let store = &self.chat.read(cx).store;
                let Some(message) = self.side.message(store, *index).cloned() else {
                    return div().into_any_element();
                };
                let grouped = *grouped;
                let secret = self.secret_of(&message, cx);
                let preview = message::preview_link(&message).and_then(|link| {
                    let page = self.chat.read(cx).preview(&link).cloned();
                    if page.is_none() {
                        // Asked for now that it is on screen, and only once.
                        let link = link.clone();
                        self.chat.update(cx, |chat, cx| chat.load_preview(link, cx));
                    }
                    Some((link, page?))
                });
                let playing = self.playing(cx);
                let room = self.room;
                let chat = self.chat.read(cx);
                let store = &chat.store;
                let view = message::View {
                    playing,
                    spot: self.spot.clone(),
                    room,
                    preview,
                    transcribing: chat.is_transcribing(&message.sk),
                    reacted: reacted(store, &message),
                    secret,
                    chat: self.chat.clone(),
                    author: store.author_of(&message),
                    quoted: message.reply_to.as_ref().map(|r| store.name_of(&r.user_id)),
                    grouped,
                    revealed: self.revealed.contains(&message.message_id),
                    marked: self
                        .marked
                        .as_ref()
                        .is_some_and(|(sk, _)| *sk == message.sk),
                    me: store.me().user_id.clone(),
                    can_react: store.can_react(&message),
                    side: self.side,
                };
                let actions = self.file_actions(&message.message_id, cx);
                message::render(&message, view, &actions, &self.images, window, cx)
            }
            None => div().into_any_element(),
        }
    }

    fn header(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let store = &self.chat.read(cx).store;
        let id = store.active()?;
        let bar = div()
            .h(px(56.))
            .flex_none()
            .px_4()
            .flex()
            .items_center()
            .gap_3()
            .border_b_1()
            .border_color(color(theme::BORDER));
        let title = |text: String| {
            div()
                .truncate()
                .text_size(px(16.))
                .line_height(px(20.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(color(theme::TEXT))
                .child(text)
        };
        if self.side == Side::Thread {
            return Some(
                bar.child(title("Thread".into()))
                    .child(div().flex_1())
                    .child(
                        icon_button("close-thread", Icon::Close, 17.).on_click(cx.listener(
                            |this, _, _, cx| {
                                this.chat.update(cx, |chat, cx| chat.close_thread(cx));
                            },
                        )),
                    )
                    .into_any_element(),
            );
        }
        let channel = store.channel(id)?;
        let mark = match store.glyph(id) {
            Some(Mark::Channel(kind)) => Some(sidebar::channel_icon(kind, 17.)),
            _ => None,
        };
        let presence = (channel.kind == ChannelType::Dm).then(|| {
            let dot = div().size(px(10.)).rounded_full();
            let (dot, says) = match store.is_online(id) {
                true => (dot.bg(color(theme::ONLINE)), "Online"),
                false => (dot.border_2().border_color(color(theme::MUTED)), "Offline"),
            };
            div()
                .flex_none()
                .flex()
                .items_center()
                .gap(px(6.))
                .text_size(px(12.))
                .text_color(color(theme::MUTED))
                .child(dot)
                .child(says)
        });
        let outside = (!store.outsiders_in(id).is_empty()).then(|| {
            kit::chip("External", theme::WARNING)
                .id("external")
                .cursor_pointer()
                .tooltip(tip(
                    "People from outside MindfulTech are in this channel".into()
                ))
                .on_click(
                    cx.listener(|_, _, _, cx| cx.emit(ConversationEvent::Details(Tab::Members))),
                )
        });
        let topic = channel.topic.clone().filter(|t| !t.is_empty());
        let topic = topic.map(|topic| {
            div()
                .truncate()
                .text_size(px(12.))
                .line_height(px(15.))
                .text_color(color(theme::MUTED))
                .child(topic)
        });
        let pins = channel.pin_count;
        let about = match channel.kind {
            ChannelType::Dm => Tab::Members,
            _ => Tab::About,
        };
        Some(
            bar.children(mark)
                .child(
                    div()
                        .id("about")
                        .min_w_0()
                        .px_1()
                        .rounded_md()
                        .cursor_pointer()
                        .hover(|s| s.bg(color(theme::HOVER)))
                        .child(title(store.label_of(id)))
                        .children(topic)
                        .on_click(cx.listener(move |_, _, _, cx| {
                            cx.emit(ConversationEvent::Details(about))
                        })),
                )
                .children(presence)
                .children(outside)
                .children(self.board_button(channel, cx))
                .child(self.measured(cx))
                .children((!self.narrow).then(|| self.segments(pins, cx)))
                .children((channel.kind != ChannelType::Dm && !self.narrow).then(|| {
                    let id = id.to_owned();
                    icon_button("hours", Icon::Clock, 17.)
                        .size(px(34.))
                        .tooltip(tip("Horas: registra tu trabajo del día".into()))
                        .on_click(cx.listener(move |_, _, _, cx| {
                            cx.emit(ConversationEvent::Hours(id.clone()))
                        }))
                }))
                .children((!self.narrow).then(|| {
                    let id = id.to_owned();
                    icon_button("ask-ai", Icon::Sparkles, 17.)
                        .size(px(34.))
                        .tooltip(tip("Pregúntale a la IA sobre este chat".into()))
                        .on_click(cx.listener(move |_, _, _, cx| {
                            cx.emit(ConversationEvent::Assistant(id.clone()))
                        }))
                }))
                .child(self.call_buttons(id, cx))
                .child(
                    icon_button("more-of-it", Icon::More, 17.)
                        .size(px(34.))
                        .tooltip(tip("More".into()))
                        .on_click(cx.listener(|this, event: &gpui::ClickEvent, _, cx| {
                            this.more = Some(event.position());
                            cx.notify();
                        })),
                )
                .into_any_element(),
        )
    }

    /// The files and the pins, together as in the web.
    fn segments(&self, pins: u32, cx: &Context<Self>) -> AnyElement {
        let segment = |id: &'static str, glyph: Icon, label: &'static str, tab: Tab| {
            div()
                .id(id)
                .h(px(28.))
                .px_2()
                .flex()
                .items_center()
                .gap(px(6.))
                .rounded_md()
                .cursor_pointer()
                .font_weight(FontWeight::MEDIUM)
                .text_color(color(theme::MUTED))
                .hover(|s| s.bg(color(theme::HOVER)).text_color(color(theme::TEXT)))
                .child(icon(glyph, 14.))
                .child(label)
                .on_click(cx.listener(move |_, _, _, cx| cx.emit(ConversationEvent::Details(tab))))
        };
        let count = (pins > 0).then(|| {
            div()
                .min_w(px(20.))
                .px(px(6.))
                .flex()
                .justify_center()
                .rounded_full()
                .bg(crate::theme::tint(theme::PRIMARY, 0.2))
                .text_size(px(11.))
                .line_height(px(18.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(color(theme::ACCENT))
                .child(pins.to_string())
        });
        div()
            .flex_none()
            .p(px(2.))
            .flex()
            .items_center()
            .rounded_lg()
            .border_1()
            .border_color(color(theme::BORDER))
            .child(segment(
                "files",
                Icon::Paperclip,
                "Files & Links",
                Tab::Files,
            ))
            .child(
                div()
                    .mx(px(2.))
                    .w(px(1.))
                    .h(px(18.))
                    .bg(color(theme::BORDER)),
            )
            .child(segment("pins", Icon::Pin, "Pins", Tab::Pins).children(count))
            .into_any_element()
    }

    /// The header's own menu.
    fn more(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let at = self.more?;
        let store = &self.chat.read(cx).store;
        let id = store.active()?.to_owned();
        let options = store.row_options(&id)?;
        let entry = |name: &'static str, glyph: Icon, label: &'static str| {
            div()
                .id(name)
                .h(px(32.))
                .px_2()
                .flex()
                .items_center()
                .gap_2()
                .rounded_md()
                .cursor_pointer()
                .hover(|s| s.bg(color(theme::HOVER)))
                .child(icon(glyph, 15.))
                .child(label)
        };
        type Make = fn(String) -> ConversationEvent;
        let item = |name: &'static str, glyph: Icon, label: &'static str, make: Make| {
            let id = id.clone();
            entry(name, glyph, label).on_click(cx.listener(move |this, _, _, cx| {
                this.more = None;
                cx.emit(make(id.clone()));
                cx.notify();
            }))
        };
        let url = format!("{}/app/{id}", super::SITE);
        let close = cx.listener(|this, _, _, cx| {
            this.more = None;
            cx.notify();
        });
        let content = div()
            .occlude()
            .on_mouse_down_out(close)
            .w(px(240.))
            .p_1()
            .rounded_lg()
            .border_1()
            .border_color(color(theme::BORDER))
            .bg(color(theme::RAISED))
            .shadow_lg()
            .children(
                self.narrow
                    .then(|| {
                        [
                            item("files-too", Icon::Paperclip, "Files & Links", |_| {
                                ConversationEvent::Details(Tab::Files)
                            }),
                            item("pins-too", Icon::Pin, "Pins", |_| {
                                ConversationEvent::Details(Tab::Pins)
                            }),
                            item("hours-too", Icon::Clock, "Horas", ConversationEvent::Hours),
                            item(
                                "ai-too",
                                Icon::Sparkles,
                                "Ask the AI",
                                ConversationEvent::Assistant,
                            ),
                        ]
                    })
                    .into_iter()
                    .flatten(),
            )
            .child(item("members", Icon::Users, "Members", |_| {
                ConversationEvent::Details(Tab::Members)
            }))
            .children(options.invites.then(|| {
                item(
                    "invite",
                    Icon::UserPlus,
                    "Invite people",
                    ConversationEvent::Invite,
                )
            }))
            .children(options.edits.then(|| {
                item(
                    "edit-it",
                    Icon::Pencil,
                    "Edit channel",
                    ConversationEvent::Edit,
                )
            }))
            .children((options.sets_up && !options.edits).then(|| {
                item(
                    "set-up",
                    Icon::Kanban,
                    "Turn on Task Manager",
                    ConversationEvent::SetUp,
                )
            }))
            .child(
                entry("in-browser", Icon::Link, "Open in browser").on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.more = None;
                        super::open_link(&url, cx);
                        cx.notify();
                    },
                )),
            );
        Some(
            deferred(
                anchored()
                    .position(at + gpui::point(px(0.), px(16.)))
                    .snap_to_window_with_margin(px(8.))
                    .child(content),
            )
            .with_priority(2)
            .into_any_element(),
        )
    }

    /// The room between the title and the buttons, which says how wide the header is.
    fn measured(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let view = cx.weak_entity();
        let width = canvas(
            move |bounds, window, cx| {
                // The list is as wide as the header.
                let _ = view.update(cx, |this, cx| {
                    let list = f32::from(this.list.viewport_bounds().size.width);
                    let narrow = list > 0. && list < NARROW;
                    if this.narrow != narrow {
                        this.narrow = narrow;
                        cx.notify();
                    }
                });
                let _ = (bounds, window);
            },
            |_, _, _, _| {},
        );
        div().flex_1().child(width.size_full())
    }

    /// Of a project: its board, beside the conversation.
    fn board_button(&self, channel: &Channel, cx: &Context<Self>) -> Option<AnyElement> {
        board_of(channel, &self.chat.read(cx).store)?;
        let id = channel.channel_id.clone();
        let open = cx.global::<Settings>().boards_open.contains(&id);
        let (says, fill, edge) = match open {
            true => ("Hide the board", 0.3, 1.),
            false => ("Show this project's board beside the chat", 0.15, 0.4),
        };
        Some(
            div()
                .id("board")
                .flex_none()
                .h(px(26.))
                .px(px(10.))
                .flex()
                .items_center()
                .gap_1()
                .rounded_full()
                .border_1()
                .border_color(tint(theme::PRIMARY, edge))
                .bg(tint(theme::PRIMARY, fill))
                .cursor_pointer()
                .text_size(px(12.))
                .font_weight(FontWeight::SEMIBOLD)
                .tooltip(tip(says.into()))
                .child("📊 Board")
                .on_click(
                    cx.listener(move |_, _, _, cx| cx.emit(ConversationEvent::Board(id.clone()))),
                )
                .into_any_element(),
        )
    }

    fn call_buttons(&self, channel_id: &str, cx: &Context<Self>) -> AnyElement {
        let button = |button: gpui::Stateful<gpui::Div>, video: bool| {
            let channel_id = channel_id.to_owned();
            button.on_click(cx.listener(move |_, _, _, cx| {
                cx.emit(ConversationEvent::Call {
                    channel_id: channel_id.clone(),
                    video,
                })
            }))
        };
        let voice = match self.in_call {
            0 => button(icon_button("call", Icon::Phone, 17.), false)
                .size(px(34.))
                .tooltip(tip("Voice call".into())),
            people => button(div().id("call"), false)
                .flex()
                .items_center()
                .gap(px(6.))
                .h(px(30.))
                .px_3()
                .rounded_md()
                .cursor_pointer()
                .font_weight(FontWeight::SEMIBOLD)
                .bg(color(theme::ONLINE))
                .text_color(color(theme::ON_COLOR))
                .child(icon(Icon::Phone, 14.).text_color(color(theme::ON_COLOR)))
                .child(format!("Join the call · {people}")),
        };
        div()
            .flex_none()
            .flex()
            .items_center()
            .gap_1()
            .child(voice)
            .child(
                button(icon_button("video-call", Icon::Video, 18.), true)
                    .size(px(34.))
                    .tooltip(tip("Video call".into())),
            )
            .into_any_element()
    }

    fn below(&self, cx: &Context<Self>) -> Option<AnyElement> {
        if self.side == Side::Thread {
            return None;
        }
        let names = |names: &[String]| match names {
            [] => String::new(),
            [one] => one.clone(),
            [one, two] => format!("{one} and {two}"),
            [one, two, rest @ ..] => format!("{one}, {two} and {} more", rest.len()),
        };
        let text = if !self.typing.is_empty() {
            let verb = if self.typing.len() == 1 { "is" } else { "are" };
            format!("{} {verb} typing…", names(&self.typing))
        } else {
            let seen = self.chat.read(cx).store.seen_by();
            match seen.is_empty() {
                true => String::new(),
                false => format!("Seen by {}", names(&seen)),
            }
        };
        // Always there, so the list doesn't jump when somebody starts writing.
        Some(
            div()
                .h(px(26.))
                .flex_none()
                // Under the messages' text, and with air on both sides.
                .pl(px(64.))
                .pr_4()
                .pt(px(3.))
                .truncate()
                .text_size(px(12.))
                .text_color(color(theme::MUTED))
                .child(text)
                .into_any_element(),
        )
    }

    fn menu(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let menu = self.menu.as_ref()?;
        let content = match &menu.kind {
            MenuKind::Emoji(picker, _) => picker.clone().into_any_element(),
            MenuKind::Actions { deleting } => {
                self.menu_actions(&menu.sk, &menu.selection, *deleting, cx)?
            }
        };
        let close = cx.listener(|this, _, _, cx| {
            this.menu = None;
            cx.notify();
        });
        Some(
            deferred(
                anchored()
                    .position(menu.at)
                    .snap_to_window_with_margin(px(8.))
                    .child(div().occlude().on_mouse_down_out(close).child(content)),
            )
            .with_priority(2)
            .into_any_element(),
        )
    }

    fn menu_actions(
        &self,
        sk: &str,
        selection: &str,
        deleting: bool,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let store = &self.chat.read(cx).store;
        let message = store.message(sk)?;
        type Act = fn(&mut ConversationView, String, &mut Window, &mut Context<ConversationView>);
        let entry = |id: &'static str, label: &'static str, danger: bool| {
            let glyph = match id {
                "reply" => Icon::Reply,
                "thread" => Icon::Message,
                "copy" | "copy-selection" => Icon::Copy,
                "copy-link" => Icon::Link,
                "pin" => Icon::Pin,
                "unpin" => Icon::PinOff,
                "edit" => Icon::Pencil,
                _ => Icon::Trash,
            };
            let tone = |quiet| color(if danger { theme::DANGER } else { quiet });
            div()
                .id(id)
                .h(px(32.))
                .px_2()
                .flex()
                .items_center()
                .gap_2()
                .cursor_pointer()
                .rounded_md()
                .text_color(tone(theme::TEXT))
                .hover(|s| s.bg(color(theme::HOVER)))
                .child(icon(glyph, 15.).text_color(tone(theme::MUTED)))
                .child(label)
        };
        let item = |id: &'static str, label: &'static str, danger: bool, act: Act| {
            let sk = sk.to_owned();
            entry(id, label, danger).on_click(cx.listener(move |this, _, window, cx| {
                this.menu = None;
                act(this, sk.clone(), window, cx);
                cx.notify();
            }))
        };
        let copies = !message.is_secret && message.deleted_at.is_none() && !message.text.is_empty();
        let copy = |id: &'static str, label: &'static str, text: String| {
            entry(id, label, false).on_click(cx.listener(move |this, _, _, cx| {
                this.menu = None;
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(text.clone()));
                cx.notify();
            }))
        };
        let selected = (!selection.trim().is_empty())
            .then(|| copy("copy-selection", "Copy selection", selection.to_owned()));
        let link = copies.then(|| links::first_link(&message.text)).flatten();
        let pins = store.can_pin(message);
        let pinned = message.pinned_at.is_some();
        let edits = store.can_edit(message);
        let deletes = store.can_delete(message);
        let actions = div()
            .min_w(px(200.))
            .p_1()
            .flex()
            .flex_col()
            .rounded_lg()
            .border_1()
            .border_color(color(theme::BORDER))
            .bg(color(theme::RAISED))
            .shadow_lg()
            .text_sm()
            .child(item("reply", "Reply", false, |this, sk, window, cx| {
                this.reply(sk, window, cx)
            }))
            .children((self.side == Side::Channel).then(|| {
                item("thread", "Reply in thread", false, |this, sk, _, cx| {
                    this.open_thread(&sk, cx)
                })
            }))
            .children(selected)
            .children(link.map(|link| copy("copy-link", "Copy link", link)))
            .children(copies.then(|| {
                item("copy", "Copy text", false, |this, sk, _, cx| {
                    let text = this
                        .chat
                        .read(cx)
                        .store
                        .message(&sk)
                        .map(|m| m.text.clone());
                    if let Some(text) = text {
                        cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
                    }
                })
            }))
            .children((pins && !pinned).then(|| {
                item("pin", "Pin", false, |this, sk, _, cx| {
                    this.chat.update(cx, |chat, cx| chat.pin(&sk, true, cx))
                })
            }))
            .children((pins && pinned).then(|| {
                item("unpin", "Unpin", false, |this, sk, _, cx| {
                    this.chat.update(cx, |chat, cx| chat.pin(&sk, false, cx))
                })
            }))
            .children(edits.then(|| {
                item("edit", "Edit", false, |this, sk, window, cx| {
                    this.composer
                        .update(cx, |composer, cx| composer.edit(sk, window, cx))
                })
            }))
            .children((deletes && !deleting).then(|| {
                entry("delete", "Delete…", true).on_click(cx.listener(|this, _, _, cx| {
                    if let Some(menu) = &mut this.menu {
                        menu.kind = MenuKind::Actions { deleting: true };
                    }
                    cx.notify();
                }))
            }))
            .children((deletes && deleting).then(|| {
                item(
                    "delete-yes",
                    "Delete it for everyone",
                    true,
                    |this, sk, _, cx| this.chat.update(cx, |chat, cx| chat.delete(&sk, cx)),
                )
            }));
        Some(actions.into_any_element())
    }
}

/// The board of a project, for the team.
pub fn board_of<'a>(channel: &'a Channel, store: &Store) -> Option<&'a str> {
    let shows = channel.is_project && store.me().role != Role::Guest;
    channel.linked_board_id.as_deref().filter(|_| shows)
}

fn reacted(store: &Store, message: &Message) -> BTreeMap<String, String> {
    let me = &store.me().user_id;
    let says = |(emoji, people): (&String, &Vec<String>)| {
        let names: Vec<String> = people
            .iter()
            .map(|id| match id == me {
                true => "You".to_owned(),
                false => store.name_of(id),
            })
            .collect();
        (emoji.clone(), message::who_reacted(&names, emoji))
    };
    message.reactions.iter().map(says).collect()
}

/// Over the box of a channel with people from outside: they read all that is written in it.
fn read_outside(names: &[String]) -> Option<AnyElement> {
    let (who, are) = match names {
        [] => return None,
        [one] => (one.clone(), "is"),
        [one, two] => (format!("{one} and {two}"), "are"),
        [one, two, rest @ ..] => (format!("{one}, {two} and {} more", rest.len()), "are"),
    };
    Some(
        div()
            .mx_4()
            .mb_1()
            .px_3()
            .py_1()
            .flex()
            .gap_2()
            .rounded_md()
            .bg(tint(theme::WARNING, 0.1))
            .text_size(px(12.))
            .line_height(px(17.))
            .child(
                div()
                    .flex_none()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(color(theme::WARNING))
                    .child("External"),
            )
            .child(
                div()
                    .min_w_0()
                    .text_color(color(theme::MUTED))
                    .child(format!(
                        "{who} {are} outside MindfulTech and can read this channel."
                    )),
            )
            .into_any_element(),
    )
}

/// Over the box of a WhatsApp conversation: where what is written goes, or why nothing can be.
fn on_whatsapp(them: &WhatsApp, now: i64) -> AnyElement {
    let open = them.is_open(now);
    let text = match (open, them.open_until()) {
        (true, end) => format!(
            "Your reply is sent to {} ({}) on WhatsApp, as plain text{}.",
            them.called(),
            them.number(),
            end.map(|end| format!(", until {}", when::weekday_time(end)))
                .unwrap_or_default(),
        ),
        (false, Some(_)) => "More than 24 hours since their last message: WhatsApp only allows an \
                             approved template now. Templates are coming next; until then you can \
                             reply once they write again."
            .into(),
        (false, None) => {
            "They haven't written yet: WhatsApp only allows an approved template now. \
                          Templates are coming next; until then you can reply once they write \
                          again."
                .into()
        }
    };
    let tone = if open { theme::ONLINE } else { theme::WARNING };
    div()
        .mx_4()
        .mb_1()
        .px_3()
        .py_1()
        .flex()
        .gap_2()
        .rounded_md()
        .bg(tint(tone, 0.1))
        .text_size(px(12.))
        .line_height(px(17.))
        .child(
            div()
                .flex_none()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(color(tone))
                .child("WhatsApp"),
        )
        .child(div().min_w_0().text_color(color(theme::MUTED)).child(text))
        .into_any_element()
}

fn rule(label: SharedString, edge: Token, text: Token) -> AnyElement {
    let line = || div().flex_1().h(px(1.)).bg(color(edge));
    div()
        .w_full()
        .px_4()
        .py_2()
        .flex()
        .items_center()
        .gap_3()
        .text_size(px(12.))
        .text_color(color(text))
        .child(line())
        .child(label)
        .child(line())
        .into_any_element()
}

impl Render for ConversationView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Without what goes beside the text: the edges, the picture and the bar.
        let list_size = self.list.viewport_bounds().size;
        self.room = (
            f32::from(list_size.width) - 96.,
            f32::from(list_size.height),
        );
        let store = &self.chat.read(cx).store;
        let loading = match self.side {
            Side::Channel => store.is_loading(),
            Side::Thread => false,
        };
        let note = match (store.active(), loading, self.rows.is_empty()) {
            (None, ..) => Some("Choose a conversation."),
            (_, true, _) => Some("Loading…"),
            (_, false, true) => Some("No messages yet."),
            _ => None,
        };
        let open = store.active().and_then(|id| store.channel(id));
        let archived = open.filter(|c| c.archived).map(|c| c.channel_id.clone());
        let whatsapp = open
            .filter(|c| !c.archived)
            .and_then(|c| c.whatsapp.as_ref());
        let outside = open
            .filter(|c| !c.archived && self.side == Side::Channel)
            .and_then(|c| read_outside(&store.outsiders_in(&c.channel_id)));
        // After a day without a word of theirs, WhatsApp takes no answer.
        let shut = whatsapp.is_some_and(|them| !them.is_open(now_ms()));
        let writable = open.is_some_and(|c| !c.archived) && !shut;
        let messages = match note {
            Some(note) => div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .text_color(color(theme::MUTED))
                .child(note)
                .into_any_element(),
            None => list(self.list.clone(), cx.processor(Self::row))
                .size_full()
                .into_any_element(),
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .children(self.header(cx))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(messages)
                    .children(note.is_none().then(|| Scrollbar::vertical(&self.list))),
            )
            .children(self.below(cx))
            .children(outside)
            .children(whatsapp.map(|them| on_whatsapp(them, now_ms())))
            .children(match writable {
                true => Some(self.composer.clone().into_any_element()),
                false => {
                    archived.map(|id| {
                        div()
                            .p_4()
                            .flex()
                            .items_center()
                            .justify_center()
                            .gap_3()
                            .text_sm()
                            .text_color(color(theme::MUTED))
                            .child(icon(Icon::Archive, 15.))
                            .child("This channel is archived. You can read it, but not post.")
                            .children(store.row_options(&id).is_some_and(|it| it.archives).then(
                                || {
                                    quiet("unarchive", "Unarchive").on_click(cx.listener(
                                        move |this, _, _, cx| {
                                            let change = ChannelChange {
                                                archived: Some(false),
                                                ..Default::default()
                                            };
                                            this.chat.update(cx, |chat, cx| {
                                                chat.change_channel(&id, change, cx)
                                            });
                                        },
                                    ))
                                },
                            ))
                            .into_any_element()
                    })
                }
            })
            .children(self.menu(cx))
            .children(self.more(cx))
            .children(self.plays_here(cx).then(|| {
                let covered = self.menu.is_some() || self.more.is_some() || Cover::any(cx);
                let player = self.player.as_ref().map(|(player, _)| player.downgrade());
                self.spot.settle(covered, move |place, cx| {
                    if let Some(player) = &player {
                        let _ = player.update(cx, |player, _| player.place(Which::Video, place));
                    }
                })
            }))
    }
}
