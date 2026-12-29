//! The company's calendar: its months, weeks and days with the meetings, who is away and the
//! holidays, and beside them the vacations. The web's `CalendarView.tsx`.

mod details;
mod form;
mod grid;
mod local;
mod repeat;
mod schedule;
mod time_field;
mod vacations;

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use gpui::{
    AnyElement, AppContext as _, Bounds, Context, Div, Entity, EventEmitter, IntoElement,
    ParentElement as _, Pixels, Point, Render, ScrollHandle, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Task, Window, WindowVisibility,
    div, point, px,
};
use serde_json::Value;
use slack_core::apps::calendar::{Balance, Book, Event, Kind, Status, quarters};
use slack_core::dates::{add_days, company_date, day_of_week, now_ms};
use slack_core::session::data_dir;
use time::Date;

use crate::apps::{AppEvent, Host, Page};
use crate::assets::Icon;
use crate::theme::{self, color};
use crate::ui::kit;

use details::Details;
use form::{EventForm, Known, Start};
use grid::Selecting;
use vacations::Allowance;

pub use local::{describe, moment, time_of};
pub use schedule::ScheduleMeeting;
pub use time_field::{TimeField, TimePicked};

/// From this width of the window on, the vacations have their place beside the calendar.
const WIDE: f32 = 1024.;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Span {
    Month,
    Week,
    Day,
}

impl Span {
    const ALL: [Self; 3] = [Self::Month, Self::Week, Self::Day];

    fn name(self) -> &'static str {
        match self {
            Self::Month => "Month",
            Self::Week => "Week",
            Self::Day => "Day",
        }
    }

    fn file() -> std::io::Result<std::path::PathBuf> {
        Ok(data_dir()?.join("calendar-view"))
    }

    /// The one that was on screen the last time.
    fn kept() -> Self {
        let kept = Self::file().and_then(std::fs::read_to_string);
        let kept = kept.unwrap_or_default();
        let found = Self::ALL
            .into_iter()
            .find(|span| span.name() == kept.trim());
        found.unwrap_or(Self::Month)
    }

    fn keep(self) {
        // Not remembered; fine.
        let _ = Self::file().and_then(|file| std::fs::write(file, self.name()));
    }
}

/// What a pop-up of the calendar did, or asks for.
enum Answer {
    Close,
    Edit(Event),
    /// As the server left it, and what to say of it.
    Saved {
        event: Event,
        balance: Option<Balance>,
        says: String,
    },
    Gone {
        event_id: String,
        says: String,
    },
}

