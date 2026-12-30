//! A conversation's pinned messages, files, links, members and what it is for: the web's
//! `ConversationPanels.tsx`. Read from the server when they are looked at.

use gpui::{
    AnyElement, Context, Entity, EventEmitter, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, ScrollHandle, StatefulInteractiveElement as _, Styled as _,
    StyledImage as _, Subscription, Task, Window, div, img, px, size,
};
use slack_core::api::{Page, Shared, SharedFile, SharedLink};
use slack_core::model::{Attachment, ChannelType, Message, Role};

use super::attachments::is_picture;
use super::images::{Images, Picture};
use super::message::{markdown, size as size_label};
use super::modal::{self, Modal, heading, muted};
use super::{avatar, icon_button, open_link, tip, when};
use crate::assets::{Icon, icon};
use crate::chat::{Chat, ChatEvent, now_ms};
use crate::theme::{self, color, tint};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tab {
    Pins,
    Files,
    Links,
    Members,
    About,
}

pub enum DetailsEvent {
    Jump {
        channel_id: String,
        sk: String,
        parent_sk: Option<String>,
    },
    View(Attachment),
    /// The forms of a channel.
    Edit(String),
    Invite(String),
    Close,
}

/// What was asked for: nothing yet, some of it, or why not.
struct List<T> {
    items: Vec<T>,
    cursor: Option<String>,
    loading: Option<Task<()>>,
    error: Option<String>,
    /// The first page is here.
    ready: bool,
}

impl<T> Default for List<T> {
    fn default() -> Self {
        Self {
            items: Vec::new(),
            cursor: None,
            loading: None,
            error: None,
            ready: false,
        }
    }
}

impl<T> List<T> {
    fn take(&mut self, answer: Result<Page<T>, String>) {
        self.loading = None;
        match answer {
            Ok(page) => {
                self.items.extend(page.items);
                self.cursor = page.cursor;
                self.ready = true;
                self.error = None;
            }
            Err(err) => self.error = Some(err),
        }
    }

    fn wants(&self) -> bool {
        self.loading.is_none() && !self.ready && self.error.is_none()
    }
}

pub struct Details {
    chat: Entity<Chat>,
    images: Entity<Images>,
    channel_id: String,
    tab: Tab,
    pins: List<Message>,
    files: List<SharedFile>,
    links: List<SharedLink>,
    /// Someone about to be taken out: a second click does it.
    removing: Option<String>,
    scroll: ScrollHandle,
    _subscriptions: [Subscription; 2],
}

impl EventEmitter<DetailsEvent> for Details {}

impl Details {
    pub fn new(
        chat: Entity<Chat>,
        images: Entity<Images>,
        channel_id: String,
        tab: Tab,
        cx: &mut Context<Self>,
    ) -> Self {
        let _subscriptions = [
            cx.subscribe(&chat, |this, _, event, cx| match event {
                // Pinned or unpinned, here or by someone else.
                ChatEvent::Conversation => {
                    this.pins = List::default();
                    this.load(cx);
                }
                ChatEvent::Sidebar => cx.notify(),
                _ => {}
            }),
            cx.observe(&images, |_, _, cx| cx.notify()),
        ];
        let mut this = Self {
            chat,
            images,
            channel_id,
            tab,
            pins: List::default(),
            files: List::default(),
            links: List::default(),
            removing: None,
            scroll: ScrollHandle::new(),
            _subscriptions,
        };
        this.load(cx);
        this
    }

    fn show(&mut self, tab: Tab, cx: &mut Context<Self>) {
        self.tab = tab;
        self.removing = None;
        self.scroll = ScrollHandle::new();
        self.load(cx);
        cx.notify();
    }

    /// The first page of what is on screen, if it isn't here.
    fn load(&mut self, cx: &mut Context<Self>) {
        match self.tab {
            Tab::Pins if self.pins.wants() => self.load_pins(cx),
            Tab::Files if self.files.wants() => self.load_files(cx),
            Tab::Links if self.links.wants() => self.load_links(cx),
            _ => {}
        }
    }

