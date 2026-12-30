//! Writing an event: a meeting, a vacation (asked for, or already agreed) or, for an admin, a
//! holiday; and changing a meeting or a holiday. The web's `EventFormModal`.

use gpui::{
    AnyElement, AppContext as _, Context, Div, Entity, EventEmitter, IntoElement,
    ParentElement as _, Render, ScrollHandle, SharedString, StatefulInteractiveElement as _,
    Styled as _, Subscription, Window, div,
};
use gpui_base::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use slack_core::api::normalize_for_search;
use slack_core::apps::calendar::{
    Balance, Created, Draft, Event, Kind, MAX_DESCRIPTION, MAX_NOTE, MAX_TITLE, When, working_days,
};
use slack_core::model::{ChannelType, dm_members};
use slack_core::store::{SidebarRow, Store, Target};
use time::macros::time;
use time::{Date, Time};

use super::repeat::Repeat;
use super::time_field::{Hours, TimePicked};
use super::{Answer, local, name_of_kind};
use crate::apps::Host;
use crate::theme::{self, color};
use crate::ui::kit::{self, DateField, DatePicked, PeopleChanged, PeoplePicker, Select};

const MORNING: (Time, Time) = (time!(9:00), time!(9:30));

/// Where a new event starts from.
#[derive(Clone, Debug)]
pub struct Start {
    pub kind: Kind,
    /// Days of vacation already agreed outside the app.
    pub direct: bool,
    pub first: Date,
    pub last: Date,
    pub all_day: bool,
    /// Chosen in the hours of a day.
    pub hours: Option<(i64, i64)>,
}

/// What the form has to know of the calendar.
pub struct Known {
    /// The first and last days of those an admin wrote down.
    pub holidays: Vec<(Date, Date)>,
    pub mine: Option<Balance>,
}

pub struct EventForm {
    host: Host,
    kind: Kind,
    existing: Option<Event>,
    direct: bool,
    all_day: bool,
    title: Entity<InputState>,
    description: Entity<TextareaState>,
    note: Entity<TextareaState>,
    first: Entity<DateField>,
    last: Entity<DateField>,
    hours: Hours,
    repeat: Entity<Repeat>,
    people: Entity<PeoplePicker>,
    /// The channel its card goes to.
    post_to: Entity<Select>,
    known: Known,
    busy: bool,
    error: Option<String>,
    scroll: ScrollHandle,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<Answer> for EventForm {}

/// The channels a card can be posted in, by name.
fn channels(store: &Store) -> Vec<(String, SharedString)> {
    let ids = store
        .sidebar(false)
        .into_iter()
        .filter_map(|row| match row {
            SidebarRow::Conversation(row) => match row.target {
                Target::Channel(id) => Some(id),
                Target::Person(_) => None,
            },
            SidebarRow::Section(_) => None,
        });
    let open = ids.filter_map(|id| {
        let channel = store.channel(&id)?;
        let fits = channel.kind != ChannelType::Dm && !channel.archived;
        fits.then(|| (id.clone(), channel.name.clone()))
    });
    let mut channels: Vec<(String, String)> = open.collect();
    channels.sort_by_cached_key(|(_, name)| normalize_for_search(name));
    let none = SharedString::from("No channel (cards in each invitee's DM)");
    let named = channels.into_iter();
    let named = named.map(|(id, name)| (id, SharedString::from(format!("#{name}"))));
    [(String::new(), none)].into_iter().chain(named).collect()
}

/// What the title of one could be.
fn example(kind: Kind) -> &'static str {
    match kind {
        Kind::Holiday => "e.g. Día de los Difuntos",
        _ => "e.g. Daily standup",
    }
}