enum Sheet {
    Form(Entity<EventForm>, #[allow(dead_code)] Subscription),
    Details(Entity<Details>, #[allow(dead_code)] Subscription),
    /// Where they don't fit beside the calendar.
    Vacations,
}

pub struct Calendar {
    host: Host,
    book: Book,
    span: Span,
    /// The day whose month, week or day is on screen.
    date: Date,
    /// The year of the vacations.
    year: i32,
    sheet: Option<Sheet>,
    /// The day whose events are listed, and where.
    more: Option<(Date, Point<Pixels>)>,
    selecting: Option<Selecting>,
    /// The event of the address, until it is here.
    wanted: Option<String>,
    /// It isn't in this year: the next one was asked for too.
    looked_further: bool,
    /// The one to open the next time it is drawn, by its key.
    opening: Option<String>,
    /// Alive only while the line of the time moves before someone.
    clock: Option<Task<()>>,
    /// Where the hours of the days are, to know what a click on them means.
    hours_at: Rc<Cell<Bounds<Pixels>>>,
    team_open: bool,
    allowance: Option<Allowance>,
    month_scroll: ScrollHandle,
    hours_scroll: ScrollHandle,
    more_scroll: ScrollHandle,
    side_scroll: ScrollHandle,
    sheet_scroll: ScrollHandle,
    _subscriptions: [Subscription; 2],
}

impl EventEmitter<AppEvent> for Calendar {}

fn name_of_kind(kind: Kind) -> &'static str {
    match kind {
        Kind::Meeting => "Meeting",
        Kind::Vacation => "Vacation",
        Kind::Holiday => "National holiday",
    }
}

/// How a vacation is. `None`: it isn't one.
fn state_chip(event: &Event) -> Option<Div> {
    let status = event.status?;
    let tone = match status {
        Status::Approved => theme::ONLINE,
        Status::Pending => theme::WARNING,
        Status::Rejected => theme::DANGER,
    };
    let label = match status {
        Status::Approved if event.is_direct() => "Registered",
        status => status.label(),
    };
    Some(kit::chip(label, tone))
}

impl Calendar {
    /// `path`: `["calendar"]`, or with the event to open after it.
    pub fn new(host: Host, path: &[String], window: &mut Window, cx: &mut Context<Self>) -> Self {
        let _subscriptions = [
            cx.observe_window_activation(window, |this, window, cx| {
                this.looked_at(window.is_window_active(), cx);
            }),
            cx.observe_window_visibility(window, |this, visibility, window, cx| {
                let visible = visibility == WindowVisibility::Visible;
                this.looked_at(visible && window.is_window_active(), cx);
            }),
        ];
        let mut this = Self {
            host,
            book: Book::default(),
            span: Span::kept(),
            date: local::today(),
            year: company_date(now_ms()).year(),
            sheet: None,
            more: None,
            selecting: None,
            wanted: path.get(1).cloned(),
            looked_further: false,
            opening: None,
            clock: None,
            hours_at: Rc::default(),
            team_open: false,
            allowance: None,
            month_scroll: ScrollHandle::new(),
            hours_scroll: ScrollHandle::new(),
            more_scroll: ScrollHandle::new(),
            side_scroll: ScrollHandle::new(),
            sheet_scroll: ScrollHandle::new(),
            _subscriptions,
        };
        this.load_all(cx);
        this.arrived(cx);
        this
    }

    // --- What it knows ---------------------------------------------------------------------

    /// The year of the vacations, the days on screen and how many days are left.
    fn load_all(&mut self, cx: &mut Context<Self>) {
        self.load_balances(cx);
        for (from, to) in quarters(self.year) {
            self.load(from, to, cx);
        }
        let (from, to) = self.dates();
        self.load(from, to, cx);
    }

    fn load(&mut self, from: Date, to: Date, cx: &mut Context<Self>) {
        if !self.book.ask(from, to) {
            return;
        }
        let api = self.host.api.clone();
        let work = async move { api.calendar_events(from, to).await };
        self.host.ask(work, cx, move |this, answer, cx| {
            let events = match answer {
                Ok(events) => Some(events),
                Err(err) => {
                    cx.emit(AppEvent::Toast(err.message));
                    None
                }
            };
            this.book.answered(from, to, events);
            this.look_for_wanted(cx);
            this.refresh_details(cx);
            cx.notify();
        });
        cx.notify();
    }

    fn load_balances(&mut self, cx: &mut Context<Self>) {
        let (api, year) = (self.host.api.clone(), self.year);
        let work = async move { api.vacation_balances(year).await };
        self.host.ask(work, cx, move |this, answer, cx| {
            // Another year was chosen meanwhile.
            if this.year != year {
                return;
            }
            match answer {
                Ok(balances) => this.book.set_balances(balances),
                Err(err) => cx.emit(AppEvent::Toast(err.message)),
            }
            cx.notify();
        });
    }

