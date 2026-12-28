//! The open conversation: its header, its messages and the composer.

use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash as _, Hasher as _};

use gpui::{
    AnyElement, AppContext as _, Context, Entity, FollowMode, FontWeight, InteractiveElement as _,
    IntoElement, ListAlignment, ListState, ParentElement as _, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, list, px,
};
use gpui_base::Scrollbar;
use gpui_base::input::{InputEvent, Textarea, TextareaState};
use slack_core::model::{ChannelType, Message, text_too_long};
use slack_core::store::is_grouped;

use super::message;
use super::when;
use crate::chat::{Chat, ChatEvent, now_ms};
use crate::theme::{self, color};

/// Ask for the page before when this few rows are left above.
const OLDER_AHEAD: usize = 12;

pub(super) enum Row {
    Day(SharedString),
    Message {
        index: usize,
        /// Under the previous one's heading.
        grouped: bool,
    },
}

pub struct ConversationView {
    chat: Entity<Chat>,
    list: ListState,
    /// What each row shows, as a number: a row is laid out again when its own changes.
    keys: Vec<u64>,
    rows: Vec<Row>,
    composer: Entity<TextareaState>,
    /// What was being written in each conversation.
    drafts: HashMap<String, SharedString>,
    /// Whose draft the composer holds.
    drafting: Option<String>,
    too_long: bool,
    /// Secrets the person asked to see, until they leave the conversation.
    revealed: HashSet<String>,
    _subscriptions: [Subscription; 2],
}

impl ConversationView {
    pub fn new(chat: Entity<Chat>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let composer = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(1, 10)
                .submit_on_enter(true)
        });
        let _subscriptions = [
            cx.subscribe_in(&chat, window, |this, _, event, window, cx| match event {
                ChatEvent::Opened => this.opened(window, cx),
                ChatEvent::Conversation => this.sync(cx),
                _ => {}
            }),
            cx.subscribe_in(
                &composer,
                window,
                |this, composer, event, window, cx| match event {
                    InputEvent::PressEnter { shift: false, .. } => this.submit(window, cx),
                    InputEvent::Change => {
                        let too_long = text_too_long(&composer.read(cx).value());
                        if too_long != this.too_long {
                            this.too_long = too_long;
                            cx.notify();
                        }
                    }
                    _ => {}
                },
            ),
        ];
        let list = ListState::new(0, ListAlignment::Bottom, px(400.));
        list.set_follow_mode(FollowMode::Tail);
        let view = cx.weak_entity();
        list.set_scroll_handler(move |event, _, cx| {
            let (start, at_end) = (event.visible_range.start, event.is_following_tail);
            let _ = view.update(cx, |this, cx| {
                this.chat.update(cx, |chat, cx| {
                    chat.set_at_end(at_end, cx);
                    if start < OLDER_AHEAD {
                        chat.load_older();
                    }
                });
            });
        });
        let mut this = Self {
            chat,
            list,
            keys: Vec::new(),
            rows: Vec::new(),
            composer,
            drafts: HashMap::new(),
            drafting: None,
            too_long: false,
            revealed: HashSet::new(),
            _subscriptions,
        };
        this.opened(window, cx);
        this
    }

    fn opened(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.revealed.clear();
        let (active, placeholder) = {
            let store = &self.chat.read(cx).store;
            let active = store.active().map(str::to_owned);
            let label = active.as_ref().map(|id| store.label_of(id));
            (active, format!("Message {}", label.unwrap_or_default()))
        };
        let next = active.as_ref().and_then(|id| self.drafts.remove(id));
        let left = self.composer.update(cx, |composer, cx| {
            let left = composer.value();
            composer.set_value(next.unwrap_or_default(), window, cx);
            composer.set_placeholder(placeholder, window, cx);
            composer.focus(window, cx);
            left
        });
        if let Some(previous) = std::mem::replace(&mut self.drafting, active)
            && !left.trim().is_empty()
        {
            self.drafts.insert(previous, left);
        }
        self.keys.clear();
        self.rows.clear();
        self.list.reset(0);
        self.sync(cx);
        self.list.scroll_to_end();
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.composer.read(cx).value();
        let sent = self.chat.update(cx, |chat, cx| chat.compose(&text, cx));
        if sent {
            self.composer
                .update(cx, |composer, cx| composer.set_value("", window, cx));
            self.list.scroll_to_end();
        }
    }

    /// Brings the rows up to date, touching only the ones that changed: the rest keep
    /// their measured height, and the scroll stays where the person left it.
    fn sync(&mut self, cx: &mut Context<Self>) {
        let store = &self.chat.read(cx).store;
        let messages = store.messages();
        let today = when::day_of(now_ms());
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
            let grouped = is_grouped(previous.map(|(m, _)| m), message, same_day);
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

    fn row(&mut self, ix: usize, _: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        match self.rows.get(ix) {
            Some(Row::Day(label)) => day(label.clone()),
            Some(Row::Message { index, grouped }) => {
                let store = &self.chat.read(cx).store;
                let Some(message) = store.messages().get(*index) else {
                    return div().into_any_element();
                };
                let view = message::View {
                    author: store.author_of(message),
                    quoted: message.reply_to.as_ref().map(|r| store.name_of(&r.user_id)),
                    grouped: *grouped,
                    revealed: self.revealed.contains(&message.message_id),
                };
                let id = message.message_id.clone();
                let client_id = message.client_id.clone();
                message::render(
                    message,
                    view,
                    cx.listener(move |this, _, _, cx| {
                        if !this.revealed.remove(&id) {
                            this.revealed.insert(id.clone());
                        }
                        this.sync(cx);
                    }),
                    cx.listener(move |this, _, _, cx| {
                        if let Some(id) = &client_id {
                            this.chat.update(cx, |chat, cx| chat.retry(id, cx));
                        }
                    }),
                )
            }
            None => div().into_any_element(),
        }
    }

    fn header(&self, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        let store = &self.chat.read(cx).store;
        let id = store.active()?;
        let channel = store.channel(id)?;
        let label = match channel.kind {
            ChannelType::Dm => store.label_of(id),
            _ => format!("# {}", store.label_of(id)),
        };
        let topic = channel.topic.clone().filter(|t| !t.is_empty());
        let url = format!("{}/app/{id}", super::SITE);
        Some(
            div()
                .h(px(52.))
                .flex_none()
                .px_5()
                .flex()
                .items_center()
                .gap_3()
                .border_b_1()
                .border_color(color(theme::BORDER))
                .child(
                    div()
                        .flex_none()
                        .font_weight(FontWeight::BOLD)
                        .text_color(color(theme::STRONG))
                        .child(label),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_sm()
                        .text_color(color(theme::MUTED))
                        .children(topic),
                )
                .child(
                    div()
                        .id("open-in-browser")
                        .flex_none()
                        .text_sm()
                        .cursor_pointer()
                        .text_color(color(theme::MUTED))
                        .hover(|s| s.text_color(color(theme::STRONG)))
                        .child("Open in browser")
                        .on_click(move |_, _, cx| super::open_link(&url, cx)),
                ),
        )
    }
}