impl EventForm {
    pub fn new(
        host: Host,
        start: Start,
        existing: Option<Event>,
        known: Known,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let was = existing.as_ref();
        let kind = was.map_or(start.kind, |it| it.kind);
        let first = was.and_then(|it| it.start_date).unwrap_or(start.first);
        let last = was.and_then(|it| it.end_date).unwrap_or(start.last);
        let all_day = was.map_or(start.all_day, |it| it.all_day);
        let span = match was {
            Some(it) => (!it.all_day).then_some((it.start_at, it.end_at)),
            None => start.hours,
        };
        let (date, times) = match span {
            Some((from, to)) => (
                crate::ui::when::day_of(from),
                (local::time_of(from), local::time_of(to)),
            ),
            None => (first, MORNING),
        };
        let me = host.me(cx).to_owned();
        let invited = was.map(|it| it.participants.clone()).unwrap_or_default();
        let invited = invited.into_iter().filter(|id| *id != me).collect();
        let text = |of: fn(&Event) -> &String| was.map(|it| of(it).clone()).unwrap_or_default();
        let (title, description) = (text(|it| &it.title), text(|it| &it.description));
        let rule = was.and_then(|it| it.recurrence.clone());

        let title = kit::input(example(kind), &title, window, cx);
        title.update(cx, |input, cx| {
            input.set_validator(|text, _| text.chars().count() <= MAX_TITLE, cx);
            input.focus(window, cx);
        });
        let description = kit::area("", &description, (3, 8), window, cx);
        let note = kit::area("", "", (3, 8), window, cx);
        let first = cx.new(|_| DateField::new(Some(first), false));
        let last = cx.new(|_| DateField::new(Some(last), false));
        let hours = Hours::new(date, times, window, cx);
        let starts = match all_day {
            true => first.read(cx).value().unwrap_or(date),
            false => hours.first_day(cx),
        };
        let repeat = cx.new(|cx| Repeat::new(starts, rule, window, cx));
        let chat = host.chat.clone();
        let people = cx.new(|cx| PeoplePicker::new(chat, invited, vec![me], false, window, cx));
        let channels = channels(&host.chat.read(cx).store);
        let post_to = cx.new(|_| Select::new(channels, ""));

        let mut _subscriptions = vec![
            cx.subscribe(&title, |this, _, event: &InputEvent, cx| match event {
                InputEvent::PressEnter { .. } => this.submit(cx),
                InputEvent::Change => cx.notify(),
                _ => {}
            }),
            cx.subscribe(&first, |this, _, picked: &DatePicked, cx| {
                let behind = this.last.read(cx).value() < picked.0;
                if behind {
                    this.last.update(cx, |last, cx| last.set(picked.0, cx));
                }
                this.moved(cx);
            }),
            cx.subscribe_in(
                &hours.from,
                window,
                |this, _, _: &TimePicked, window, cx| {
                    this.hours.follow(window, cx);
                    this.moved(cx);
                },
            ),
            cx.subscribe(&people, |_, _, _: &PeopleChanged, cx| cx.notify()),
        ];
        for date in [&last, &hours.date] {
            _subscriptions.push(cx.subscribe(date, |this, _, _: &DatePicked, cx| this.moved(cx)));
        }
        let mut this = Self {
            host,
            kind,
            direct: start.direct,
            existing,
            all_day,
            title,
            description,
            note,
            first,
            last,
            hours,
            repeat,
            people,
            post_to,
            known,
            busy: false,
            error: None,
            scroll: ScrollHandle::new(),
            _subscriptions,
        };
        this.limit_dates(cx);
        this
    }

    /// Days off that are asked for are still to come; those already agreed may be past.
    fn limit_dates(&mut self, cx: &mut Context<Self>) {
        let asks = self.kind == Kind::Vacation && !self.direct;
        let from = asks.then(kit::today);
        for date in [&self.first, &self.last] {
            date.update(cx, |date, cx| date.limit(from, None, cx));
        }
    }

    /// The dates are others: the rule counts from the first one.
    fn moved(&mut self, cx: &mut Context<Self>) {
        let first = match self.all_day {
            true => self.first.read(cx).value(),
            false => Some(self.hours.first_day(cx)),
        };
        if let Some(first) = first {
            self.repeat
                .update(cx, |repeat, cx| repeat.set_first(first, cx));
        }
        cx.notify();
    }

    fn days(&self, cx: &Context<Self>) -> Option<(Date, Date)> {
        let first = self.first.read(cx).value()?;
        let last = self.last.read(cx).value()?;
        (last >= first).then_some((first, last))
    }