    fn load_pins(&mut self, cx: &mut Context<Self>) {
        let id = self.channel_id.clone();
        let answer = self.chat.update(cx, |chat, cx| chat.pins(id, cx));
        self.pins.error = None;
        self.pins.loading = Some(cx.spawn(async move |this, cx| {
            let answer = answer.await.map(|items| Page {
                items,
                cursor: None,
            });
            let _ = this.update(cx, |this, cx| {
                this.pins.take(answer);
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn load_files(&mut self, cx: &mut Context<Self>) {
        let (id, cursor) = (self.channel_id.clone(), self.files.cursor.clone());
        let answer = self.chat.update(cx, |chat, cx| chat.files(id, cursor, cx));
        self.files.error = None;
        self.files.loading = Some(cx.spawn(async move |this, cx| {
            let answer = answer.await;
            let _ = this.update(cx, |this, cx| {
                this.files.take(answer);
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn load_links(&mut self, cx: &mut Context<Self>) {
        let (id, cursor) = (self.channel_id.clone(), self.links.cursor.clone());
        let answer = self.chat.update(cx, |chat, cx| chat.links(id, cursor, cx));
        self.links.error = None;
        self.links.loading = Some(cx.spawn(async move |this, cx| {
            let answer = answer.await;
            let _ = this.update(cx, |this, cx| {
                this.links.take(answer);
                cx.notify();
            });
        }));
        cx.notify();
    }

    // --- Drawing -------------------------------------------------------------------------

    fn jump(&self, ix: usize, sk: &str, parent_sk: Option<&str>, cx: &Context<Self>) -> AnyElement {
        let (sk, parent_sk) = (sk.to_owned(), parent_sk.map(str::to_owned));
        let channel_id = self.channel_id.clone();
        div()
            .id(("jump", ix))
            .flex_none()
            .px_2()
            .py_1()
            .rounded_md()
            .cursor_pointer()
            .text_size(px(12.))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(color(theme::ACCENT))
            .hover(|s| s.bg(tint(theme::PRIMARY, 0.15)))
            .child("Jump to message")
            .on_click(cx.listener(move |_, _, _, cx| {
                cx.emit(DetailsEvent::Jump {
                    channel_id: channel_id.clone(),
                    sk: sk.clone(),
                    parent_sk: parent_sk.clone(),
                })
            }))
            .into_any_element()
    }

    fn pins(&self, cx: &Context<Self>) -> Vec<AnyElement> {
        let store = &self.chat.read(cx).store;
        let rows = self.pins.items.iter().enumerate().map(|(ix, message)| {
            let author = store.author_of(message);
            let mine = message.user_id == store.me().user_id;
            let sk = message.sk.clone();
            let unpin = store.can_pin(message).then(|| {
                icon_button(("unpin", ix), Icon::PinOff, 15.)
                    .tooltip(tip("Unpin".into()))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.chat.update(cx, |chat, cx| chat.pin(&sk, false, cx));
                    }))
            });
            let files = match message.attachments.as_slice() {
                [] => None,
                [one] => Some(one.name.clone()),
                many => Some(format!("{} files", many.len())),
            };
            let by = message
                .pinned_by
                .as_deref()
                .map(|by| format!("Pinned by {}", store.name_of(by)));
            div()
                .py_3()
                .border_b_1()
                .border_color(color(theme::BORDER))
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(avatar(&author, mine, 24.))
                        .child(div().font_weight(FontWeight::SEMIBOLD).child(author))
                        .child(small(since(message.created_at)))
                        .child(div().flex_1())
                        .child(self.jump(ix, &message.sk, message.parent_sk.as_deref(), cx))
                        .children(unpin),
                )
                .children((!message.text.is_empty()).then(|| {
                    div().max_h(px(110.)).overflow_hidden().child(markdown(
                        &format!("pin-{}", message.message_id),
                        &message.text,
                    ))
                }))
                .children(files.map(|files| {
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(icon(Icon::File, 13.))
                        .child(small(files))
                }))
                .children(by.map(small))
                .into_any_element()
        });
        let empty = "Nothing pinned yet. Pin the important messages from their menu and they \
                     show up here for everyone.";
        rows.chain(self.state(&self.pins, empty, |this, cx| this.load_pins(cx), cx))
            .collect()
    }

    fn files(&self, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut rows = Vec::with_capacity(self.files.items.len() + 1);
        for ix in 0..self.files.items.len() {
            let SharedFile { from, attachment } = self.files.items[ix].clone();
            let picture = is_picture(&attachment);
            let shown = picture
                .then(|| self.thumbnail(&attachment, window, cx))
                .flatten();
            let badge = match attachment.content_type.as_str() {
                "application/pdf" => Some("PDF"),
                kind if kind.starts_with("audio/") => Some("AUDIO"),
                kind if kind.starts_with("video/") => Some("VIDEO"),
                _ => None,
            };
            let face = div()
                .flex_none()
                .size(px(40.))
                .rounded_lg()
                .overflow_hidden()
                .flex()
                .items_center()
                .justify_center()
                .bg(tint(theme::SKY, 0.2))
                .text_size(px(10.))
                .font_weight(FontWeight::BOLD);
            let face = match (shown, badge) {
                (Some(shown), _) => face.child(shown),
                (None, Some(badge)) => face.child(badge),
                (None, None) => face.child(icon(Icon::File, 17.)),
            };
            let who = self.chat.read(cx).store.name_of(&from.user_id);
            let about = format!(
                "{} · {who} · {}",
                size_label(attachment.size),
                since(from.created_at)
            );
            let (open, save) = (attachment.clone(), attachment.clone());
            rows.push(
                self.shared(
                    ix,
                    &from,
                    face.into_any_element(),
                    attachment.name.clone(),
                    about,
                    Some(
                        icon_button(("save", ix), Icon::Download, 15.)
                            .tooltip(tip("Save in Downloads".into()))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.chat.update(cx, |chat, cx| chat.save_file(&save, cx));
                            }))
                            .into_any_element(),
                    ),
                    move |_, cx| cx.emit(DetailsEvent::View(open.clone())),
                    cx,
                ),
            );
        }
        let state = self.state(
            &self.files,
            "No files shared here yet.",
            |this, cx| this.load_files(cx),
            cx,
        );
        rows.extend(state);
        rows
    }

    fn thumbnail(
        &self,
        file: &Attachment,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let side = (40. * window.scale_factor()).ceil() as u32;
        let (key, url) = match &file.thumb_key {
            Some(key) => (key, file.thumb_url.as_deref()),
            None => (&file.key, file.url.as_deref()),
        };
        // Its own copy: the conversation may want a larger one of the same file.
        let max = size(side * 3, side * 3);
        let found = self
            .images
            .update(cx, |images, cx| images.get(key, url, max, cx));
        match found {
            Picture::Ready(picture) => Some(
                img(picture)
                    .size_full()
                    .object_fit(gpui::ObjectFit::Cover)
                    .into_any_element(),
            ),
            _ => None,
        }
    }

    fn links(&self, cx: &Context<Self>) -> Vec<AnyElement> {
        let rows = self.links.items.iter().enumerate().map(|(ix, link)| {
            let letter: String = link.domain.chars().take(1).collect();
            let face = div()
                .flex_none()
                .size(px(40.))
                .rounded_lg()
                .flex()
                .items_center()
                .justify_center()
                .bg(tint(theme::PRIMARY, 0.15))
                .text_size(px(16.))
                .font_weight(FontWeight::BOLD)
                .text_color(color(theme::ACCENT))
                .child(letter.to_uppercase());
            let who = self.chat.read(cx).store.name_of(&link.from.user_id);
            let about = format!("{who} · {}", since(link.from.created_at));
            let url = link.url.clone();
            self.shared(
                ix,
                &link.from,
                face.into_any_element(),
                link.url.clone(),
                about,
                None,
                move |_, cx| open_link(&url, cx),
                cx,
            )
        });
        rows.chain(self.state(
            &self.links,
            "No links shared here yet.",
            |this, cx| this.load_links(cx),
            cx,
        ))
        .collect()
    }

    /// A file or a link, and the message it came in.
    #[allow(clippy::too_many_arguments)]
    fn shared(
        &self,
        ix: usize,
        from: &Shared,
        face: AnyElement,
        title: String,
        about: String,
        more: Option<AnyElement>,
        open: impl Fn(&mut Self, &mut Context<Self>) + 'static,
        cx: &Context<Self>,
    ) -> AnyElement {
        div()
            .w_full()
            .pr_1()
            .flex()
            .items_center()
            .gap_1()
            .rounded_lg()
            .hover(|s| s.bg(color(theme::HOVER)))
            .child(
                div()
                    .id(("shared", ix))
                    .flex_1()
                    .min_w_0()
                    .px_2()
                    .py_2()
                    .flex()
                    .items_center()
                    .gap_3()
                    .cursor_pointer()
                    .child(face)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .truncate()
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(title),
                            )
                            .child(small(about).truncate()),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| open(this, cx))),
            )
            .children(more)
            .child(self.jump(ix, &from.message_sk, from.parent_sk.as_deref(), cx))
            .into_any_element()
    }

    /// What goes after a list: that it is loading, empty or failed, or the button for more.
    fn state<T>(
        &self,
        list: &List<T>,
        empty: &'static str,
        load: fn(&mut Self, &mut Context<Self>),
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let button = |label: &'static str| {
            div()
                .id("load")
                .px_2()
                .py_1()
                .rounded_md()
                .cursor_pointer()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(color(theme::ACCENT))
                .hover(|s| s.bg(tint(theme::PRIMARY, 0.15)))
                .child(label)
                .on_click(cx.listener(move |this, _, _, cx| load(this, cx)))
        };
        let row = div().py_2().flex().items_center().gap_2();
        let row = if list.loading.is_some() {
            row.child(muted("Loading…"))
        } else if let Some(error) = &list.error {
            row.child(muted(format!("Couldn't load: {error}")))
                .child(button("Try again"))
        } else if list.items.is_empty() {
            row.child(muted(empty))
        } else if list.cursor.is_some() {
            row.child(button("Show more"))
        } else {
            return None;
        };
        Some(row.into_any_element())
    }

    fn members(&self, cx: &Context<Self>) -> Vec<AnyElement> {
        let store = &self.chat.read(cx).store;
        let me = store.me().user_id.clone();
        let Some(channel) = store.channel(&self.channel_id) else {
            return Vec::new();
        };
        let options = store.row_options(&self.channel_id);
        let removes = options.is_some_and(|options| options.invites);
        let people = store.members(&self.channel_id);
        let count = match people.len() {
            1 => "1 PERSON".to_owned(),
            n => format!("{n} PEOPLE"),
        };
        let invite = removes.then(|| {
            let id = self.channel_id.clone();
            div()
                .id("invite")
                .px_2()
                .py_1()
                .flex()
                .items_center()
                .gap(px(6.))
                .rounded_md()
                .cursor_pointer()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(color(theme::ACCENT))
                .hover(|s| s.bg(tint(theme::PRIMARY, 0.15)))
                .child(icon(Icon::UserPlus, 14.).text_color(color(theme::ACCENT)))
                .child("Invite")
                .on_click(cx.listener(move |_, _, _, cx| cx.emit(DetailsEvent::Invite(id.clone()))))
        });
        let note = (channel.kind == ChannelType::Public)
            .then(|| muted("Public: everyone in MindfulTech can read and write here."));
        let outside = store.outsiders_in(&self.channel_id).len();
        let outside = (outside > 0).then(|| {
            let who = match outside {
                1 => "1 person".to_owned(),
                n => format!("{n} people"),
            };
            muted(format!(
                "{who} from outside MindfulTech can read everything here. They see only this \
                 channel."
            ))
            .text_color(color(theme::WARNING))
        });
        let top = div()
            .pb_2()
            .children(note)
            .children(outside)
            .child(
                div()
                    .pt_1()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(small(count))
                    .children(invite),
            )
            .into_any_element();
        let rows = people.into_iter().enumerate().map(|(ix, person)| {
            let mine = person.user_id == me;
            let guest = person.role == Role::Guest;
            let online = store.is_person_online(&person.user_id);
            let name = match mine {
                true => format!("{} (you)", person.display_name),
                false => person.display_name.clone(),
            };
            let state = match (guest, online) {
                (true, _) => "External",
                (_, true) => "Active",
                _ => "Away",
            };
            let row = div()
                .id(("member", ix))
                .flex_1()
                .min_w_0()
                .px_2()
                .py(px(6.))
                .flex()
                .items_center()
                .gap_3()
                .rounded_lg()
                .child(avatar(&person.display_name, mine, 36.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .truncate()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(name),
                        )
                        .child(small(person.email.clone()).truncate()),
                )
                .child(small(state.into()).text_color(color(match online {
                    true => theme::ONLINE,
                    false => theme::MUTED,
                })));
            let user_id = person.user_id.clone();
            let row = match mine || guest {
                true => row,
                false => row
                    .cursor_pointer()
                    .hover(|s| s.bg(color(theme::HOVER)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.emit(DetailsEvent::Close);
                        let id = user_id.clone();
                        this.chat.update(cx, |chat, cx| chat.open_person(&id, cx));
                    })),
            };
            let removable = removes && !mine && person.user_id != channel.created_by;
            let user_id = person.user_id.clone();
            let sure = self.removing.as_deref() == Some(&person.user_id);
            let remove = removable.then(|| match sure {
                true => div()
                    .id(("remove-yes", ix))
                    .flex_none()
                    .px_3()
                    .py_1()
                    .rounded_md()
                    .cursor_pointer()
                    .bg(color(theme::DANGER))
                    .text_color(color(theme::ON_COLOR))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Remove")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.removing = None;
                        let (channel, user) = (this.channel_id.clone(), user_id.clone());
                        this.chat
                            .update(cx, |chat, _| chat.remove_member(&channel, &user));
                        cx.notify();
                    })),
                false => icon_button(("remove", ix), Icon::UserMinus, 15.)
                    .tooltip(tip("Remove from the channel".into()))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.removing = Some(user_id.clone());
                        cx.notify();
                    })),
            });
            div()
                .w_full()
                .flex()
                .items_center()
                .gap_1()
                .child(row)
                .children(remove)
                .into_any_element()
        });
        std::iter::once(top).chain(rows).collect()
    }

    fn about(&self, cx: &Context<Self>) -> Vec<AnyElement> {
        let store = &self.chat.read(cx).store;
        let Some(channel) = store.channel(&self.channel_id) else {
            return Vec::new();
        };
        let field = |label: &'static str, value: Option<&str>, none: &'static str| {
            let value = value.filter(|value| !value.is_empty());
            div()
                .pb_5()
                .flex()
                .flex_col()
                .gap_1()
                .child(heading(label))
                .child(match value {
                    Some(value) => div().child(value.to_owned()),
                    None => muted(none),
                })
                .into_any_element()
        };
        let created = format!(
            "by {} · {}",
            store.name_of(&channel.created_by),
            since(channel.created_at)
        );
        let edits = store
            .row_options(&self.channel_id)
            .is_some_and(|options| options.edits);
        let id = self.channel_id.clone();
        let edit =
            match edits {
                true => div()
                    .flex()
                    .child(super::button("edit-channel", "Edit channel").on_click(
                        cx.listener(move |_, _, _, cx| cx.emit(DetailsEvent::Edit(id.clone()))),
                    )),
                false => muted("Only the channel's creator or an admin can edit these."),
            };
        vec![
            field("TOPIC", channel.topic.as_deref(), "No topic yet."),
            field(
                "DESCRIPTION",
                channel.description.as_deref(),
                "No description yet.",
            ),
            field("CREATED", Some(&created), ""),
            edit.into_any_element(),
        ]
    }

    fn tabs(&self, cx: &Context<Self>) -> AnyElement {
        let store = &self.chat.read(cx).store;
        let pins = store
            .channel(&self.channel_id)
            .map_or(0, |channel| channel.pin_count);
        let mut tabs = vec![
            (Tab::Files, "Files".to_owned()),
            (Tab::Links, "Links".to_owned()),
            (
                Tab::Pins,
                match pins {
                    0 => "Pins".to_owned(),
                    n => format!("Pins · {n}"),
                },
            ),
            (Tab::Members, "Members".to_owned()),
        ];
        if !store.is_dm(&self.channel_id) {
            tabs.push((Tab::About, "About".to_owned()));
        }
        div()
            .flex_none()
            .px_5()
            .flex()
            .gap_1()
            .border_b_1()
            .border_color(color(theme::BORDER))
            .children(tabs.into_iter().enumerate().map(|(ix, (tab, label))| {
                let current = tab == self.tab;
                div()
                    .id(("tab", ix))
                    .px_3()
                    .py(px(10.))
                    .border_b_2()
                    .border_color(match current {
                        true => color(theme::ACCENT),
                        false => tint(theme::RAISED, 0.),
                    })
                    .cursor_pointer()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(color(if current { theme::TEXT } else { theme::MUTED }))
                    .child(label)
                    .on_click(cx.listener(move |this, _, _, cx| this.show(tab, cx)))
            }))
            .into_any_element()
    }
}

