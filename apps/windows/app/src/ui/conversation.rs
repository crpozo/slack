//! A list of messages with its header and its composer: the open conversation, or the
//! thread beside it.

use std::collections::HashSet;
use std::hash::{DefaultHasher, Hash as _, Hasher as _};
use std::rc::Rc;
use std::time::Duration;

use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, EventEmitter, FollowMode, FontWeight,
    InteractiveElement as _, IntoElement, ListAlignment, ListOffset, ListState, ParentElement as _,
    Pixels, Point, Render, SharedString, StatefulInteractiveElement as _, Styled as _,
    Subscription, Task, Window, anchored, deferred, div, list, px,
};
use gpui_base::Scrollbar;
use gpui_base::input::Escape;
use slack_core::model::{Attachment, ChannelType, Message};
use slack_core::store::{Mark, Store, is_grouped};

use super::attachments::Actions;
use super::composer::{ComposerEvent, ComposerView};
use super::emoji::{EmojiEvent, EmojiPicker};
use super::images::Images;
use super::{icon_button, message, sidebar, tip, when};
use crate::assets::{Icon, icon};
use crate::chat::{Chat, ChatEvent, now_ms};
use crate::settings::Settings;
use crate::theme::{self, Token, color};

/// Ask for the page before when this few rows are left above.
const OLDER_AHEAD: usize = 12;
/// How long a message that was jumped to stays marked.
const MARKED: Duration = Duration::from_secs(3);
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
    /// Open this picture over the window.
    Picture(Attachment),
    /// Call the other person, or join or start the channel's call.
    Call { channel_id: String, video: bool },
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
    rows: Vec<Row>,
    composer: Entity<ComposerView>,
    /// Secrets the person asked to see, until they leave the conversation.
    revealed: HashSet<String>,
    menu: Option<Menu>,
    /// The message jumped to.
    marked: Option<(String, Task<()>)>,
    typing: Vec<String>,
    /// Whether the other person of a direct message is connected.
    online: bool,
    /// How many people are in this channel's call.
    in_call: usize,
    _typing: Task<()>,
    _subscriptions: [Subscription; 3],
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
            cx.subscribe(&composer, |this, _, event, _| match event {
                ComposerEvent::Sent => this.list.scroll_to_end(),
            }),
            // A picture arrived: the space was already kept for it, so nothing moves.
            cx.observe(&images, |_, _, cx| cx.notify()),
        ];
        let list = ListState::new(0, ListAlignment::Bottom, px(400.));
        list.set_follow_mode(FollowMode::Tail);
        let view = cx.weak_entity();
        list.set_scroll_handler(move |event, _, cx| {
            let (start, end) = (event.visible_range.start, event.visible_range.end);
            let (count, at_end) = (event.count, event.is_following_tail);
            let _ = view.update(cx, |this, cx| {
                this.menu = None;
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
            rows: Vec::new(),
            composer,
            revealed: HashSet::new(),
            menu: None,
            marked: None,
            typing: Vec::new(),
            online: false,
            in_call: 0,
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
        self.revealed.clear();
        self.menu = None;
        self.marked = None;
        self.typing.clear();
        self.keys.clear();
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
        let mut previous: Option<(&Message, time::Date)> = None;
        for (index, message) in messages.iter().enumerate() {
            let day = when::day_of(message.created_at);
            let same_day = previous.is_some_and(|(_, d)| d == day);
            if !same_day {
                let label = when::day_label(day, today);
                let mut hasher = DefaultHasher::new();
                label.hash(&mut hasher);
                keys.push(hasher.finish());
                rows.push(Row::Day(label.into()));
            }
            let new = first_unread == Some(message.sk.as_str());
            if new {
                keys.push(1);
                rows.push(Row::New);
            }
            let grouped = !new && is_grouped(previous.map(|(m, _)| m), message, same_day);
            let revealed = self.revealed.contains(&message.message_id);
            let author = store.author_of(message);
            keys.push(message::key(message, &author, grouped, revealed));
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
            self.list.splice(head..old, new - head);
        }
        self.keys = keys;
        self.rows = rows;
        cx.notify();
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

    pub(super) fn open_menu(&mut self, sk: String, at: Point<Pixels>, cx: &mut Context<Self>) {
        self.menu = Some(Menu {
            sk,
            at,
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

    fn file_actions(&self, cx: &Context<Self>) -> Actions {
        let on = |act: fn(&mut Chat, &Attachment, &mut Context<Chat>)| {
            let chat = self.chat.clone();
            Rc::new(move |file: &Attachment, _: &mut Window, cx: &mut App| {
                chat.update(cx, |chat, cx| act(chat, file, cx))
            })
        };
        let (view, seek, rate) = (cx.weak_entity(), self.chat.clone(), self.chat.clone());
        Actions {
            open_image: Rc::new(move |file, _, cx| {
                let file = file.clone();
                let _ = view.update(cx, |_, cx| cx.emit(ConversationEvent::Picture(file)));
            }),
            open_file: on(|chat, file, cx| chat.open_file(file, cx)),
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
                let view = message::View {
                    author: store.author_of(&message),
                    quoted: message.reply_to.as_ref().map(|r| store.name_of(&r.user_id)),
                    grouped: *grouped,
                    revealed: self.revealed.contains(&message.message_id),
                    marked: self
                        .marked
                        .as_ref()
                        .is_some_and(|(sk, _)| *sk == message.sk),
                    me: store.me().user_id.clone(),
                    can_react: store.can_react(&message),
                    side: self.side,
                };
                let actions = self.file_actions(cx);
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
        let topic = channel.topic.clone().filter(|t| !t.is_empty());
        let topic = topic.map(|topic| {
            div()
                .truncate()
                .text_size(px(12.))
                .line_height(px(15.))
                .text_color(color(theme::MUTED))
                .child(topic)
        });
        let url = format!("{}/app/{id}", super::SITE);
        Some(
            bar.children(mark)
                .child(
                    div()
                        .min_w_0()
                        .child(title(store.label_of(id)))
                        .children(topic),
                )
                .children(presence)
                .child(div().flex_1())
                .child(self.call_buttons(id, cx))
                .child(
                    icon_button("open-in-browser", Icon::Link, 17.)
                        .size(px(34.))
                        .tooltip(tip("Open in browser: files, pins and settings".into()))
                        .on_click(move |_, _, cx| super::open_link(&url, cx)),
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
                .h(px(18.))
                .flex_none()
                .px_4()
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
            MenuKind::Actions { deleting } => self.menu_actions(&menu.sk, *deleting, cx)?,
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

    fn menu_actions(&self, sk: &str, deleting: bool, cx: &Context<Self>) -> Option<AnyElement> {
        let store = &self.chat.read(cx).store;
        let message = store.message(sk)?;
        type Act = fn(&mut ConversationView, String, &mut Window, &mut Context<ConversationView>);
        let entry = |id: &'static str, label: &'static str, danger: bool| {
            let glyph = match id {
                "reply" => Icon::Reply,
                "thread" => Icon::Message,
                "copy" => Icon::Copy,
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
        let writable = open.is_some_and(|c| !c.archived);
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
            .capture_action(cx.listener(|this, _: &Escape, _, cx| {
                if this.menu.take().is_some() {
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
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
            .children(match writable {
                true => Some(self.composer.clone().into_any_element()),
                false => open.map(|_| {
                    div()
                        .p_4()
                        .text_sm()
                        .text_color(color(theme::MUTED))
                        .child("This channel is archived: you can read it, not write in it.")
                        .into_any_element()
                }),
            })
            .children(self.menu(cx))
    }
}