    /// What lasts several whole days doesn't repeat.
    fn may_repeat(&self, cx: &Context<Self>) -> bool {
        let one = || self.days(cx).is_some_and(|(first, last)| first == last);
        self.kind == Kind::Meeting && (!self.all_day || one())
    }

    /// The working days a vacation takes.
    fn takes(&self, cx: &Context<Self>) -> i64 {
        let days = self.days(cx);
        days.map_or(0, |(first, last)| {
            working_days(first, last, &self.known.holidays)
        })
    }

    /// The days left in the year it starts in, if that is the one that is known.
    fn left(&self, cx: &Context<Self>) -> Option<(i64, i32)> {
        let year = self.first.read(cx).value()?.year();
        let mine = self.known.mine.as_ref();
        let mine = mine.filter(|mine| mine.year == year.to_string())?;
        Some((mine.left(), year))
    }

    fn is_ready(&self, cx: &Context<Self>) -> bool {
        match self.kind {
            Kind::Vacation => {
                let takes = self.takes(cx);
                takes > 0 && self.left(cx).is_none_or(|(left, _)| takes <= left)
            }
            _ => !self.title.read(cx).value().trim().is_empty(),
        }
    }

    // --- Sending -------------------------------------------------------------------------

    fn draft(&self, cx: &Context<Self>) -> Result<Draft, String> {
        let days = || {
            let days = self.days(cx);
            days.ok_or_else(|| "The end must be on or after the start.".to_owned())
        };
        let written = |field: &Entity<TextareaState>, most: usize, what: &str| {
            let text = field.read(cx).value().trim().to_owned();
            match text.chars().count() <= most {
                true => Ok(text),
                false => Err(format!("Up to {most} characters for the {what}.")),
            }
        };
        if self.kind == Kind::Vacation {
            let (from, to) = days()?;
            return Ok(Draft::Vacation {
                from,
                to,
                note: written(&self.note, MAX_NOTE, "note")?,
                direct: self.direct,
            });
        }
        let title = self.title.read(cx).value().trim().to_owned();
        let description = written(&self.description, MAX_DESCRIPTION, "details")?;
        if self.kind == Kind::Holiday {
            let (from, to) = days()?;
            return Ok(Draft::Holiday {
                title,
                description,
                from,
                to,
            });
        }
        let when = match self.all_day {
            true => days().map(|(first, last)| When::Days(first, last))?,
            false => self
                .hours
                .read(cx)
                .map(|(from, to)| When::Hours(from, to))?,
        };
        let rule = self.repeat.read(cx).rule().cloned();
        let post_to = self.post_to.read(cx).value();
        Ok(Draft::Meeting {
            title,
            description,
            when,
            participants: Some(self.people.read(cx).chosen().to_vec()),
            rule: rule.filter(|_| self.may_repeat(cx)),
            channel_id: (!post_to.is_empty()).then(|| post_to.to_owned()),
            client_id: None,
        })
    }

    fn says(&self, draft: &Draft, cx: &Context<Self>) -> String {
        if let Some(existing) = &self.existing {
            return match existing.recurrence.is_some() {
                true => "Every meeting of the series was updated.".into(),
                false => "Event updated.".into(),
            };
        }
        let days = || {
            let takes = self.takes(cx);
            let unit = if takes == 1 { "day" } else { "days" };
            format!("{takes} working {unit}")
        };
        match draft {
            Draft::Vacation { direct: true, .. } => {
                format!("Vacation registered: {}, no approval needed.", days())
            }
            Draft::Vacation { .. } => {
                format!("Vacation requested: {}. An admin will review it.", days())
            }
            Draft::Holiday { .. } => "Holiday added to everyone's calendar.".into(),
            Draft::Meeting { rule: Some(_), .. } => "Repeating meeting created.".into(),
            Draft::Meeting { .. } => "Meeting created.".into(),
        }
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        if self.busy || !self.is_ready(cx) {
            return;
        }
        let draft = match self.draft(cx) {
            Ok(draft) => draft,
            Err(why) => {
                self.error = Some(why);
                return cx.notify();
            }
        };
        let says = self.says(&draft, cx);
        let existing = self.existing.as_ref();
        let existing = existing.map(|it| (it.event_id.clone(), it.recurrence.is_some()));
        let api = self.host.api.clone();
        let work = async move {
            match existing {
                Some((event_id, repeated)) => {
                    let event = api.calendar_update(&event_id, &draft, repeated).await?;
                    Ok(Created {
                        event,
                        balance: None,
                        message: None,
                    })
                }
                None => api.calendar_create(&draft).await,
            }
        };
        self.busy = true;
        self.error = None;
        self.host.ask(work, cx, |this, answer, cx| match answer {
            Ok(made) => cx.emit(Answer::Saved {
                event: made.event,
                balance: made.balance,
                says,
            }),
            Err(err) => {
                this.busy = false;
                this.error = Some(err.message);
                cx.notify();
            }
        });
        cx.notify();
    }

