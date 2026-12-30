//! The hours of a channel: who did what each day. The web's `TimeLogModal`, in Spanish as
//! the team and its contractors write. Admins see and set what an hour of each one costs; the
//! client of the project sees everyone's hours and what they are billed, and changes nothing.

use std::collections::HashMap;

use gpui::{
    AnyElement, App, AppContext as _, Context, Div, Entity, EventEmitter, FontWeight,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, ScrollHandle, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, px,
};
use gpui_base::input::{Input, InputEvent, InputState};
use slack_core::api::ApiError;
use slack_core::apps::timelog::{
    self as rules, MAX_DESCRIPTION, Period, Rates, TimeEntry, Totals, cost_of, day_label,
    format_minutes, money,
};
use slack_core::model::{Channel, Role, UserProfile};

use super::form::keep_to;
use super::work::say;
use crate::apps::{AppEvent, Host};
use crate::assets::Icon;
use crate::chat::ChatEvent;
use crate::theme::{self, color};
use crate::ui::kit::{self, DateField};
use crate::ui::message::copyable;
use crate::ui::{avatar, tip};

const TEAM: [Period; 3] = [Period::Week, Period::Month, Period::All];
/// Entries drawn at once, and how many more each time.
const STEP: usize = 200;

/// What an hour of someone's is worth.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Worth {
    /// To the company: only admins know it.
    Cost,
    /// To the client.
    Bill,
}

pub struct TimeLog {
    pub(super) host: Host,
    pub(super) channel_id: String,
    /// `None`: it hasn't come.
    pub(super) log: Option<rules::TimeLog>,
    error: Option<String>,
    /// Admins: what the client sees, and who that is, in the place of the team's.
    for_client: bool,
    period: Period,
    pub(super) client_period: Period,
    date: Entity<DateField>,
    duration: Entity<InputState>,
    description: Entity<InputState>,
    saving: bool,
    /// The client is being changed.
    pub(super) choosing: bool,
    rates: HashMap<(Worth, String), (Entity<RateField>, Subscription)>,
    pub(super) shown: usize,
    scroll: ScrollHandle,
    _subscriptions: [Subscription; 3],
}

impl EventEmitter<AppEvent> for TimeLog {}

impl crate::apps::Sheet for TimeLog {
    fn leaving(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.save_rates(window, cx);
        false
    }
}

impl TimeLog {
    pub fn new(
        host: Host,
        channel_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let duration = kit::input("Horas: 2, 2:30, 45m", "", window, cx);
        let description = kit::input("¿Qué hiciste? (tarea, avance, bloqueo)", "", window, cx);
        let _subscriptions = [
            cx.subscribe_in(
                &host.chat,
                window,
                |this, _, event, window, cx| match event {
                    ChatEvent::App(kind, event)
                        if kind == "time.updated"
                            && event["channelId"].as_str() == Some(this.channel_id.as_str()) =>
                    {
                        this.load(window, cx)
                    }
                    ChatEvent::Back => this.load(window, cx),
                    // Someone's name, or who is in the channel.
                    ChatEvent::Sidebar => cx.notify(),
                    _ => {}
                },
            ),
            cx.subscribe_in(
                &duration,
                window,
                |this, _, event, window, cx| match event {
                    InputEvent::PressEnter { .. } => this.submit(window, cx),
                    InputEvent::Change => cx.notify(),
                    _ => {}
                },
            ),
            cx.subscribe_in(
                &description,
                window,
                |this, input, event, window, cx| match event {
                    InputEvent::PressEnter { .. } => this.submit(window, cx),
                    InputEvent::Change => {
                        keep_to(input, MAX_DESCRIPTION, window, cx);
                        cx.notify();
                    }
                    _ => {}
                },
            ),
        ];
        duration.update(cx, |input, cx| input.focus(window, cx));
        let mut this = Self {
            host,
            channel_id,
            log: None,
            error: None,
            for_client: false,
            period: Period::Week,
            client_period: Period::Month,
            date: cx.new(|_| {
                let today = kit::today();
                DateField::new(Some(today), false).between(None, Some(today))
            }),
            duration,
            description,
            saving: false,
            choosing: false,
            rates: HashMap::new(),
            shown: STEP,
            scroll: ScrollHandle::new(),
            _subscriptions,
        };
        this.load(window, cx);
        this
    }

