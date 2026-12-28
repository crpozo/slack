//! The days: a month in weeks, or the hours of a week or of one day. The web draws them with
//! FullCalendar; this is what it shows, from its settings there.

use std::collections::HashSet;

use gpui::{
    AnyElement, ClickEvent, Context, Div, ElementId, FontWeight, InteractiveElement as _,
    IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement as _,
    Pixels, Point, Rgba, SharedString, Stateful, StatefulInteractiveElement as _, Styled as _,
    Window, canvas, div, px, relative, rgb,
};
use slack_core::apps::calendar::{Event, Kind, Place, Whose, columns, each_day, lanes};
use slack_core::dates::{add_days, day_of_week, days_between, now_ms};
use time::{Date, Time};

use super::Calendar;
use super::form::Start;
use super::local::{self, HALF_HOUR};
use crate::assets::Icon;
use crate::theme::{self, color, tint};
use crate::ui::kit;

/// How tall an hour is.
pub(super) const HOUR: f32 = 72.;
const SLOT: f32 = HOUR / 2.;
/// The hours that show, in halves: from six in the morning to ten at night.
const OPENS: usize = 6;
const SLOTS: usize = 32;
/// The hours at the left.
const AXIS: f32 = 64.;
/// A short meeting is drawn at least as tall as this, and under this in one line.
const SHORTEST: f32 = 15.;
const ONE_LINE: i32 = 30;
/// A line of a day: an event, or how many more there are.
const LANE: f32 = 22.;
/// Of a day, at most these; the rest are listed apart.
const MOST: usize = 3;
/// The number of a day.
const NUMBER: f32 = 26.;
const STATES: u32 = 0x6366f1;
const CITY: u32 = 0xd97706;

/// What the mouse is choosing: where it started and where it is.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Selecting {
    Days(Date, Date),
    /// Of each day, the half hour.
    Hours((Date, usize), (Date, usize)),
}

/// An event and the days it is drawn on.
struct Shown {
    event: Event,
    first: Date,
    last: Date,
}

/// When a half hour starts.
fn slot_time(slot: usize) -> Time {
    let hour = u8::try_from(OPENS + slot / 2).unwrap_or(0);
    let minute = if slot % 2 == 0 { 0 } else { 30 };
    Time::from_hms(hour, minute, 0).unwrap_or(Time::MIDNIGHT)
}

/// The colour of an event and of what is written on it.
fn paint(event: &Event) -> (Rgba, Rgba) {
    match event.kind {
        Kind::Meeting => (color(theme::PRIMARY), color(theme::ON_ACCENT)),
        Kind::Vacation if event.is_pending() => (tint(theme::ONLINE, 0.2), color(theme::TEXT)),
        Kind::Vacation => (color(theme::ONLINE), color(theme::ON_COLOR)),
        Kind::Holiday => match Whose::of(&event.event_id) {
            Some(Whose::States) => (rgb(STATES), rgb(0xffffff)),
            Some(Whose::City) => (rgb(CITY), rgb(0xffffff)),
            Some(Whose::Ecuador) | None => (color(theme::DANGER), color(theme::ON_COLOR)),
        },
    }
}

pub(super) fn legend() -> Div {
    let square = || div().flex_none().size(px(10.)).rounded(px(2.));
    let pending = square()
        .border_1()
        .border_dashed()
        .border_color(color(theme::ONLINE))
        .bg(tint(theme::ONLINE, 0.25));
    let items = [
        (square().bg(color(theme::PRIMARY)), "Meeting"),
        (square().bg(color(theme::ONLINE)), "Vacation"),
        (pending, "Pending"),
        (square().bg(color(theme::DANGER)), "Holiday (Ecuador)"),
        (square().bg(rgb(CITY)), "Local holiday (city)"),
        (square().bg(rgb(STATES)), "US holiday"),
    ];
    let items = items.map(|(square, name)| {
        div()
            .flex()
            .items_center()
            .gap(px(6.))
            .child(square)
            .child(kit::small(name))
    });
    div()
        .flex_none()
        .pt_2()
        .flex()
        .flex_wrap()
        .gap_x_4()
        .gap_y_1()
        .children(items)
}