    // --- Drawing -------------------------------------------------------------------------

    fn name(&self) -> String {
        let kind = name_of_kind(self.kind).to_lowercase();
        match &self.existing {
            Some(it) if it.recurrence.is_some() => "Edit series".into(),
            Some(_) => format!("Edit {kind}"),
            None if self.kind != Kind::Vacation => format!("New {kind}"),
            None if self.direct => "Register vacation".into(),
            None => "Request vacation".into(),
        }
    }

    fn yes(&self) -> &'static str {
        match self.kind {
            _ if self.busy => "Saving…",
            _ if self.existing.is_some() => "Save",
            Kind::Vacation if self.direct => "Register",
            Kind::Vacation => "Request",
            _ => "Create",
        }
    }

    fn kinds(&self, cx: &Context<Self>) -> Div {
        const KINDS: [Kind; 3] = [Kind::Meeting, Kind::Vacation, Kind::Holiday];
        // The holidays are the admins'.
        let count = if self.host.is_admin(cx) { 3 } else { 2 };
        let kinds = &KINDS[..count];
        let names: Vec<SharedString> = kinds.iter().map(|it| name_of_kind(*it).into()).collect();
        let current = kinds.iter().position(|kind| *kind == self.kind);
        let view = cx.weak_entity();
        let current = current.unwrap_or_default();
        kit::tabs("kinds", &names, current, move |ix, window, cx| {
            let _ = view.update(cx, |this, cx| {
                this.kind = KINDS[ix];
                this.limit_dates(cx);
                this.error = None;
                this.title.update(cx, |input, cx| {
                    input.set_placeholder(example(KINDS[ix]), window, cx)
                });
                this.moved(cx);
            });
        })
    }

    fn dates(&self) -> Div {
        let half = |label: &'static str, field: &Entity<DateField>| {
            kit::field(label, field.clone()).flex_1().min_w_0()
        };
        div()
            .flex()
            .gap_3()
            .child(half("From", &self.first))
            .child(half("To", &self.last))
    }

    fn meeting(&self, cx: &Context<Self>) -> Div {
        let all_day = kit::check("all-day", self.all_day, "All day").on_click(cx.listener(
            |this, _, _, cx| {
                this.all_day = !this.all_day;
                this.moved(cx);
            },
        ));
        let existing = self.existing.as_ref();
        let series = existing.is_some_and(|it| it.recurrence.is_some());
        let series = series.then(|| {
            kit::small(
                "Changes apply to every meeting of the series. The date is its first meeting.",
            )
            .px_3()
            .py_2()
            .rounded_lg()
            .bg(color(theme::BACKGROUND))
        });
        let repeat: AnyElement = match self.may_repeat(cx) {
            true => self.repeat.clone().into_any_element(),
            false => kit::small("Only one-day all-day meetings can repeat.").into_any_element(),
        };
        let store = &self.host.chat.read(cx).store;
        let posted = existing.and_then(|it| it.channel_id.as_deref());
        let posted = posted.filter(|id| dm_members(id).is_none()).map(|id| {
            let name = store.channel(id).map_or("a channel", |it| it.name.as_str());
            kit::muted(format!("Posted in #{name}"))
        });
        let post_to = existing.is_none().then(|| {
            kit::field("Post to a channel (optional)", self.post_to.clone()).child(kit::small(
                "Its card goes there, and Join on it opens the channel's call.",
            ))
        });
        let invited = self.people.read(cx).chosen().len();
        let invite = match invited {
            0 => "Invite".to_owned(),
            count => format!("Invite ({count})"),
        };
        let people: AnyElement = match store.people().is_empty() {
            true => kit::muted("Your team appears here once they sign in.").into_any_element(),
            false => self.people.clone().into_any_element(),
        };
        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(div().flex().child(all_day))
            .child(match self.all_day {
                true => self.dates(),
                false => self.hours.draw(),
            })
            .children(series)
            .child(repeat)
            .children(posted)
            .children(post_to)
            .child(kit::field(invite, people))
    }

    fn vacation(&self, cx: &Context<Self>) -> Div {
        let names: [SharedString; 2] = ["Request approval".into(), "Already agreed".into()];
        let view = cx.weak_entity();
        let modes = kit::tabs(
            "modes",
            &names,
            usize::from(self.direct),
            move |ix, _, cx| {
                let _ = view.update(cx, |this, cx| {
                    this.direct = ix == 1;
                    this.limit_dates(cx);
                    cx.notify();
                });
            },
        );
        let means = match self.direct {
            true => {
                "For days you already agreed outside the app: they count as taken right away, \
                 with no approval. The admins are told."
            }
            false => "An admin reviews the request; the days are reserved meanwhile.",
        };
        let takes = self.takes(cx);
        let unit = if takes == 1 { "day" } else { "days" };
        let left = self.left(cx).map(|(left, year)| {
            let says = div().child(format!("· {left} left in {year}"));
            match takes > left {
                true => says.text_color(color(theme::DANGER)),
                false => says,
            }
        });
        let label = match self.direct {
            true => "Note (optional)",
            false => "Note for the admins (optional)",
        };
        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(modes)
            .child(kit::small(means))
            .child(self.dates())
            .child(
                div()
                    .px_3()
                    .py_2()
                    .flex()
                    .flex_wrap()
                    .gap_1()
                    .rounded_lg()
                    .bg(color(theme::BACKGROUND))
                    .child(kit::strong(takes.to_string()))
                    .child(format!("working {unit}"))
                    .child(kit::muted("(weekends and holidays don't count)"))
                    .children(left),
            )
            .child(kit::field(
                label,
                kit::boxed().child(Textarea::new(&self.note)),
            ))
    }
}