    // --- What is known -------------------------------------------------------------------

    pub(super) fn channel<'a>(&self, cx: &'a App) -> Option<&'a Channel> {
        self.host.chat.read(cx).store.channel(&self.channel_id)
    }

    fn person<'a>(&self, user_id: &str, cx: &'a App) -> Option<&'a UserProfile> {
        let mut everyone = self.host.chat.read(cx).store.users();
        everyone.find(|it| it.user_id == user_id)
    }

    /// Their name now, or the one they had if they are gone.
    pub(super) fn name_of(&self, user_id: &str, before: &str, cx: &App) -> String {
        match self.person(user_id, cx) {
            Some(_) => self.host.name_of(user_id, cx),
            None => before.to_owned(),
        }
    }

    pub(super) fn entries(&self, period: Period) -> Vec<&TimeEntry> {
        let entries = self.log.iter().flat_map(|log| &log.entries);
        let today = kit::today();
        entries.filter(|it| period.has(&it.date, today)).collect()
    }

    pub(super) fn rate(&self, worth: Worth, user_id: &str) -> Option<&Entity<RateField>> {
        let field = self.rates.get(&(worth, user_id.to_owned()));
        field.map(|(field, _)| field)
    }

    fn can_log(&self, cx: &App) -> bool {
        let reviews = self.log.as_ref().is_some_and(|log| log.client);
        !reviews && self.channel(cx).is_some_and(rules::can_log)
    }

    /// The minutes written, if all that is needed is there.
    fn ready(&self, cx: &App) -> Option<u32> {
        let minutes = rules::parse_duration(&self.duration.read(cx).value())?;
        let date = self.date.read(cx).value()?;
        let said = !self.description.read(cx).value().trim().is_empty();
        (said && date <= kit::today()).then_some(minutes)
    }

    // --- What is asked for ---------------------------------------------------------------

    pub(super) fn load(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (api, id) = (self.host.api.clone(), self.channel_id.clone());
        let asked = async move { api.time_log(&id).await };
        self.host
            .ask_in(asked, window, cx, |this, answer, window, cx| {
                match answer {
                    Ok(log) => {
                        this.log = Some(log);
                        this.error = None;
                        this.put_rates(window, cx);
                    }
                    Err(err) => this.error = Some(err.message),
                }
                cx.notify();
            });
    }

    /// Reads it all again after a change, or says why there was none.
    pub(super) fn changed(
        &mut self,
        answer: Result<(), ApiError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let done = answer.is_ok();
        match answer {
            Ok(()) => self.load(window, cx),
            Err(err) => say(&self.host, err.message, cx),
        }
        cx.notify();
        done
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(minutes), Some(date)) = (self.ready(cx), self.date.read(cx).value()) else {
            return;
        };
        if self.saving {
            return;
        }
        self.saving = true;
        cx.notify();
        let (api, id) = (self.host.api.clone(), self.channel_id.clone());
        let description = self.description.read(cx).value().trim().to_owned();
        let asked = async move { api.log_time(&id, date, minutes, &description).await };
        self.host
            .ask_in(asked, window, cx, |this, answer, window, cx| {
                this.saving = false;
                if this.changed(answer, window, cx) {
                    for input in [&this.duration, &this.description] {
                        input.update(cx, |input, cx| input.set_value("", window, cx));
                    }
                }
            });
    }

    fn delete(&mut self, date: &str, entry_id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let (api, id) = (self.host.api.clone(), self.channel_id.clone());
        let (date, entry_id) = (date.to_owned(), entry_id.to_owned());
        let asked = async move { api.delete_time(&id, &date, &entry_id).await };
        self.host
            .ask_in(asked, window, cx, |this, answer, window, cx| {
                this.changed(answer, window, cx);
            });
    }

    /// The fields of what each person's hour is worth, with what the server says.
    fn put_rates(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(log) = self.log.as_ref().filter(|_| self.host.is_admin(cx)) else {
            return;
        };
        let people = rules::totals(&log.entries, &Rates::new()).people;
        let mut wanted = Vec::with_capacity(people.len() * 2);
        for person in people {
            for (worth, rates) in [(Worth::Cost, &log.rates), (Worth::Bill, &log.bill_rates)] {
                let rate = rates.get(&person.user_id).copied().unwrap_or(0.);
                wanted.push((worth, person.user_id.clone(), rate));
            }
        }
        for (worth, user_id, rate) in wanted {
            let key = (worth, user_id);
            if let Some((field, _)) = self.rates.get(&key) {
                field.update(cx, |field, cx| field.put(rate, window, cx));
                continue;
            }
            let field = cx.new(|cx| RateField::new(worth, rate, window, cx));
            let user_id = key.1.clone();
            let saved = cx.subscribe_in(
                &field,
                window,
                move |this, _, event: &RateSet, window, cx| {
                    this.set_rate(worth, &user_id, event.0, window, cx);
                },
            );
            self.rates.insert(key, (field, saved));
        }
    }

    /// What was written in them and not saved: it closes.
    fn save_rates(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut unsaved = Vec::new();
        for ((worth, user_id), (field, _)) in &self.rates {
            if let Some(rate) = field.update(cx, |field, cx| field.unsaved(cx)) {
                unsaved.push((*worth, user_id.clone(), rate));
            }
        }
        for (worth, user_id, rate) in unsaved {
            self.set_rate(worth, &user_id, rate, window, cx);
        }
    }

    fn set_rate(
        &mut self,
        worth: Worth,
        user_id: &str,
        rate: f64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (api, id, who) = (
            self.host.api.clone(),
            self.channel_id.clone(),
            user_id.to_owned(),
        );
        let asked = async move {
            match worth {
                Worth::Cost => api.set_time_rate(&id, &who, rate).await,
                Worth::Bill => api.set_bill_rate(&id, &who, rate).await,
            }
        };
        let user_id = user_id.to_owned();
        self.host
            .ask_in(asked, window, cx, move |this, answer, window, cx| {
                if !this.changed(answer, window, cx)
                    && let Some(field) = this.rate(worth, &user_id).cloned()
                {
                    field.update(cx, |field, _| field.sent = None);
                }
            });
    }

    // --- Drawing -------------------------------------------------------------------------

    pub(super) fn periods(
        &self,
        id: &'static str,
        periods: &'static [Period],
        current: Period,
        pick: impl Fn(&mut Self, Period) + 'static,
        cx: &Context<Self>,
    ) -> Div {
        let names: Vec<SharedString> = periods.iter().map(|it| it.label().into()).collect();
        let at = periods.iter().position(|it| *it == current).unwrap_or(0);
        let view = cx.weak_entity();
        kit::tabs(id, &names, at, move |ix, _, cx| {
            let _ = view.update(cx, |this, cx| {
                pick(this, periods[ix]);
                this.shown = STEP;
                cx.notify();
            });
        })
    }

    fn form(&self, cx: &Context<Self>) -> Div {
        let ready = self.ready(cx);
        let written = self.duration.read(cx).value();
        let minutes = rules::parse_duration(&written);
        let wrong = !written.trim().is_empty() && minutes.is_none();
        let label = match (self.saving, minutes) {
            (true, _) => "Guardando…".to_owned(),
            (_, Some(minutes)) => format!("Registrar {}", format_minutes(minutes)),
            _ => "Registrar".to_owned(),
        };
        let field =
            |input: &Entity<InputState>| kit::boxed().flex_1().min_w_0().child(Input::new(input));
        let duration = field(&self.duration);
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(kit::strong("Registra tu trabajo del día"))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().w(px(180.)).flex_none().child(self.date.clone()))
                    .child(match wrong {
                        true => duration.border_color(color(theme::DANGER)),
                        false => duration,
                    }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(field(&self.description))
                    .child(
                        kit::off_if(
                            ready.is_none() || self.saving,
                            kit::primary("log-hours", label),
                        )
                        .on_click(cx.listener(|this, _, window, cx| this.submit(window, cx))),
                    ),
            )
    }

    /// Everyone's hours; for admins, what each one costs too.
    fn people(&self, totals: &Totals, cx: &Context<Self>) -> Div {
        let admin = self.host.is_admin(cx);
        let rows = totals.people.iter().enumerate().map(|(ix, person)| {
            let name = self.name_of(&person.user_id, &person.user_name, cx);
            let outside = self.person(&person.user_id, cx);
            let outside = outside.is_some_and(|it| it.role == Role::Guest);
            let cost = person
                .rate
                .map_or_else(|| "—".to_owned(), |_| money(person.cost));
            let row = div()
                .px_3()
                .py_2()
                .flex()
                .items_center()
                .gap_3()
                .child(avatar(&name, false, 26.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .font_weight(FontWeight::MEDIUM)
                        .child(div().min_w_0().truncate().child(name))
                        .children(outside.then(super::external)),
                )
                .child(div().flex_none().child(format_minutes(person.minutes)));
            let row = match ix {
                0 => row,
                _ => row.border_t_1().border_color(color(theme::BORDER)),
            };
            match admin {
                false => row,
                true => row
                    .children(self.rate(Worth::Cost, &person.user_id).cloned())
                    .child(
                        kit::strong(cost)
                            .w(px(90.))
                            .flex_none()
                            .text_right()
                            .text_color(color(theme::ACCENT)),
                    ),
            }
        });
        div()
            .rounded_lg()
            .border_1()
            .border_color(color(theme::BORDER))
            .children(rows)
    }

    fn team(&self, cx: &Context<Self>) -> Div {
        let admin = self.host.is_admin(cx);
        let none = Rates::new();
        let rates = self.log.as_ref().map_or(&none, |log| &log.rates);
        let entries = self.entries(self.period);
        let totals = rules::totals(entries.iter().copied(), rates);
        let sum = kit::strong(match admin {
            true => format!(
                "{} · {}",
                format_minutes(totals.minutes),
                money(totals.cost)
            ),
            false => format_minutes(totals.minutes),
        });
        let guest = self.host.chat.read(cx).store.me().role == Role::Guest;
        let unpriced = (admin && totals.unpriced_minutes > 0).then(|| {
            let text = format!(
                "{} sin tarifa: ponle una tarifa por hora a esa persona para ver su costo.",
                format_minutes(totals.unpriced_minutes)
            );
            kit::small(text).text_color(color(theme::WARNING))
        });
        let secret = admin.then(|| {
            kit::small(
                "Las tarifas y los costos solo los ven los admins. Un externo solo ve sus \
                 propias horas; el cliente, lo que se le cobra (pestaña Cliente).",
            )
        });
        let state = match &self.log {
            Some(_) if entries.is_empty() => Some(kit::muted(
                "Aún no hay horas en este periodo. Registra arriba lo que hiciste hoy.",
            )),
            None if self.error.is_none() => Some(kit::muted("Cargando…")),
            _ => None,
        };
        let pick = |this: &mut Self, period| this.period = period;
        div()
            .flex()
            .flex_col()
            .gap_4()
            .children(self.can_log(cx).then(|| self.form(cx)))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(self.periods("period", &TEAM, self.period, pick, cx))
                    .child(sum),
            )
            .children((!guest && !totals.people.is_empty()).then(|| self.people(&totals, cx)))
            .children(unpriced)
            .children(secret)
            .children(self.error.clone().map(|error| kit::told(error, false)))
            .children(state)
            .child(self.days(&entries, rates, false, cx))
    }

    /// Each day with its entries, the newest first. `billed`: as the client sees them.
    pub(super) fn days(
        &self,
        entries: &[&TimeEntry],
        rates: &Rates,
        billed: bool,
        cx: &Context<Self>,
    ) -> Div {
        let today = kit::today();
        let mut left = self.shown;
        let mut days = Vec::new();
        for (day, list) in rules::by_day(entries) {
            if left == 0 {
                break;
            }
            let minutes = format_minutes(list.iter().map(|it| it.minutes).sum());
            let cost = |it: &&TimeEntry| {
                let rate = rates.get(&it.user_id).copied().unwrap_or(0.);
                cost_of(it.minutes, rate)
            };
            let sum = match billed {
                true => format!("{minutes} · {}", money(list.iter().map(cost).sum())),
                false => minutes,
            };
            let rows = list
                .iter()
                .take(left)
                .map(|it| self.entry(it, rates, billed, cx));
            let rows: Vec<_> = rows.collect();
            left -= rows.len();
            days.push(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .flex()
                            .justify_between()
                            .child(
                                kit::small(day_label(day, today).to_uppercase())
                                    .font_weight(FontWeight::SEMIBOLD),
                            )
                            .child(kit::small(sum).font_weight(FontWeight::SEMIBOLD)),
                    )
                    .children(rows),
            );
        }
        let more = entries.len().saturating_sub(self.shown);
        div()
            .flex()
            .flex_col()
            .gap_3()
            .children(days)
            .children((more > 0).then(|| {
                kit::link("more-hours", format!("Ver más ({more})")).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.shown += STEP;
                        cx.notify();
                    },
                ))
            }))
    }

    fn entry(
        &self,
        entry: &TimeEntry,
        rates: &Rates,
        billed: bool,
        cx: &Context<Self>,
    ) -> AnyElement {
        let rate = rates.get(&entry.user_id).copied().filter(|rate| *rate > 0.);
        let cost = match (rate, billed) {
            (Some(rate), _) => Some(money(cost_of(entry.minutes, rate))),
            (None, true) => Some("—".to_owned()),
            // A rate only gets here for admins.
            (None, false) => None,
        };
        let me = self.host.chat.read(cx).store.me();
        let deletes = !billed && self.can_log(cx) && rules::can_delete(entry, &me.user_id, me.role);
        let delete = deletes.then(|| {
            let (date, id) = (entry.date.clone(), entry.entry_id.clone());
            kit::tool("delete", Icon::Trash, "Borrar").on_click(
                cx.listener(move |this, _, window, cx| this.delete(&date, &id, window, cx)),
            )
        });
        div()
            .id(SharedString::from(format!("entry-{}", entry.entry_id)))
            .px_3()
            .py_2()
            .flex()
            .items_start()
            .gap_3()
            .rounded_lg()
            .bg(color(theme::BACKGROUND))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(copyable(
                        SharedString::from(format!("did-{}", entry.entry_id)),
                        entry.description.clone(),
                    ))
                    .child(kit::small(self.name_of(
                        &entry.user_id,
                        &entry.user_name,
                        cx,
                    ))),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .flex_col()
                    .items_end()
                    .child(kit::strong(format_minutes(entry.minutes)))
                    .children(cost.map(|cost| kit::small(cost).text_color(color(theme::ACCENT)))),
            )
            .children(delete)
            .into_any_element()
    }
}