/// The frame both have: the names of the days above, and what scrolls.
fn frame(names: impl IntoElement, body: impl IntoElement) -> Div {
    div()
        .size_full()
        .flex()
        .flex_col()
        .overflow_hidden()
        .rounded(px(12.))
        .border_1()
        .border_color(color(theme::BORDER))
        .child(names)
        .child(div().flex_1().min_h_0().child(body))
}

fn day_name(name: String, today: bool) -> Div {
    let name = div()
        .flex_1()
        .min_w_0()
        .py(px(5.))
        .text_center()
        .truncate()
        .font_weight(FontWeight::MEDIUM)
        .child(name);
    match today {
        true => name.font_weight(FontWeight::BOLD),
        false => name.text_color(color(theme::MUTED)),
    }
}

impl Calendar {
    /// What there is on these days, in the order it is drawn.
    fn shown(&self, first: Date, last: Date) -> Vec<Shown> {
        // This computer may be some hours away from the company.
        let events = self.book.between(add_days(first, -1), add_days(last, 1));
        let shown = events.into_iter().map(|event| {
            let (first, last) = local::days_of(&event);
            Shown { event, first, last }
        });
        shown
            .filter(|it| it.first <= last && it.last >= first)
            .collect()
    }

    // --- Choosing days or hours --------------------------------------------------------------

    fn choose(&mut self, selecting: Selecting, cx: &mut Context<Self>) {
        self.selecting = Some(selecting);
        cx.notify();
    }

    fn stop_choosing(&mut self, cx: &mut Context<Self>) {
        if self.selecting.take().is_some() {
            cx.notify();
        }
    }

    /// The mouse goes on with the button down. `to`: where it is now.
    fn go_on(&mut self, to: Selecting, dragging: bool, cx: &mut Context<Self>) {
        let now = match (self.selecting, to) {
            (None, _) => return,
            // It was let go somewhere else.
            _ if !dragging => return self.stop_choosing(cx),
            (Some(Selecting::Days(from, _)), Selecting::Days(to, _)) => Selecting::Days(from, to),
            (Some(Selecting::Hours(from, _)), Selecting::Hours(to, _)) => {
                Selecting::Hours(from, to)
            }
            _ => return,
        };
        if self.selecting != Some(now) {
            self.choose(now, cx);
        }
    }