fn since(at: i64) -> String {
    let (day, today) = (when::day_of(at), when::day_of(now_ms()));
    match day == today {
        true => when::time_of(at),
        false => format!("{} · {}", when::day_label(day, today), when::time_of(at)),
    }
}

fn small(text: String) -> gpui::Div {
    div()
        .text_size(px(12.))
        .text_color(color(theme::MUTED))
        .child(text)
}

impl Render for Details {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let rows = match self.tab {
            Tab::Pins => self.pins(cx),
            Tab::Files => self.files(window, cx),
            Tab::Links => self.links(cx),
            Tab::Members => self.members(cx),
            Tab::About => self.about(cx),
        };
        let store = &self.chat.read(cx).store;
        let label = store.label_of(&self.channel_id);
        let view = cx.weak_entity();
        modal::render(
            Modal {
                title: match store.is_dm(&self.channel_id) {
                    true => label,
                    false => format!("#{label}"),
                },
                width: 620.,
                scroll: self.scroll.clone(),
                tabs: Some(self.tabs(cx)),
                body: div().min_h(px(260.)).children(rows).into_any_element(),
                height: None,
                buttons: Vec::new(),
            },
            move |_, cx| {
                let _ = view.update(cx, |_, cx| cx.emit(DetailsEvent::Close));
            },
        )
    }
}