impl Render for TimeLog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let name = self.channel(cx).map(|it| it.name.clone());
        let name = name.unwrap_or_default();
        let reviews = self.log.as_ref().is_some_and(|log| log.client);
        let title = match reviews {
            true => format!("Horas y cobro · #{name}"),
            false => format!("Horas · #{name}"),
        };
        let views = (self.host.is_admin(cx) && !reviews).then(|| {
            let clients = self.log.as_ref().map_or(0, |log| log.client_ids.len());
            let client = match clients {
                0 => "Cliente".into(),
                clients => SharedString::from(format!("Cliente · {clients}")),
            };
            let view = cx.weak_entity();
            let current = usize::from(self.for_client);
            kit::tabs(
                "view",
                &["Equipo".into(), client],
                current,
                move |ix, _, cx| {
                    let _ = view.update(cx, |this, cx| {
                        this.for_client = ix == 1;
                        this.shown = STEP;
                        this.scroll = ScrollHandle::new();
                        cx.notify();
                    });
                },
            )
        });
        let content = match (reviews, self.for_client) {
            (true, _) => div()
                .flex()
                .flex_col()
                .gap_4()
                .children(self.error.clone().map(|error| kit::told(error, false)))
                .child(self.client_hours(false, cx)),
            (_, true) => div()
                .flex()
                .flex_col()
                .gap_5()
                .child(self.client_settings(cx))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(kit::small("ASÍ LO VE EL CLIENTE").font_weight(FontWeight::SEMIBOLD))
                        .child(self.client_hours(true, cx)),
                ),
            _ => self.team(cx),
        };
        // Tall enough for the month of its date field, which is part of it.
        let body = div()
            .min_h(px(440.))
            .flex()
            .flex_col()
            .gap_4()
            .children(views)
            .child(content);
        let close = kit::quiet("close-hours", "Cerrar")
            .on_click(cx.listener(|_, _, _, cx| cx.emit(AppEvent::Close)));
        let view = cx.weak_entity();
        kit::dialog(
            title,
            600.,
            &self.scroll,
            body,
            vec![close.into_any_element()],
            move |_, cx| {
                let _ = view.update(cx, |_, cx| cx.emit(AppEvent::Close));
            },
        )
    }
}