    /// A card's button brings an event: goes to its day and opens it as soon as it is here.
    fn look_for_wanted(&mut self, cx: &mut Context<Self>) {
        let Some(event_id) = &self.wanted else { return };
        if let Some(event) = self.book.get(event_id) {
            // A series opens on the meeting that is on or the next one.
            let next = event
                .recurrence
                .as_ref()
                .and_then(|_| event.upcoming(now_ms()));
            let event = next.unwrap_or_else(|| event.clone());
            self.opening = Some(event.key());
            self.wanted = None;
            return self.show(local::days_of(&event).0, cx);
        }
        if self.book.is_loading() {
            return;
        }
        // The next year's aren't here until someone looks at them.
        if !std::mem::replace(&mut self.looked_further, true) {
            for (from, to) in quarters(company_date(now_ms()).year() + 1) {
                self.load(from, to, cx);
            }
            if self.book.is_loading() {
                return;
            }
        }
        self.wanted = None;
        if !self.book.is_empty() {
            let gone = "That meeting is no longer on the calendar.";
            cx.emit(AppEvent::Toast(gone.into()));
        }
    }

    // --- Going around ------------------------------------------------------------------------

    /// The first and the last day on screen.
    fn dates(&self) -> (Date, Date) {
        let since_monday = (i64::from(day_of_week(self.date)) + 6) % 7;
        let monday = add_days(self.date, -since_monday);
        match self.span {
            Span::Month => {
                let next = kit::month_after(self.date, 1);
                (kit::first_of(self.date), add_days(next, -1))
            }
            Span::Week => (monday, add_days(monday, 6)),
            Span::Day => (self.date, self.date),
        }
    }

    fn show(&mut self, date: Date, cx: &mut Context<Self>) {
        self.date = date;
        self.arrived(cx);
    }

    fn turn(&mut self, forward: bool, cx: &mut Context<Self>) {
        let (first, last) = self.dates();
        let date = match (self.span, forward) {
            (Span::Month, true) => kit::month_after(first, 1),
            (Span::Month, false) => kit::month_after(first, -1),
            (_, true) => add_days(last, 1),
            (Span::Week, false) => add_days(first, -7),
            (Span::Day, false) => add_days(first, -1),
        };
        self.show(date, cx);
    }

    fn set_span(&mut self, span: Span, cx: &mut Context<Self>) {
        if self.span != span {
            self.span = span;
            span.keep();
            self.arrived(cx);
        }
    }

    /// Other days are on screen.
    fn arrived(&mut self, cx: &mut Context<Self>) {
        self.more = None;
        self.selecting = None;
        // The day starts at eight; what is before is a turn of the wheel away.
        let morning = point(px(0.), px(-2. * grid::HOUR));
        self.hours_scroll.set_offset(morning);
        let (from, to) = self.dates();
        self.load(from, to, cx);
        let active = self.host.chat.read(cx).is_active();
        self.looked_at(active, cx);
        cx.notify();
    }

    fn title(&self) -> String {
        let (first, last) = self.dates();
        match self.span {
            Span::Month => format!("{} {}", first.month(), first.year()),
            Span::Week => local::week(first, last),
            Span::Day => local::long(first),
        }
    }

    /// The line of the time moves once a minute, and only while it is on screen and someone
    /// may be looking.
    fn looked_at(&mut self, active: bool, cx: &mut Context<Self>) {
        if active {
            // It may be another day by now.
            cx.notify();
        }
        let (first, last) = self.dates();
        let has_line = self.span != Span::Month && (first..=last).contains(&local::today());
        if !active || !has_line {
            self.clock = None;
            return;
        }
        if self.clock.is_some() {
            return;
        }
        self.clock = Some(cx.spawn(async move |this, cx| {
            loop {
                let left = 60_000 - now_ms().rem_euclid(60_000);
                let left = Duration::from_millis(left.unsigned_abs());
                cx.background_executor().timer(left).await;
                let goes_on = this.update(cx, |this, cx| {
                    cx.notify();
                    let goes_on = this.host.chat.read(cx).is_active();
                    if !goes_on {
                        this.clock = None;
                    }
                    goes_on
                });
                if !goes_on.unwrap_or(false) {
                    break;
                }
            }
        }));
    }

    // --- What opens over it ------------------------------------------------------------------

    fn open_form(&mut self, start: Start, window: &mut Window, cx: &mut Context<Self>) {
        self.open_with(start, None, window, cx);
    }

