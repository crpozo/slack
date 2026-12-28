//! Creating, editing, archiving and deleting a channel, and inviting people to it: the web's
//! `ChannelModals.tsx`.

use gpui::{
    AnyElement, AppContext as _, Context, Entity, EventEmitter, FontWeight,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, ScrollHandle,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, px,
};
use gpui_base::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use slack_core::model::{Channel, ChannelChange, GENERAL_CHANNEL_ID, Role};
use slack_core::store::Person;

use super::modal::{self, Modal, muted, quiet_button};
use super::{avatar, button};
use crate::assets::{Icon, icon};
use crate::chat::{Chat, ChatEvent};
use crate::theme::{self, color, tint};

const MAX_NAME: usize = 40;
const MAX_TOPIC: usize = 120;
const MAX_DESCRIPTION: usize = 500;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Form {
    Create,
    Edit(String),
    Invite(String),
    Archive(String),
    Delete(String),
}

pub enum FormEvent {
    Close,
    /// Done, and what to say of it.
    Done(Option<String>),
}

pub struct ChannelForm {
    chat: Entity<Chat>,
    form: Form,
    name: Entity<InputState>,
    topic: Entity<InputState>,
    description: Entity<TextareaState>,
    private: bool,
    project: bool,
    /// Whom to invite.
    chosen: Vec<String>,
    busy: bool,
    error: Option<String>,
    scroll: ScrollHandle,
    _subscriptions: [Subscription; 2],
}

impl EventEmitter<FormEvent> for ChannelForm {}

impl ChannelForm {
    pub fn new(
        chat: Entity<Chat>,
        form: Form,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let channel = match &form {
            Form::Edit(id) => chat.read(cx).store.channel(id).cloned(),
            _ => None,
        };
        let value =
            |of: fn(&Channel) -> Option<String>| channel.as_ref().and_then(of).unwrap_or_default();
        let (name, topic, description) = (
            value(|c| Some(c.name.clone())),
            value(|c| c.topic.clone()),
            value(|c| c.description.clone()),
        );
        let name = cx.new(|cx| {
            let mut input = InputState::new(window, cx).placeholder("e.g. Web Design");
            input.set_value(name, window, cx);
            input
        });
        let topic = cx.new(|cx| {
            let mut input =
                InputState::new(window, cx).placeholder("What's happening here right now");
            input.set_value(topic, window, cx);
            input
        });
        let description = cx.new(|cx| {
            let mut input = TextareaState::new(window, cx).auto_grow(3, 8);
            input.set_placeholder("What this channel is for", window, cx);
            input.set_value(description, window, cx);
            input
        });
        if matches!(form, Form::Create | Form::Edit(_)) {
            name.update(cx, |input, cx| input.focus(window, cx));
        }
        let _subscriptions = [
            cx.subscribe(&chat, |this, _, event, cx| {
                let ChatEvent::ChannelMade(made) = event else {
                    return;
                };
                match made {
                    Ok(_) => cx.emit(FormEvent::Done(None)),
                    Err(why) => {
                        this.busy = false;
                        this.error = Some(why.clone());
                        cx.notify();
                    }
                }
            }),
            cx.subscribe(&name, |this, _, event, cx| match event {
                InputEvent::PressEnter { .. } => this.submit(cx),
                InputEvent::Change => {
                    this.error = None;
                    cx.notify();
                }
                _ => {}
            }),
        ];
        Self {
            project: channel.as_ref().is_some_and(|c| c.is_project),
            chat,
            form,
            name,
            topic,
            description,
            private: true,
            chosen: Vec::new(),
            busy: false,
            error: None,
            scroll: ScrollHandle::new(),
            _subscriptions,
        }
    }

