//! An hour of the day: written as one likes, or chosen from a list of half hours. A view, like
//! the kit's `Select`. And a date with two of them: when a meeting is.

use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, AppContext as _, Bounds, Context, Div, Entity, EventEmitter,
    InteractiveElement as _, IntoElement, MouseDownEvent, ParentElement as _, Pixels, Render,
    ScrollHandle, StatefulInteractiveElement as _, Styled as _, Subscription, Window, canvas, div,
    point, px,
};
use gpui_base::input::{Input, InputEvent, InputState};
use slack_core::dates::{clock, company_date};
use time::{Date, Time};

use super::local;
use crate::assets::Icon;
use crate::theme::{self, color, tint};
use crate::ui::kit::{self, DateField};

pub struct TimePicked;

pub struct TimeField {
    input: Entity<InputState>,
    /// The last one that could be read.
    value: Time,
    open: bool,
    /// When a click outside closed the list: it may have been on the clock itself.
    closed: Option<Instant>,
    at: Rc<Cell<Bounds<Pixels>>>,
    scroll: ScrollHandle,
    _typing: Subscription,
}

impl EventEmitter<TimePicked> for TimeField {}

impl TimeField {
    pub fn new(value: Time, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = kit::input("9:00 AM", &clock(value), window, cx);
        let _typing =
            cx.subscribe_in(
                &input,
                window,
                |this, _, event: &InputEvent, window, cx| match event {
                    InputEvent::Change => {
                        if let Some(value) = this.value(cx).filter(|value| *value != this.value) {
                            this.value = value;
                            cx.emit(TimePicked);
                        }
                    }
                    // As all of them are written. What can't be read stays, to be put right.
                    InputEvent::Blur | InputEvent::PressEnter { .. } => {
                        if this.value(cx).is_some() {
                            this.set(this.value, window, cx);
                        }
                    }
                    _ => {}
                },
            );
        Self {
            input,
            value,
            open: false,
            closed: None,
            at: Rc::default(),
            scroll: ScrollHandle::new(),
            _typing,
        }
    }

    /// `None`: what is written isn't an hour.
    pub fn value(&self, cx: &App) -> Option<Time> {
        local::read_time(&self.input.read(cx).value())
    }

    /// Without saying so to who listens.
    pub fn set(&mut self, value: Time, window: &mut Window, cx: &mut Context<Self>) {
        self.value = value;
        let text = clock(value);
        if self.input.read(cx).value() != text.as_str() {
            self.input
                .update(cx, |input, cx| input.set_value(text, window, cx));
        }
        cx.notify();
    }

    fn toggle(&mut self, cx: &mut Context<Self>) {
        let just_closed = self.closed.take();
        self.open = just_closed.is_none_or(|at| at.elapsed() > Duration::from_millis(300));
        if self.open {
            let half_hours = usize::from(self.value.hour()) * 2;
            self.scroll.scroll_to_top_of_item(half_hours);
        }
        cx.notify();
    }

    fn list(&self, cx: &Context<Self>) -> AnyElement {
        let rows = (0..48_u8).filter_map(|n| {
            let time = Time::from_hms(n / 2, n % 2 * 30, 0).ok()?;
            let row = div()
                .id(("time", usize::from(n)))
                .flex_none()
                .px_2()
                .h(px(28.))
                .flex()
                .items_center()
                .rounded_md()
                .cursor_pointer()
                .child(clock(time))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.open = false;
                    this.set(time, window, cx);
                    cx.emit(TimePicked);
                }));
            Some(match time == self.value {
                true => row.bg(tint(theme::PRIMARY, 0.2)),
                false => row.hover(|s| s.bg(color(theme::HOVER))),
            })
        });
        let content = div()
            .id("times")
            .w(px(150.))
            .max_h(px(240.))
            .flex()
            .flex_col()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .children(rows);
        let below = self.at.get().bottom_left() + point(px(0.), px(4.));
        let out = cx.listener(|this, _: &MouseDownEvent, _, cx| {
            this.closed = Some(Instant::now());
            this.open = false;
            cx.notify();
        });
        kit::menu(below, content, out)
    }
}

impl Render for TimeField {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let at = self.at.clone();
        kit::boxed()
            .relative()
            .h(px(34.))
            .py_0()
            .pr_1()
            .flex()
            .items_center()
            .child(
                canvas(move |bounds, _, _| at.set(bounds), |_, (), _, _| {})
                    .absolute()
                    .size_full(),
            )
            .child(div().flex_1().min_w_0().child(Input::new(&self.input)))
            .child(
                kit::tool("clock", Icon::Clock, "Choose the time")
                    .size(px(26.))
                    .on_click(cx.listener(|this, _, _, cx| this.toggle(cx))),
            )
            .children(self.open.then(|| self.list(cx)))
    }
}

/// A day, and from what hour to what hour of it, on this computer's clock.
pub struct Hours {
    pub date: Entity<DateField>,
    pub from: Entity<TimeField>,
    pub to: Entity<TimeField>,
}

impl Hours {
    pub fn new<V: 'static>(
        date: Date,
        (from, to): (Time, Time),
        window: &mut Window,
        cx: &mut Context<V>,
    ) -> Self {
        Self {
            date: cx.new(|_| DateField::new(Some(date), false)),
            from: cx.new(|cx| TimeField::new(from, window, cx)),
            to: cx.new(|cx| TimeField::new(to, window, cx)),
        }
    }

    /// The start changed: the end goes half an hour after it if it was left behind.
    pub fn follow(&self, window: &mut Window, cx: &mut App) {
        let (from, to) = (self.from.read(cx).value(cx), self.to.read(cx).value(cx));
        if let Some(from) = from.filter(|from| to.is_none_or(|to| *from >= to)) {
            let to = local::after(from, 30);
            self.to.update(cx, |field, cx| field.set(to, window, cx));
        }
    }

    /// The date it starts on in the company, which counts the days of a series.
    pub fn first_day(&self, cx: &App) -> Date {
        let date = self.date.read(cx).value().unwrap_or_else(local::today);
        match self.from.read(cx).value(cx) {
            Some(from) => company_date(local::moment(date, from)),
            None => date,
        }
    }

    /// From when to when, or what is wrong with it.
    pub fn read(&self, cx: &App) -> Result<(i64, i64), String> {
        let date = self.date.read(cx).value();
        let (from, to) = (self.from.read(cx).value(cx), self.to.read(cx).value(cx));
        let (Some(date), Some(from), Some(to)) = (date, from, to) else {
            return Err("Pick a date and times.".into());
        };
        let (start, end) = (local::moment(date, from), local::moment(date, to));
        match end > start {
            true => Ok((start, end)),
            false => Err("The meeting must end after it starts.".into()),
        }
    }

    pub fn draw(&self) -> Div {
        let half = |label: &'static str, field: &Entity<TimeField>| {
            kit::field(label, field.clone()).flex_1().min_w_0()
        };
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(kit::field("Date", self.date.clone()))
            .child(
                div()
                    .flex()
                    .gap_3()
                    .child(half("From", &self.from))
                    .child(half("To", &self.to)),
            )
    }
}