    fn open_with(
        &mut self,
        start: Start,
        existing: Option<Event>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let known = Known {
            holidays: self.book.holidays(),
            mine: self.book.mine.clone(),
        };
        let host = self.host.clone();
        let form = cx.new(|cx| EventForm::new(host, start, existing, known, window, cx));
        let answers = cx.subscribe_in(&form, window, Self::answered);
        self.sheet = Some(Sheet::Form(form, answers));
        cx.notify();
    }

    /// `kind`: a vacation asked for from its panel; `None`: any, a meeting to start with.
    fn write_new(
        &mut self,
        kind: Option<Kind>,
        direct: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let today = company_date(now_ms());
        let start = Start {
            kind: kind.unwrap_or_default(),
            direct,
            first: today,
            last: today,
            all_day: false,
            hours: None,
        };
        self.open_form(start, window, cx);
    }

    /// The event, or the meeting of a series, with that key. The holidays nobody wrote down
    /// have nothing else to show.
    fn open(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(event) = self.book.find(key) else {
            return;
        };
        let Some(whole) = self.book.get(&event.event_id).cloned() else {
            return;
        };
        self.more = None;
        let host = self.host.clone();
        let details = cx.new(|cx| Details::new(host, event, whole, window, cx));
        let answers = cx.subscribe_in(&details, window, Self::answered);
        self.sheet = Some(Sheet::Details(details, answers));
        cx.notify();
    }

    /// What is open changed, or is gone.
    fn refresh_details(&mut self, cx: &mut Context<Self>) {
        let Some(Sheet::Details(details, _)) = &self.sheet else {
            return;
        };
        let event = self.book.find(&details.read(cx).key());
        let whole = event
            .as_ref()
            .and_then(|event| self.book.get(&event.event_id).cloned());
        match event.zip(whole) {
            Some((event, whole)) => {
                details.update(cx, |details, cx| details.set(event, whole, cx));
            }
            // It may be this person's doing: then its answer closes it, and says so.
            None if details.read(cx).is_busy() => {}
            None => self.sheet = None,
        }
    }

    fn answered<V: 'static>(
        &mut self,
        _: &Entity<V>,
        answer: &Answer,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.sheet = None;
        cx.notify();
        match answer {
            Answer::Close => {}
            Answer::Edit(event) => {
                let today = company_date(now_ms());
                let start = Start {
                    kind: event.kind,
                    direct: false,
                    first: event.start_date.unwrap_or(today),
                    last: event.end_date.unwrap_or(today),
                    all_day: event.all_day,
                    hours: None,
                };
                self.open_with(start, Some(event.clone()), window, cx);
            }
            Answer::Saved {
                event,
                balance,
                says,
            } => {
                match balance {
                    Some(balance) => self.book.set_balance(balance.clone()),
                    // Its days moved.
                    None if event.kind == Kind::Vacation => self.load_balances(cx),
                    None => {}
                }
                self.book.put(event.clone());
                cx.emit(AppEvent::Toast(says.clone()));
            }
            Answer::Gone { event_id, says } => {
                let gone = self.book.remove(event_id);
                if gone.is_some_and(|event| event.kind == Kind::Vacation) {
                    self.load_balances(cx);
                }
                cx.emit(AppEvent::Toast(says.clone()));
            }
        }
    }

    // --- Drawing -------------------------------------------------------------------------------