    fn channel<'a>(&self, cx: &'a Context<Self>) -> Option<&'a Channel> {
        match &self.form {
            Form::Create => None,
            Form::Edit(id) | Form::Invite(id) | Form::Archive(id) | Form::Delete(id) => {
                self.chat.read(cx).store.channel(id)
            }
        }
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        match self.form.clone() {
            Form::Create => self.create(cx),
            Form::Edit(id) => self.save(&id, cx),
            Form::Invite(id) => {
                let people = std::mem::take(&mut self.chosen);
                self.chat.update(cx, |chat, _| chat.invite(&id, people));
                cx.emit(FormEvent::Done(None));
            }
            Form::Archive(id) => {
                let archived = !self.channel(cx).is_some_and(|c| c.archived);
                let label = self.chat.read(cx).store.label_of(&id);
                let change = ChannelChange {
                    archived: Some(archived),
                    ..Default::default()
                };
                self.chat
                    .update(cx, |chat, cx| chat.change_channel(&id, change, cx));
                cx.emit(FormEvent::Done(archived.then(|| {
                    format!("#{label} archived. It's under Archived in the sidebar.")
                })));
            }
            Form::Delete(id) => {
                self.chat.update(cx, |chat, _| chat.delete_channel(&id));
                cx.emit(FormEvent::Done(None));
            }
        }
    }

    fn named(&mut self, cx: &mut Context<Self>) -> Option<String> {
        let name = self.name.read(cx).value().trim().to_owned();
        let fits = name.chars().count() <= MAX_NAME && name.chars().any(char::is_alphanumeric);
        if !fits {
            self.error = Some(format!(
                "Use up to {MAX_NAME} characters, including a letter or number."
            ));
            cx.notify();
        }
        fits.then_some(name)
    }

    fn create(&mut self, cx: &mut Context<Self>) {
        let Some(name) = self.named(cx) else { return };
        let people = match self.private {
            true => self.chosen.clone(),
            false => Vec::new(),
        };
        self.busy = true;
        self.error = None;
        let (private, project) = (self.private, self.project);
        self.chat.update(cx, |chat, _| {
            chat.create_channel(name, private, project, people)
        });
        cx.notify();
    }

    fn save(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(name) = self.named(cx) else { return };
        let topic = self.topic.read(cx).value().trim().to_owned();
        let description = self.description.read(cx).value().trim().to_owned();
        let too_long =
            topic.chars().count() > MAX_TOPIC || description.chars().count() > MAX_DESCRIPTION;
        if too_long {
            self.error = Some(format!(
                "Up to {MAX_TOPIC} characters for the topic and {MAX_DESCRIPTION} for the \
                 description."
            ));
            return cx.notify();
        }
        let Some(channel) = self.channel(cx) else {
            return cx.emit(FormEvent::Close);
        };
        let was = |value: &Option<String>| value.clone().unwrap_or_default();
        let change = ChannelChange {
            name: (name != channel.name && id != GENERAL_CHANNEL_ID).then_some(name),
            topic: (topic != was(&channel.topic)).then_some(topic),
            description: (description != was(&channel.description)).then_some(description),
            is_project: (self.project != channel.is_project).then_some(self.project),
            ..Default::default()
        };
        if change != ChannelChange::default() {
            self.chat
                .update(cx, |chat, cx| chat.change_channel(id, change, cx));
        }
        cx.emit(FormEvent::Done(None));
    }

    // --- Drawing -------------------------------------------------------------------------

    fn field(label: &'static str, input: AnyElement, note: &'static str) -> AnyElement {
        div()
            .pb_4()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(div().font_weight(FontWeight::MEDIUM).child(label))
            .child(
                div()
                    .px_3()
                    .py_2()
                    .rounded_md()
                    .border_1()
                    .border_color(color(theme::BORDER))
                    .bg(color(theme::BACKGROUND))
                    .child(input),
            )
            .children((!note.is_empty()).then(|| muted(note).text_size(px(12.))))
            .into_any_element()
    }

    fn visibility(&self, cx: &Context<Self>) -> AnyElement {
        let option = |id: &'static str, private: bool, glyph: Icon, hint: &'static str| {
            let current = self.private == private;
            let option = div()
                .id(id)
                .flex_1()
                .p_3()
                .rounded_lg()
                .border_1()
                .cursor_pointer()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(icon(glyph, 14.).text_color(color(theme::TEXT)))
                        .child(if private { "Private" } else { "Public" }),
                )
                .child(muted(hint).text_size(px(12.)))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.private = private;
                    cx.notify();
                }));
            match current {
                true => option
                    .border_color(color(theme::ACCENT))
                    .bg(tint(theme::PRIMARY, 0.15)),
                false => option
                    .border_color(color(theme::BORDER))
                    .hover(|s| s.bg(color(theme::HOVER))),
            }
        };
        div()
            .pb_4()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(div().font_weight(FontWeight::MEDIUM).child("Visibility"))
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(option(
                        "private",
                        true,
                        Icon::Lock,
                        "Only people you invite",
                    ))
                    .child(option(
                        "public",
                        false,
                        Icon::Globe,
                        "Visible to the whole team",
                    )),
            )
            .into_any_element()
    }

    /// Everyone who can be added: not who is already in it.
    fn people(&self, cx: &Context<Self>) -> AnyElement {
        let store = &self.chat.read(cx).store;
        let inside = self.channel(cx).map(|c| c.members.clone());
        let inside = inside.unwrap_or_default();
        let people: Vec<Person> = store
            .people()
            .into_iter()
            .filter(|person| !inside.contains(&person.user_id))
            .collect();
        let none = people.is_empty();
        let rows = people.into_iter().enumerate().map(|(ix, person)| {
            let chosen = self.chosen.contains(&person.user_id);
            let user_id = person.user_id;
            div()
                .id(("person", ix))
                .px_2()
                .py(px(6.))
                .flex()
                .items_center()
                .gap_3()
                .rounded_md()
                .cursor_pointer()
                .hover(|s| s.bg(color(theme::HOVER)))
                .child(avatar(&person.name, false, 28.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(div().truncate().child(person.name))
                        .child(muted(person.email).text_size(px(12.)).truncate()),
                )
                .child(check(chosen))
                .on_click(cx.listener(move |this, _, _, cx| {
                    match this.chosen.iter().position(|id| *id == user_id) {
                        Some(at) => drop(this.chosen.remove(at)),
                        None => this.chosen.push(user_id.clone()),
                    }
                    cx.notify();
                }))
        });
        div()
            .pb_4()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(
                div()
                    .flex()
                    .gap_1()
                    .child(div().font_weight(FontWeight::MEDIUM).child("Invite people"))
                    .child(muted(format!("({} selected)", self.chosen.len()))),
            )
            .children(rows)
            .children(none.then(|| muted("Everyone is already here.")))
            .into_any_element()
    }

    fn project(&self, cx: &Context<Self>) -> AnyElement {
        div()
            .id("project")
            .p_3()
            .flex()
            .items_center()
            .gap_3()
            .rounded_lg()
            .border_1()
            .border_color(color(theme::BORDER))
            .cursor_pointer()
            .hover(|s| s.bg(color(theme::HOVER)))
            .child(icon(Icon::Kanban, 16.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .font_weight(FontWeight::MEDIUM)
                            .child("This channel is a project"),
                    )
                    .child(
                        muted("It gets a board of its own, and the channel's members join it.")
                            .text_size(px(12.)),
                    ),
            )
            .child(check(self.project))
            .on_click(cx.listener(|this, _, _, cx| {
                this.project = !this.project;
                cx.notify();
            }))
            .into_any_element()
    }
}

