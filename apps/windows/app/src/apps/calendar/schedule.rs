//! Scheduling a meeting from a conversation, as the web's `ScheduleMeetingModal`: the calendar
//! has it and its card is posted there, both at once. In a direct message it is for the two of
//! them; in a channel, everyone sees the card, and it goes to the calendars of who is chosen.

use gpui::{
    AppContext as _, Context, Div, Entity, EventEmitter, IntoElement, ParentElement as _, Render,
    ScrollHandle, StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, px,
};
use gpui_base::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use slack_core::api::ApiError;
use slack_core::apps::calendar::{
    Created, Draft, MAX_DESCRIPTION, MAX_PARTICIPANTS, MAX_TITLE, When, new_client_id,
};
use slack_core::dates::now_ms;
use slack_core::model::{ServerEvent, dm_members, dm_peer};

use super::local;
use super::repeat::Repeat;
use super::time_field::{Hours, TimePicked};
use crate::apps::{AppEvent, Host};
use crate::assets::{Icon, icon};
use crate::chat::ChatEvent;
use crate::theme::{self, color};
use crate::ui::avatar;
use crate::ui::kit::{self, DatePicked, PeopleChanged, PeoplePicker};

/// A sheet: it says [`AppEvent::Close`] when it is done.
pub struct ScheduleMeeting {
    host: Host,
    channel_id: String,
    title: Entity<InputState>,
    description: Entity<TextareaState>,
    hours: Hours,
    repeat: Entity<Repeat>,
    /// Whom to invite from a channel. In a direct message, both of them.
    people: Option<Entity<PeoplePicker>>,
    /// The same each time it is sent: a second try doesn't make a second meeting.
    client_id: String,
    busy: bool,
    error: Option<String>,
    scroll: ScrollHandle,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<AppEvent> for ScheduleMeeting {}

impl crate::apps::Sheet for ScheduleMeeting {}

impl ScheduleMeeting {
    pub fn new(
        host: Host,
        channel_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let title = kit::input("e.g. Project sync", "", window, cx);
        title.update(cx, |input, cx| {
            input.set_validator(|text, _| text.chars().count() <= MAX_TITLE, cx);
            input.focus(window, cx);
        });
        let description = kit::area("", "", (3, 8), window, cx);
        let (date, from) = local::next_half_hour(now_ms());
        let hours = Hours::new(date, (from, local::after(from, 30)), window, cx);
        let first = hours.first_day(cx);
        let repeat = cx.new(|cx| Repeat::new(first, None, window, cx));
        let people = dm_members(&channel_id)
            .is_none()
            .then(|| Self::invitable(&host, &channel_id, window, cx));

        let mut _subscriptions = vec![
            cx.subscribe(&title, |this, _, event: &InputEvent, cx| match event {
                InputEvent::PressEnter { .. } => this.submit(cx),
                InputEvent::Change => cx.notify(),
                _ => {}
            }),
            cx.subscribe(&hours.date, |this, _, _: &DatePicked, cx| this.moved(cx)),
            cx.subscribe_in(
                &hours.from,
                window,
                |this, _, _: &TimePicked, window, cx| {
                    this.hours.follow(window, cx);
                    this.moved(cx);
                },
            ),
        ];
        if let Some(people) = &people {
            _subscriptions.push(cx.subscribe(people, |_, _, _: &PeopleChanged, cx| cx.notify()));
        }
        Self {
            host,
            channel_id,
            title,
            description,
            hours,
            repeat,
            people,
            client_id: new_client_id(),
            busy: false,
            error: None,
            scroll: ScrollHandle::new(),
            _subscriptions,
        }
    }