    /// The mouse was let go: a new event, on what it chose.
    fn chosen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let start = match self.selecting.take() {
            None => return,
            Some(Selecting::Days(a, b)) => Start {
                kind: Kind::Meeting,
                direct: false,
                first: a.min(b),
                last: a.max(b),
                all_day: true,
                hours: None,
            },
            Some(Selecting::Hours(a, b)) => {
                let (from, to) = (a.min(b), a.max(b));
                let start = local::moment(from.0, slot_time(from.1));
                let end = local::moment(to.0, slot_time(to.1 + 1));
                Start {
                    kind: Kind::Meeting,
                    direct: false,
                    first: from.0,
                    last: to.0,
                    all_day: false,
                    hours: Some((start, end)),
                }
            }
        };
        self.open_form(start, window, cx);
    }

    /// The half hour of a point of the week.
    fn slot_at(&self, at: Point<Pixels>) -> Option<(Date, usize)> {
        let (first, last) = self.dates();
        let days = days_between(first, last) + 1;
        let area = self.hours_at.get();
        if area.size.width <= px(0.) {
            return None;
        }
        let across = f32::from(at.x - area.left()) / f32::from(area.size.width);
        let down = f32::from(at.y - area.top()) / SLOT;
        let day = ((across.max(0.) * days as f32) as i64).min(days - 1);
        let slot = (down.max(0.) as usize).min(SLOTS - 1);
        Some((add_days(first, day), slot))
    }

    // --- An event ----------------------------------------------------------------------------

    /// It opens with a click, unless nobody wrote it down.
    fn chip(&self, event: &Event, id: impl Into<ElementId>, cx: &Context<Self>) -> Stateful<Div> {
        let (fill, text) = paint(event);
        let chip = div()
            .id(id)
            .overflow_hidden()
            .rounded(px(5.))
            .text_size(px(12.))
            .line_height(px(15.))
            .bg(fill)
            .text_color(text);
        let chip = match event.is_pending() {
            true => chip
                .border_1()
                .border_dashed()
                .border_color(color(theme::ONLINE)),
            false => chip,
        };
        // While days are being chosen, the mouse is for them.
        let chip = match self.selecting {
            None => chip.block_mouse_except_scroll(),
            Some(_) => chip,
        };
        if event.kind == Kind::Holiday && Whose::of(&event.event_id).is_some() {
            return chip;
        }
        let key = event.key();
        chip.cursor_pointer().on_click(
            cx.listener(move |this, _: &ClickEvent, window, cx| this.open(&key, window, cx)),
        )
    }

    fn label(&self, event: &Event, cx: &Context<Self>) -> String {
        let owner = match event.kind {
            Kind::Vacation => self.host.name_of(event.owner(), cx),
            _ => String::new(),
        };
        event.label(&owner)
    }

    /// In one line: the hour it starts, if it has one, and what it is.
    fn line(&self, event: &Event, id: impl Into<ElementId>, cx: &Context<Self>) -> Stateful<Div> {
        let hour = (!local::is_whole(event)).then(|| {
            let time = local::short_clock(local::time_of(event.start_at));
            div().flex_none().child(time)
        });
        self.chip(event, id, cx)
            .w_full()
            .h(px(LANE - 2.))
            .px(px(5.))
            .flex()
            .items_center()
            .gap_1()
            .children(hour)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(self.label(event, cx)),
            )
    }

    /// The events of a row of days, from `top` down, and how tall the row has to be. `valid`:
    /// the days that are drawn; the row may have others.
    fn row(
        &self,
        days: &[Date],
        valid: (Date, Date),
        shown: &[&Shown],
        top: f32,
        cx: &Context<Self>,
    ) -> (Vec<AnyElement>, f32) {
        let count = days.len();
        let place = |date: Date| days.iter().position(|day| *day == date);
        let (mut here, mut spans) = (Vec::new(), Vec::new());
        for it in shown {
            let (Some(first), Some(last)) = (days.first(), days.last()) else {
                continue;
            };
            let from = place(it.first.max(valid.0).max(*first));
            let to = place(it.last.min(valid.1).min(*last));
            if let (Some(from), Some(to)) = (from, to)
                && from <= to
            {
                here.push(*it);
                spans.push((from, to + 1));
            }
        }
        let (bars, hidden) = lanes(&spans, count, MOST);
        let part = |n: usize| relative(n as f32 / count as f32);
        let mut lines = 0;
        let mut drawn = Vec::new();
        for (ix, bar) in bars.iter().enumerate() {
            lines = lines.max(bar.lane + 1);
            let line = self.line(&here[bar.ix].event, ("bar", ix), cx);
            drawn.push(
                div()
                    .absolute()
                    .top(px(top + LANE * bar.lane as f32))
                    .left(part(bar.from))
                    .w(part(bar.to - bar.from))
                    .px(px(2.))
                    .child(line)
                    .into_any_element(),
            );
        }
        for (ix, (date, count)) in days.iter().zip(&hidden).enumerate() {
            if *count == 0 {
                continue;
            }
            lines = MOST + 1;
            let date = *date;
            let more = div()
                .id(("more", ix))
                .px(px(5.))
                .h(px(LANE - 2.))
                .flex()
                .items_center()
                .rounded(px(5.))
                .cursor_pointer()
                .block_mouse_except_scroll()
                .text_size(px(12.))
                .font_weight(FontWeight::MEDIUM)
                .hover(|s| s.bg(color(theme::HOVER)))
                .child(format!("+{count} more"))
                .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                    this.more = Some((date, event.position()));
                    cx.notify();
                }));
            drawn.push(
                div()
                    .absolute()
                    .top(px(top + LANE * MOST as f32))
                    .left(part(ix))
                    .w(part(1))
                    .px(px(2.))
                    .child(more)
                    .into_any_element(),
            );
        }
        (drawn, top + LANE * lines as f32 + 4.)
    }

    /// The day whose events don't fit, with all of them.
    pub(super) fn listed(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let (date, at) = self.more?;
        let shown = self.shown(date, date);
        let rows = shown
            .iter()
            .enumerate()
            .map(|(ix, it)| self.line(&it.event, ("listed", ix), cx).flex_none());
        let close = kit::tool("close-more", Icon::Close, "Close").on_click(cx.listener(
            |this, _, _, cx| {
                this.more = None;
                cx.notify();
            },
        ));
        let content = div()
            .w(px(260.))
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .pl_2()
                    .flex()
                    .items_center()
                    .child(kit::strong(local::long(date)).flex_1())
                    .child(close),
            )
            .child(
                div()
                    .id("listed")
                    .max_h(px(320.))
                    .p_1()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .overflow_y_scroll()
                    .track_scroll(&self.more_scroll)
                    .children(rows),
            );
        let out = cx.listener(|this, _: &MouseDownEvent, _, cx| {
            this.more = None;
            cx.notify();
        });
        Some(kit::menu(at, content, out))
    }

    // --- Days ----------------------------------------------------------------------------------

    /// The colour under a day.
    fn ground(&self, date: Date, off: bool) -> Rgba {
        let chosen = match self.selecting {
            Some(Selecting::Days(a, b)) => (a.min(b)..=a.max(b)).contains(&date),
            _ => false,
        };
        match () {
            () if chosen => tint(theme::SKY, 0.3),
            () if off => tint(theme::DANGER, 0.08),
            () if date == local::today() => tint(theme::PRIMARY, 0.12),
            () => tint(theme::BACKGROUND, 0.),
        }
    }

    /// A whole day, to press on or go over with the mouse. `last`: of its row.
    fn cell(&self, date: Date, off: bool, last: bool, cx: &Context<Self>) -> Stateful<Div> {
        let id = usize::try_from(date.to_julian_day()).unwrap_or_default();
        let days = Selecting::Days(date, date);
        let cell = div()
            .id(("day", id))
            .flex_1()
            .min_w_0()
            .border_color(color(theme::BORDER))
            .bg(self.ground(date, off))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _: &MouseDownEvent, _, cx| this.choose(days, cx)),
            )
            .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, _, cx| {
                this.go_on(days, event.dragging(), cx)
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, window, cx| this.chosen(window, cx)),
            );
        if last { cell } else { cell.border_r_1() }
    }

    pub(super) fn draw_month(&self, cx: &Context<Self>) -> AnyElement {
        let valid = self.dates();
        let before = (i64::from(day_of_week(valid.0)) + 6) % 7;
        let monday = add_days(valid.0, -before);
        let shown = self.shown(valid.0, valid.1);
        let shown: Vec<&Shown> = shown.iter().collect();
        let off = self.book.days_off(valid.0, valid.1);
        let weeks = days_between(monday, valid.1) / 7 + 1;
        let rows = (0..weeks).map(|week| {
            let first = add_days(monday, week * 7);
            let days: Vec<Date> = each_day(first, add_days(first, 6)).collect();
            self.week_of_month(&days, valid, &shown, &off, week + 1 == weeks, cx)
        });
        let names = each_day(monday, add_days(monday, 6));
        let names = names.map(|date| day_name(local::heading(date, false), false));
        let names = div()
            .flex_none()
            .flex()
            .border_b_1()
            .border_color(color(theme::BORDER))
            .children(names);
        let rows = div()
            .min_h_full()
            .flex()
            .flex_col()
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _, cx| this.stop_choosing(cx)),
            )
            .children(rows);
        frame(names, kit::scrolls("month", &self.month_scroll, rows)).into_any_element()
    }

    fn week_of_month(
        &self,
        days: &[Date],
        valid: (Date, Date),
        shown: &[&Shown],
        off: &HashSet<Date>,
        last: bool,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let (events, height) = self.row(days, valid, shown, NUMBER, cx);
        let today = local::today();
        let cells = days.iter().enumerate().map(|(ix, date)| {
            let ends = ix + 1 == days.len();
            // The days of the months around it are left blank.
            if !(valid.0..=valid.1).contains(date) {
                let blank = div()
                    .flex_1()
                    .min_w_0()
                    .border_color(color(theme::BORDER))
                    .bg(color(theme::SIDEBAR));
                let blank = if ends { blank } else { blank.border_r_1() };
                return blank.into_any_element();
            }
            let number = div()
                .px_2()
                .pt_1()
                .text_right()
                .text_size(px(13.))
                .font_weight(FontWeight::MEDIUM)
                .child(date.day().to_string());
            let number = match *date == today {
                true => number.font_weight(FontWeight::BOLD),
                false => number.text_color(color(theme::MUTED)),
            };
            self.cell(*date, off.contains(date), ends, cx)
                .child(number)
                .into_any_element()
        });
        let id = days.first().map_or(0, |date| date.to_julian_day());
        let row = div()
            .id(("week", usize::try_from(id).unwrap_or_default()))
            .relative()
            .flex_1()
            .min_h(px(height.max(88.)))
            .flex()
            .border_color(color(theme::BORDER))
            .children(cells)
            .children(events);
        if last { row } else { row.border_b_1() }
    }

    // --- Hours ---------------------------------------------------------------------------------

    pub(super) fn draw_hours(&self, cx: &Context<Self>) -> AnyElement {
        let (first, last) = self.dates();
        let days: Vec<Date> = each_day(first, last).collect();
        let off = self.book.days_off(first, last);
        let shown = self.shown(first, last);
        let (whole, timed): (Vec<&Shown>, Vec<&Shown>) =
            shown.iter().partition(|it| local::is_whole(&it.event));
        let today = local::today();

        let axis = || {
            div()
                .flex_none()
                .w(px(AXIS))
                .border_r_1()
                .border_color(color(theme::BORDER))
        };
        let names = days.iter().map(|date| {
            let name = match days.len() {
                1 => date.weekday().to_string(),
                _ => local::heading(*date, true),
            };
            day_name(name, *date == today)
        });
        let (events, height) = self.row(&days, (first, last), &whole, 4., cx);
        let cells = days
            .iter()
            .enumerate()
            .map(|(ix, date)| self.cell(*date, off.contains(date), ix + 1 == days.len(), cx));
        let above = div()
            .flex_none()
            .flex()
            .flex_col()
            .border_b_1()
            .border_color(color(theme::BORDER))
            .child(
                div()
                    .flex()
                    .border_b_1()
                    .border_color(color(theme::BORDER))
                    .child(axis())
                    .children(names),
            )
            .child(
                div()
                    .flex()
                    .child(
                        axis()
                            .pr_2()
                            .pt(px(5.))
                            .text_right()
                            .child(kit::small("all-day")),
                    )
                    .child(
                        div()
                            .id("whole-days")
                            .relative()
                            .flex_1()
                            .min_w_0()
                            .min_h(px(height.max(32.)))
                            .flex()
                            .on_mouse_up_out(
                                MouseButton::Left,
                                cx.listener(|this, _: &MouseUpEvent, _, cx| {
                                    if matches!(this.selecting, Some(Selecting::Days(..))) {
                                        this.stop_choosing(cx);
                                    }
                                }),
                            )
                            .children(cells)
                            .children(events),
                    ),
            );

        let lines = (0..SLOTS).map(|slot| {
            let line = div()
                .absolute()
                .top(px(slot as f32 * SLOT))
                .left_0()
                .right_0()
                .h(px(0.))
                .border_t_1()
                .border_color(color(theme::BORDER));
            match slot {
                0 => line.border_color(tint(theme::BORDER, 0.)),
                _ if slot % 2 == 0 => line,
                _ => line.left(px(AXIS)).border_dashed(),
            }
        });
        let labels = (0..SLOTS).step_by(2).map(|slot| {
            div()
                .absolute()
                .top(px(slot as f32 * SLOT + 2.))
                .right_2()
                .child(kit::small(local::short_clock(slot_time(slot))))
        });
        let columns = days.iter().enumerate().map(|(ix, date)| {
            let column = self.column(*date, &timed, off.contains(date), cx);
            let ends = ix + 1 == days.len();
            if ends { column } else { column.border_r_1() }
        });
        let at = self.hours_at.clone();
        let hours = div()
            .id("columns")
            .relative()
            .flex_1()
            .min_w_0()
            .flex()
            .child(
                canvas(move |bounds, _, _| at.set(bounds), |_, (), _, _| {})
                    .absolute()
                    .size_full(),
            )
            .children(columns)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, _, cx| {
                    if let Some(at) = this.slot_at(event.position) {
                        this.choose(Selecting::Hours(at, at), cx);
                    }
                }),
            )
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                if this.selecting.is_some()
                    && let Some(at) = this.slot_at(event.position)
                {
                    this.go_on(Selecting::Hours(at, at), event.dragging(), cx);
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, window, cx| this.chosen(window, cx)),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _, cx| {
                    if matches!(this.selecting, Some(Selecting::Hours(..))) {
                        this.stop_choosing(cx);
                    }
                }),
            );
        let body = div()
            .relative()
            .h(px(SLOTS as f32 * SLOT))
            .flex()
            .children(lines)
            .child(axis().relative().children(labels))
            .child(hours);
        frame(above, kit::scrolls("hours", &self.hours_scroll, body)).into_any_element()
    }

    /// The hours of a day.
    fn column(&self, date: Date, timed: &[&Shown], off: bool, cx: &Context<Self>) -> Stateful<Div> {
        let opens = local::moment(date, slot_time(0));
        let closes = local::moment(date, slot_time(SLOTS));
        let down = |at: i64| (at - opens) as f32 / HALF_HOUR as f32 * SLOT;
        let (mut here, mut spans) = (Vec::new(), Vec::new());
        for it in timed {
            let (start, end) = (it.event.start_at.max(opens), it.event.end_at.min(closes));
            if end > start {
                let top = down(start);
                let bottom = down(end).max(top + SHORTEST);
                here.push(&it.event);
                spans.push((top.round() as i32, bottom.round() as i32));
            }
        }
        let places = columns(&spans);
        let mut order: Vec<usize> = (0..here.len()).collect();
        order.sort_by_key(|ix| places[*ix].depth);
        let events = order
            .into_iter()
            .map(|ix| self.block(here[ix], ix, spans[ix], places[ix], cx));

        let now = now_ms();
        let line = (date == local::today() && (opens..closes).contains(&now)).then(|| {
            div()
                .absolute()
                .top(px(down(now) - 1.))
                .left_0()
                .right_0()
                .h(px(2.))
                .bg(color(theme::DANGER))
        });
        let id = usize::try_from(date.to_julian_day()).unwrap_or_default();
        // The days chosen above don't colour the hours under them.
        let ground = match () {
            () if off => tint(theme::DANGER, 0.08),
            () if date == local::today() => tint(theme::PRIMARY, 0.12),
            () => tint(theme::BACKGROUND, 0.),
        };
        div()
            .id(("column", id))
            .relative()
            .flex_1()
            .min_w_0()
            .border_color(color(theme::BORDER))
            .bg(ground)
            .children(self.choosing(date))
            .children(events)
            .children(line)
    }

    /// The hours of a day that the mouse is choosing.
    fn choosing(&self, date: Date) -> Option<Div> {
        let Some(Selecting::Hours(a, b)) = self.selecting else {
            return None;
        };
        let (from, to) = (a.min(b), a.max(b));
        if !(from.0..=to.0).contains(&date) {
            return None;
        }
        let top = if date == from.0 { from.1 } else { 0 };
        let bottom = if date == to.0 { to.1 + 1 } else { SLOTS };
        let says = (date == from.0).then(|| {
            let (start, end) = (slot_time(from.1), slot_time(to.1 + 1));
            let (start, end) = (local::short_clock(start), local::short_clock(end));
            SharedString::from(format!("{start} - {end}"))
        });
        Some(
            div()
                .absolute()
                .left_0()
                .right_0()
                .top(px(top as f32 * SLOT))
                .h(px(bottom.saturating_sub(top) as f32 * SLOT))
                .px(px(5.))
                .py(px(2.))
                .rounded(px(5.))
                .bg(tint(theme::SKY, 0.3))
                .text_size(px(11.))
                .children(says),
        )
    }

    /// A meeting on its hours.
    fn block(
        &self,
        event: &Event,
        ix: usize,
        (top, bottom): (i32, i32),
        place: Place,
        cx: &Context<Self>,
    ) -> Div {
        let height = bottom - top;
        let (hours, label) = (
            local::hours(event.start_at, event.end_at),
            self.label(event, cx),
        );
        let chip = self
            .chip(event, ("event", ix), cx)
            .size_full()
            // What sets it apart from the one under it.
            .border_1()
            .border_color(color(theme::BACKGROUND))
            .px(px(4.));
        let chip = match height < ONE_LINE {
            true => chip
                .text_size(px(11.))
                .line_height(px((height - 3) as f32))
                .whitespace_nowrap()
                .child(format!("{hours} - {label}")),
            false => chip
                .py(px(1.))
                .child(div().text_size(px(11.)).child(hours))
                .child(div().font_weight(FontWeight::SEMIBOLD).child(label)),
        };
        div()
            .absolute()
            .top(px(top as f32))
            .h(px((height - 1) as f32))
            .left(relative(place.left))
            .w(relative(place.right - place.left))
            .child(chip)
    }
}