// --- What an hour is worth ---------------------------------------------------------------

pub(super) struct RateSet(f64);

/// Dollars an hour, changed in its place.
pub(super) struct RateField {
    worth: Worth,
    input: Entity<InputState>,
    /// The one saved; 0 is none.
    rate: f64,
    /// On its way to the server: leaving the field after Enter doesn't send it again.
    sent: Option<f64>,
    _typing: Subscription,
}

impl EventEmitter<RateSet> for RateField {}

impl RateField {
    fn new(worth: Worth, rate: f64, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = kit::input("0", &rules::write_rate(rate), window, cx);
        let _typing = cx.subscribe(&input, |this, _, event, cx| match event {
            InputEvent::Blur | InputEvent::PressEnter { .. } => this.save(cx),
            InputEvent::Change => cx.notify(),
            InputEvent::Focus => {}
        });
        Self {
            worth,
            input,
            rate,
            sent: None,
            _typing,
        }
    }

    /// What the server says it is. What is being written stays if that hasn't changed.
    fn put(&mut self, rate: f64, window: &mut Window, cx: &mut Context<Self>) {
        self.sent = None;
        if self.rate != rate {
            self.rate = rate;
            self.input.update(cx, |input, cx| {
                input.set_value(rules::write_rate(rate), window, cx)
            });
        }
    }