impl Render for EventForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let vacation = self.kind == Kind::Vacation;
        let kinds = self.existing.is_none().then(|| self.kinds(cx));
        let title =
            (!vacation).then(|| kit::field("Title", kit::boxed().child(Input::new(&self.title))));
        let own = match self.kind {
            Kind::Meeting => self.meeting(cx),
            Kind::Vacation => self.vacation(cx),
            Kind::Holiday => self.dates(),
        };
        let description = (!vacation).then(|| {
            let area = Textarea::new(&self.description);
            kit::field("Details (optional)", kit::boxed().child(area))
        });
        let body = div()
            .flex()
            .flex_col()
            .gap_4()
            .children(kinds)
            .children(title)
            .child(own)
            .children(description)
            .children(self.error.clone().map(|error| kit::told(error, false)));
        let no = kit::quiet("cancel", "Cancel")
            .on_click(cx.listener(|_, _, _, cx| cx.emit(Answer::Close)));
        let yes = kit::primary("save", self.yes())
            .on_click(cx.listener(|this, _, _, cx| this.submit(cx)));
        let yes = kit::off_if(self.busy || !self.is_ready(cx), yes);
        let view = cx.weak_entity();
        kit::dialog(
            self.name(),
            540.,
            &self.scroll,
            body,
            vec![no.into_any_element(), yes.into_any_element()],
            move |_, cx| {
                let _ = view.update(cx, |_, cx| cx.emit(Answer::Close));
            },
        )
    }
}