fn check(on: bool) -> gpui::Div {
    let check = div()
        .flex_none()
        .size(px(18.))
        .rounded(px(5.))
        .border_1()
        .flex()
        .items_center()
        .justify_center();
    match on {
        true => check
            .border_color(color(theme::PRIMARY))
            .bg(color(theme::PRIMARY))
            .child(icon(Icon::Check, 13.).text_color(color(theme::ON_ACCENT))),
        false => check.border_color(color(theme::MUTED)),
    }
}

impl Render for ChannelForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let label = self
            .channel(cx)
            .map(|c| self.chat.read(cx).store.label_of(&c.channel_id));
        let label = label.unwrap_or_default();
        let archived = self.channel(cx).is_some_and(|c| c.archived);
        let line = |text: String| div().pb_2().child(text).into_any_element();
        let (title, yes, danger, body): (String, &'static str, bool, Vec<AnyElement>) =
            match &self.form {
                Form::Create => {
                    let name = Input::new(&self.name).into_any_element();
                    let mut body = vec![Self::field("Name", name, ""), self.visibility(cx)];
                    if self.private {
                        body.push(self.people(cx));
                    }
                    body.push(self.project(cx));
                    let yes = if self.busy { "Creating…" } else { "Create" };
                    ("Create channel".into(), yes, false, body)
                }
                Form::Edit(id) => {
                    let mut body = Vec::new();
                    if id != GENERAL_CHANNEL_ID {
                        body.push(Self::field(
                            "Name",
                            Input::new(&self.name).into_any_element(),
                            "Links and messages stay as they are when you rename it.",
                        ));
                    }
                    body.push(Self::field(
                        "Topic",
                        Input::new(&self.topic).into_any_element(),
                        "Shown under the name in the header.",
                    ));
                    body.push(Self::field(
                        "Description",
                        Textarea::new(&self.description).into_any_element(),
                        "",
                    ));
                    if self.chat.read(cx).store.me().role != Role::Guest {
                        body.push(self.project(cx));
                    }
                    (format!("Edit #{label}"), "Save", false, body)
                }
                Form::Invite(_) => (
                    format!("Invite to #{label}"),
                    "Invite",
                    false,
                    vec![self.people(cx)],
                ),
                Form::Archive(_) if archived => (
                    "Restore channel".into(),
                    "Restore",
                    false,
                    vec![line(format!(
                        "Restore #{label}? Everyone can write in it again."
                    ))],
                ),
                Form::Archive(_) => (
                    "Archive channel".into(),
                    "Archive",
                    false,
                    vec![
                        line(format!(
                            "Archive #{label}? It becomes read-only for everyone and moves under \
                             Archived in the sidebar."
                        )),
                        muted("Nothing is deleted: its creator or an admin can restore it later.")
                            .into_any_element(),
                    ],
                ),
                Form::Delete(id) => {
                    let dm = self.chat.read(cx).store.is_dm(id);
                    let (title, text) = match dm {
                        true => (
                            "Delete conversation",
                            format!(
                                "Delete your conversation with {label}? All of its messages will \
                                 be removed for both of you."
                            ),
                        ),
                        false => (
                            "Delete channel",
                            format!(
                                "Delete #{label}? All of its messages will be removed and it will \
                                 disappear for every member."
                            ),
                        ),
                    };
                    let note = muted("This can't be undone.").into_any_element();
                    (title.into(), "Delete", true, vec![line(text), note])
                }
            };
        let error = self.error.clone().map(|error| {
            div()
                .mt_3()
                .px_3()
                .py_2()
                .rounded_lg()
                .border_1()
                .border_color(tint(theme::DANGER, 0.4))
                .bg(tint(theme::DANGER, 0.1))
                .child(error)
                .into_any_element()
        });
        let yes = button("form-yes", yes)
            .opacity(if self.busy { 0.6 } else { 1. })
            .on_click(cx.listener(|this, _, _, cx| this.submit(cx)));
        let yes = match danger {
            true => yes
                .bg(color(theme::DANGER))
                .text_color(color(theme::ON_COLOR)),
            false => yes,
        };
        let no = quiet_button("form-no", "Cancel")
            .on_click(cx.listener(|_, _, _, cx| cx.emit(FormEvent::Close)));
        let view = cx.weak_entity();
        modal::render(
            Modal {
                title,
                width: 480.,
                scroll: self.scroll.clone(),
                tabs: None,
                body: div().children(body).children(error).into_any_element(),
                height: None,
                buttons: vec![no.into_any_element(), yes.into_any_element()],
            },
            move |_, cx| {
                let _ = view.update(cx, |_, cx| cx.emit(FormEvent::Close));
            },
        )
    }
}