    fn written(&self, cx: &App) -> Option<f64> {
        rules::parse_rate(&self.input.read(cx).value())
    }

    /// What is written and the server doesn't know, which from now on is on its way.
    fn unsaved(&mut self, cx: &App) -> Option<f64> {
        let rate = self.written(cx)?;
        let new = rate != self.rate && self.sent != Some(rate);
        new.then(|| {
            self.sent = Some(rate);
            rate
        })
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        if let Some(rate) = self.unsaved(cx) {
            cx.emit(RateSet(rate));
        }
    }
}

impl Render for RateField {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let edge = match self.written(cx) {
            Some(_) => theme::BORDER,
            None => theme::DANGER,
        };
        let says = match self.worth {
            Worth::Cost => "Tarifa por hora en dólares",
            Worth::Bill => "Cobro al cliente por hora en dólares",
        };
        div()
            .id("rate")
            .flex_none()
            .flex()
            .items_center()
            .gap_1()
            .tooltip(tip(says.into()))
            // Whatever is clicked, it is left: also what closes it all.
            .on_mouse_down_out(cx.listener(|this, _, _, cx| this.save(cx)))
            .child(kit::small("$"))
            .child(
                kit::boxed()
                    .w(px(68.))
                    .px_2()
                    .py(px(3.))
                    .border_color(color(edge))
                    .child(Input::new(&self.input)),
            )
            .child(kit::small("/h"))
    }
}