    /// Of a private channel, only its members, and all of them are chosen to start with.
    fn invitable(
        host: &Host,
        channel_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<PeoplePicker> {
        let store = &host.chat.read(cx).store;
        let channel = store.channel(channel_id);
        let members = channel.map(|it| it.members.clone()).unwrap_or_default();
        let team = store.people().into_iter().map(|person| person.user_id);
        let inside = |id: &String| members.contains(id);
        let (mut chosen, mut others): (Vec<String>, Vec<String>) = team.partition(inside);
        if members.is_empty() {
            others.clear();
        }
        others.push(store.me().user_id.clone());
        chosen.truncate(MAX_PARTICIPANTS);
        let chat = host.chat.clone();
        cx.new(|cx| PeoplePicker::new(chat, chosen, others, false, window, cx))
    }

    /// The date is another: the rule counts from it.
    fn moved(&mut self, cx: &mut Context<Self>) {
        let first = self.hours.first_day(cx);
        self.repeat
            .update(cx, |repeat, cx| repeat.set_first(first, cx));
    }

    fn is_ready(&self, cx: &Context<Self>) -> bool {
        !self.busy && !self.title.read(cx).value().trim().is_empty()
    }

    fn draft(&self, cx: &Context<Self>) -> Result<Draft, String> {
        let (from, to) = self.hours.read(cx)?;
        let date = self.hours.date.read(cx).value();
        if date < Some(local::today()) {
            return Err("That day has already passed.".into());
        }
        let description = self.description.read(cx).value().trim().to_owned();
        if description.chars().count() > MAX_DESCRIPTION {
            return Err(format!(
                "Up to {MAX_DESCRIPTION} characters for the details."
            ));
        }
        let people = self.people.as_ref();
        Ok(Draft::Meeting {
            title: self.title.read(cx).value().trim().to_owned(),
            description,
            when: When::Hours(from, to),
            participants: people.map(|people| people.read(cx).chosen().to_vec()),
            rule: self.repeat.read(cx).rule().cloned(),
            channel_id: Some(self.channel_id.clone()),
            client_id: Some(self.client_id.clone()),
        })
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        if !self.is_ready(cx) {
            return;
        }
        let draft = match self.draft(cx) {
            Ok(draft) => draft,
            Err(why) => {
                self.error = Some(why);
                return cx.notify();
            }
        };
        self.busy = true;
        self.error = None;
        let api = self.host.api.clone();
        self.host.ask(
            async move { api.calendar_create(&draft).await },
            cx,
            Self::answered,
        );
        cx.notify();
    }

    fn answered(&mut self, answer: Result<Created, ApiError>, cx: &mut Context<Self>) {
        let made = match answer {
            Ok(made) => made,
            Err(err) => {
                self.busy = false;
                self.error = Some(err.message);
                return cx.notify();
            }
        };
        let store = &self.host.chat.read(cx).store;
        let what = match made.event.recurrence.is_some() {
            true => "Repeating meeting",
            false => "Meeting",
        };
        let me = &store.me().user_id;
        let says = match dm_peer(&self.channel_id, me) {
            Some(peer) if peer == me => format!("{what} scheduled with yourself."),
            Some(peer) => format!("{what} scheduled with {}.", store.name_of(peer)),
            None => {
                let name = store.channel(&self.channel_id);
                let name = name.map_or("the channel", |it| it.name.as_str());
                format!("{what} posted in #{name}.")
            }
        };
        // The socket brings the card too: this one is in case it doesn't.
        if let Some(message) = made.message {
            self.host.chat.update(cx, |chat, cx| {
                let client_id = message.client_id.clone();
                let event = ServerEvent::MessageNew { message, client_id };
                let changed = chat.store.apply(event, true);
                if changed.sidebar {
                    cx.emit(ChatEvent::Sidebar);
                }
                if changed.conversation {
                    cx.emit(ChatEvent::Conversation);
                }
            });
        }
        cx.emit(AppEvent::Toast(says));
        cx.emit(AppEvent::Close);
    }

    // --- Drawing -------------------------------------------------------------------------

    /// For whom it is.
    fn place(&self, cx: &Context<Self>) -> Div {
        let store = &self.host.chat.read(cx).store;
        let note = div()
            .px_3()
            .py_2()
            .flex()
            .items_center()
            .gap_2()
            .rounded_lg()
            .bg(color(theme::BACKGROUND))
            .child(icon(Icon::Calendar, 15.));
        let me = &store.me().user_id;
        let Some((a, b)) = dm_members(&self.channel_id) else {
            let name = store.channel(&self.channel_id);
            let name = name.map_or("this channel", |it| it.name.as_str());
            let says =
                format!("Posted in #{name}: everyone in it sees the card and can join the call.");
            return note.child(div().flex_1().min_w_0().child(says));
        };
        let mut both = vec![a, b];
        // A conversation with oneself.
        both.dedup();
        let people = both.into_iter().map(|id| {
            let (name, mine) = (store.name_of(id), id == me);
            div()
                .flex()
                .items_center()
                .gap_1()
                .pl(px(3.))
                .pr_2()
                .py(px(3.))
                .rounded_full()
                .bg(color(theme::HOVER))
                .child(avatar(&name, mine, 20.).rounded_full())
                .child(if mine { "You".to_owned() } else { name })
        });
        note.child(kit::muted("With"))
            .child(div().flex().flex_wrap().gap(px(6.)).children(people))
    }
}

impl Render for ScheduleMeeting {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let people = self.people.as_ref().map(|people| {
            let label = match people.read(cx).chosen().len() {
                0 => "In their calendars".to_owned(),
                count => format!("In their calendars ({count})"),
            };
            kit::field(label, people.clone())
        });
        let body = div()
            .flex()
            .flex_col()
            .gap_4()
            .child(self.place(cx))
            .child(kit::field(
                "Title",
                kit::boxed().child(Input::new(&self.title)),
            ))
            .child(self.hours.draw())
            .children(people)
            .child(self.repeat.clone())
            .child(kit::field(
                "Details (optional)",
                kit::boxed().child(Textarea::new(&self.description)),
            ))
            .children(self.error.clone().map(|error| kit::told(error, false)));
        let no = kit::quiet("cancel", "Cancel")
            .on_click(cx.listener(|_, _, _, cx| cx.emit(AppEvent::Close)));
        let yes = kit::primary(
            "schedule",
            if self.busy {
                "Scheduling…"
            } else {
                "Schedule"
            },
        )
        .on_click(cx.listener(|this, _, _, cx| this.submit(cx)));
        let yes = kit::off_if(!self.is_ready(cx), yes);
        let view = cx.weak_entity();
        kit::dialog(
            "Schedule meeting",
            540.,
            &self.scroll,
            body,
            vec![no.into_any_element(), yes.into_any_element()],
            move |_, cx| {
                let _ = view.update(cx, |_, cx| cx.emit(AppEvent::Close));
            },
        )
    }
}