fn day(label: SharedString) -> AnyElement {
    let line = || div().flex_1().h(px(1.)).bg(color(theme::BORDER));
    div()
        .w_full()
        .px_5()
        .py_2()
        .flex()
        .items_center()
        .gap_3()
        .text_size(px(12.))
        .text_color(color(theme::MUTED))
        .child(line())
        .child(label)
        .child(line())
        .into_any_element()
}

impl Render for ConversationView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let store = &self.chat.read(cx).store;
        let note = match (store.active(), store.is_loading(), self.rows.is_empty()) {
            (None, ..) => Some("Choose a conversation."),
            (_, true, _) => Some("Loading…"),
            (_, false, true) => Some("No messages yet."),
            _ => None,
        };
        let archived = store
            .active()
            .and_then(|id| store.channel(id))
            .is_some_and(|c| c.archived);
        let composer = self.composer.clone();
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
            .children((store_open(&self.drafting) && !archived).then(|| {
                div()
                    .flex_none()
                    .px_5()
                    .pb_4()
                    .pt_1()
                    .child(
                        div()
                            .id("composer")
                            .px_3()
                            .py_2()
                            .rounded_lg()
                            .border_1()
                            .border_color(color(if self.too_long {
                                theme::DANGER
                            } else {
                                theme::BORDER
                            }))
                            .bg(color(theme::RAISED))
                            .on_click(move |_, window, cx| {
                                composer.update(cx, |state, cx| state.focus(window, cx));
                            })
                            .child(Textarea::new(&self.composer)),
                    )
                    .children(self.too_long.then(|| {
                        div()
                            .text_sm()
                            .text_color(color(theme::DANGER))
                            .child("This message is too long to send.")
                    }))
            }))
    }
}

fn store_open(drafting: &Option<String>) -> bool {
    drafting.is_some()
}
