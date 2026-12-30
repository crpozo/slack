//! How a meeting repeats: the usual choices, or one's own (every so many days, weeks or
//! months, on some days of the week), and when it ends. The web's `RepeatFields.tsx`.

use gpui::{
    AnyElement, AppContext as _, Context, Div, Entity, FontWeight, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, px,
};
use gpui_base::input::{Input, InputEvent, InputState};
use slack_core::apps::recurrence::{
    self, Frequency, MAX_COUNT, MAX_DAYS, MAX_INTERVAL, MIN_COUNT, Preset, Rule, WEEKDAYS,
};
use slack_core::dates::{add_days, day_of_week};
use time::Date;

use crate::assets::{Icon, icon};
use crate::theme::{self, color};
use crate::ui::kit::{self, DateField, DatePicked, Picked, Select};
use crate::ui::tip;

const UNITS: [(Frequency, [&str; 2]); 3] = [
    (Frequency::Daily, ["day", "days"]),
    (Frequency::Weekly, ["week", "weeks"]),
    (Frequency::Monthly, ["month", "months"]),
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Ends {
    Never,
    On,
    After,
}

/// A view: keep the entity and draw it as a child.
pub struct Repeat {
    /// The date of the first meeting: the days are its.
    first: Date,
    rule: Option<Rule>,
    /// What was chosen: a rule of one's own may be like one of the usual.
    preset: Preset,
    presets: Entity<Select>,
    units: Entity<Select>,
    interval: Entity<InputState>,
    count: Entity<InputState>,
    until: Entity<DateField>,
    _subscriptions: [Subscription; 5],
}

fn preset_names(first: Date) -> Vec<(String, SharedString)> {
    let all = Preset::ALL.into_iter().enumerate();
    all.map(|(ix, preset)| (ix.to_string(), preset.label(first).into()))
        .collect()
}

fn place_of(preset: Preset) -> String {
    let at = Preset::ALL.iter().position(|it| *it == preset);
    at.unwrap_or_default().to_string()
}

fn unit_names(interval: u32) -> Vec<(String, SharedString)> {
    let all = UNITS.iter().enumerate();
    all.map(|(ix, (_, names))| (ix.to_string(), names[usize::from(interval != 1)].into()))
        .collect()
}

/// A number between two; `least` if it isn't one.
fn number(text: &str, least: u32, most: u32) -> u32 {
    text.trim().parse().unwrap_or(least).clamp(least, most)
}

impl Repeat {
    pub fn new(
        first: Date,
        rule: Option<Rule>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let preset = Preset::of(rule.as_ref(), first);
        let presets = cx.new(|_| Select::new(preset_names(first), place_of(preset)));
        let units = cx.new(|_| Select::new(unit_names(1), "0"));
        let interval = kit::input("1", "1", window, cx);
        let count = kit::input("10", "10", window, cx);
        let until = cx.new(|_| DateField::new(None, false));
        let _subscriptions = [
            cx.subscribe_in(&presets, window, |this, _, picked: &Picked, window, cx| {
                let at = picked.0.parse::<usize>().unwrap_or_default();
                let preset = Preset::ALL.get(at).copied().unwrap_or(Preset::Never);
                this.choose(preset, window, cx);
            }),
            cx.subscribe_in(&units, window, |this, _, picked: &Picked, window, cx| {
                let at = picked.0.parse::<usize>().unwrap_or_default();
                let freq = UNITS.get(at).map_or(Frequency::Daily, |(freq, _)| *freq);
                this.change(cx, |rule, first| {
                    rule.freq = freq;
                    match freq {
                        Frequency::Weekly => rule.follow(first, false),
                        _ => rule.by_weekday.clear(),
                    }
                });
                this.show(window, cx);
            }),
            cx.subscribe_in(
                &interval,
                window,
                |this, input, event: &InputEvent, window, cx| match event {
                    InputEvent::Change => {
                        let every = number(&input.read(cx).value(), 1, MAX_INTERVAL);
                        this.change(cx, |rule, _| rule.interval = every);
                        this.units
                            .update(cx, |select, cx| select.set_options(unit_names(every), cx));
                    }
                    InputEvent::Blur => this.show(window, cx),
                    _ => {}
                },
            ),
            cx.subscribe_in(
                &count,
                window,
                |this, input, event: &InputEvent, window, cx| match event {
                    InputEvent::Change => {
                        let times = number(&input.read(cx).value(), MIN_COUNT, MAX_COUNT);
                        this.change(cx, |rule, _| rule.count = Some(times));
                    }
                    InputEvent::Blur => this.show(window, cx),
                    _ => {}
                },
            ),
            cx.subscribe_in(
                &until,
                window,
                |this, _, picked: &DatePicked, window, cx| {
                    let Some(date) = picked.0 else { return };
                    this.change(cx, |rule, first| {
                        rule.until = Some(date.clamp(first, add_days(first, MAX_DAYS)));
                    });
                    this.show(window, cx);
                },
            ),
        ];
        let mut this = Self {
            first,
            rule,
            preset,
            presets,
            units,
            interval,
            count,
            until,
            _subscriptions,
        };
        this.show(window, cx);
        this
    }

    pub fn rule(&self) -> Option<&Rule> {
        self.rule.as_ref()
    }

    /// The first meeting is on another day.
    pub fn set_first(&mut self, first: Date, cx: &mut Context<Self>) {
        if self.first == first {
            return;
        }
        self.first = first;
        self.presets
            .update(cx, |select, cx| select.set_options(preset_names(first), cx));
        let alone = self.preset == Preset::Weekly;
        self.change(cx, |rule, first| rule.follow(first, alone));
    }

    fn change(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut Rule, Date)) {
        if let Some(rule) = &mut self.rule {
            change(rule, self.first);
        }
        cx.notify();
    }

    fn choose(&mut self, preset: Preset, window: &mut Window, cx: &mut Context<Self>) {
        self.preset = preset;
        // One's own starts from what there was.
        if preset != Preset::Custom || self.rule.is_none() {
            self.rule = preset.rule(self.first, self.rule.as_ref());
        }
        self.show(window, cx);
        cx.notify();
    }

    /// Puts the rule in the fields.
    fn show(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(rule) = &self.rule else { return };
        let (every, count, until) = (rule.interval, rule.count, rule.until);
        let unit = UNITS.iter().position(|(freq, _)| *freq == rule.freq);
        self.units.update(cx, |select, cx| {
            select.set_options(unit_names(every), cx);
            select.set(unit.unwrap_or_default().to_string(), cx);
        });
        let numbers = [(&self.interval, Some(every)), (&self.count, count)];
        for (input, value) in numbers {
            let text = value.map(|value| value.to_string());
            let shown = input.read(cx).value();
            if let Some(text) = text.filter(|text| shown != text.as_str()) {
                input.update(cx, |input, cx| input.set_value(text, window, cx));
            }
        }
        if until.is_some() {
            self.until.update(cx, |field, cx| field.set(until, cx));
        }
    }

    fn ends(&self) -> Ends {
        match &self.rule {
            Some(rule) if rule.until.is_some() => Ends::On,
            Some(rule) if rule.count.is_some() => Ends::After,
            _ => Ends::Never,
        }
    }

    fn end(&mut self, ends: Ends, window: &mut Window, cx: &mut Context<Self>) {
        if self.ends() == ends {
            return;
        }
        self.change(cx, |rule, first| {
            rule.until = (ends == Ends::On).then(|| add_days(first, 90));
            rule.count = (ends == Ends::After).then_some(10);
        });
        self.show(window, cx);
    }

    fn toggle_day(&mut self, day: u8, cx: &mut Context<Self>) {
        self.change(cx, |rule, first| {
            let days = &mut rule.by_weekday;
            match days.iter().position(|it| *it == day) {
                // The first meeting's stays.
                Some(_) if day == day_of_week(first) => {}
                Some(at) => {
                    days.remove(at);
                }
                None => {
                    days.push(day);
                    days.sort_unstable();
                }
            }
        });
    }

    // --- Drawing -------------------------------------------------------------------------

    fn weekdays(&self, rule: &Rule, cx: &Context<Self>) -> Div {
        let own = day_of_week(self.first);
        let days = (0_u8..).zip(WEEKDAYS).map(|(day, name)| {
            let says = match day == own {
                true => format!("{name} (the first meeting's day)"),
                false => name.to_owned(),
            };
            let round = div()
                .id(name)
                .size(px(32.))
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .cursor_pointer()
                .text_size(px(12.))
                .font_weight(FontWeight::SEMIBOLD)
                .tooltip(tip(says.into()))
                .child(&name[..1])
                .on_click(cx.listener(move |this, _, _, cx| this.toggle_day(day, cx)));
            match rule.by_weekday.contains(&day) {
                true => round
                    .bg(color(theme::PRIMARY))
                    .text_color(color(theme::ON_ACCENT)),
                false => round
                    .bg(color(theme::BACKGROUND))
                    .text_color(color(theme::MUTED))
                    .hover(|s| s.bg(color(theme::HOVER))),
            }
        });
        div().flex().gap_1().children(days)
    }

    /// Every so many, and on which days.
    fn own(&self, rule: &Rule, cx: &Context<Self>) -> Div {
        let day = recurrence::ordinal(self.first.day());
        let skips = format!("On the {day}; months without that day are skipped.");
        kit::card()
            .p_3()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child("Every")
                    .child(kit::boxed().w(px(70.)).child(Input::new(&self.interval)))
                    .child(div().w(px(130.)).child(self.units.clone())),
            )
            .children((rule.freq == Frequency::Weekly).then(|| self.weekdays(rule, cx)))
            .children((rule.freq == Frequency::Monthly).then(|| kit::small(skips)))
    }

    fn endings(&self, rule: &Rule, cx: &Context<Self>) -> Div {
        let ends = self.ends();
        let choice = |id: &'static str, value: Ends, label: &'static str| {
            radio(id, ends == value, label)
                .on_click(cx.listener(move |this, _, window, cx| this.end(value, window, cx)))
        };
        let on = (ends == Ends::On).then(|| div().w(px(190.)).child(self.until.clone()));
        let after = (ends == Ends::After).then(|| {
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(kit::boxed().w(px(70.)).child(Input::new(&self.count)))
                .child("meetings")
        });
        let choices = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_x_4()
            .gap_y_2()
            .child(choice("never", Ends::Never, "Never"))
            .child(choice("on", Ends::On, "On"))
            .children(on)
            .child(choice("after", Ends::After, "After"))
            .children(after);
        let said = recurrence::describe(rule, self.first);
        kit::field("Ends", choices).child(
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .child(icon(Icon::Repeat, 13.))
                .child(kit::small(said)),
        )
    }
}

fn radio(id: &'static str, on: bool, label: &'static str) -> Stateful<Div> {
    let edge = if on { theme::ACCENT } else { theme::MUTED };
    let dot = on.then(|| {
        div()
            .size(px(8.))
            .rounded_full()
            .bg(color(theme::ACCENT))
            .into_any_element()
    });
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(6.))
        .cursor_pointer()
        .child(
            div()
                .flex_none()
                .size(px(16.))
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .border_1()
                .border_color(color(edge))
                .children(dot),
        )
        .child(label)
}

impl Render for Repeat {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let rule = self.rule.as_ref();
        let own = rule.filter(|_| self.preset == Preset::Custom);
        let own: Option<AnyElement> = own.map(|rule| self.own(rule, cx).into_any_element());
        let endings = rule.map(|rule| self.endings(rule, cx));
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(kit::field("Repeat", self.presets.clone()))
            .children(own)
            .children(endings)
    }
}