    fn bar(&self, cx: &Context<Self>) -> Div {
        let names = Span::ALL.map(|span| SharedString::from(span.name()));
        let current = Span::ALL.iter().position(|span| *span == self.span);
        let view = cx.weak_entity();
        let spans = kit::tabs(
            "spans",
            &names,
            current.unwrap_or_default(),
            move |ix, _, cx| {
                let _ = view.update(cx, |this, cx| this.set_span(Span::ALL[ix], cx));
            },
        );
        let loading = self.book.is_loading().then(|| kit::small("Loading…"));
        div()
            .flex_none()
            .pb_3()
            .flex()
            .items_center()
            .gap_1()
            .child(
                kit::tool("previous", Icon::ChevronLeft, "Previous")
                    .on_click(cx.listener(|this, _, _, cx| this.turn(false, cx))),
            )
            .child(
                kit::quiet("today", "Today")
                    .on_click(cx.listener(|this, _, _, cx| this.show(local::today(), cx))),
            )
            .child(
                kit::tool("next", Icon::ChevronRight, "Next")
                    .on_click(cx.listener(|this, _, _, cx| this.turn(true, cx))),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .px_2()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        kit::title(self.title())
                            .min_w_0()
                            .truncate()
                            .text_size(px(17.)),
                    )
                    .children(loading),
            )
            .child(spans.flex_none())
    }

    fn over(&self, window: &Window, cx: &Context<Self>) -> Option<AnyElement> {
        Some(match self.sheet.as_ref()? {
            Sheet::Form(form, _) => kit::over(form.clone(), window),
            Sheet::Details(details, _) => kit::over(details.clone(), window),
            Sheet::Vacations => {
                let view = cx.weak_entity();
                let close = move |_: &mut Window, cx: &mut gpui::App| {
                    let _ = view.update(cx, |this, cx| {
                        this.sheet = None;
                        cx.notify();
                    });
                };
                let body = self.vacations(cx);
                let scroll = &self.sheet_scroll;
                kit::over(
                    kit::dialog("Vacations", 440., scroll, body, Vec::new(), close),
                    window,
                )
            }
        })
    }
}

impl Page for Calendar {
    fn go(&mut self, path: &[String], _: &mut Window, cx: &mut Context<Self>) {
        self.wanted = path.get(1).cloned();
        self.looked_further = false;
        self.look_for_wanted(cx);
        cx.notify();
    }

    fn heard(&mut self, kind: &str, event: &Value, cx: &mut Context<Self>) {
        let (me, admin) = (self.host.me(cx).to_owned(), self.host.is_admin(cx));
        let heard = self.book.hear(kind, event, &me, admin);
        if heard.days {
            self.load_balances(cx);
        }
        if heard.changed {
            self.refresh_details(cx);
            cx.notify();
        }
    }

    fn reconnected(&mut self, cx: &mut Context<Self>) {
        self.book.doubt();
        self.load_all(cx);
    }

    fn dismiss(&mut self, _: &mut Window, cx: &mut Context<Self>) -> bool {
        let open = self.more.take().is_some()
            || self.sheet.take().is_some()
            || self.allowance.take().is_some();
        if open {
            cx.notify();
        }
        open
    }
}

impl Render for Calendar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(key) = self.opening.take() {
            self.open(&key, window, cx);
        }
        let wide = window.viewport_size().width >= px(WIDE);
        let vacations = (!wide).then(|| {
            kit::quiet("vacations", "Vacations").on_click(cx.listener(|this, _, _, cx| {
                this.sheet = Some(Sheet::Vacations);
                cx.notify();
            }))
        });
        let new = kit::primary("new", "New event")
            .on_click(cx.listener(|this, _, window, cx| this.write_new(None, false, window, cx)));
        let header = kit::header(Icon::Calendar, "Calendar")
            .children(vacations)
            .child(new);
        let days = match self.span {
            Span::Month => self.draw_month(cx),
            Span::Week | Span::Day => self.draw_hours(cx),
        };
        let side = wide.then(|| {
            let panel = div().p_4().child(self.vacations(cx));
            div()
                .flex_none()
                .w(px(320.))
                .h_full()
                .border_l_1()
                .border_color(color(theme::BORDER))
                .child(kit::scrolls("side", &self.side_scroll, panel))
        });
        let body = div()
            .size_full()
            .flex()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .p_4()
                    .flex()
                    .flex_col()
                    .child(self.bar(cx))
                    .child(div().flex_1().min_h_0().child(days))
                    .child(grid::legend()),
            )
            .children(side)
            .children(self.listed(cx))
            .children(self.over(window, cx));
        kit::page(header, body)
    }
}
