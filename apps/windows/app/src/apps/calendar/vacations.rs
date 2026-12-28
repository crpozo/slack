//! The vacations, beside the calendar: the days one has left, one's own, and for an admin the
//! requests that wait and everyone's days. The web's `VacationsPanel`.

use gpui::{
    Context, Div, Entity, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, px,
    relative,
};
use gpui_base::input::{Input, InputEvent, InputState};
use slack_core::api::normalize_for_search;
use slack_core::apps::calendar::{Balance, Event, Kind, MAX_ALLOWANCE, quarters};

use super::{Calendar, local, state_chip};
use crate::apps::AppEvent;
use crate::assets::{Icon, icon};
use crate::theme::{self, color, tint};
use crate::ui::{avatar, kit, tip};

/// The days of someone, while an admin changes them.
pub(super) struct Allowance {
    user_id: String,
    input: Entity<InputState>,
    busy: bool,
    _typing: Subscription,
}

/// "1 day", "4 days"
fn count(days: i64) -> String {
    format!("{days} {}", if days == 1 { "day" } else { "days" })
}

/// How much of the year's days is spent, and how much is asked for.
fn balance_bar(balance: &Balance) -> Div {
    let part = |days: i64| match balance.allowance {
        0 => 0.,
        all => (days as f32 / all as f32).clamp(0., 1.),
    };
    let piece = |days: i64, tone| div().h_full().w(relative(part(days))).bg(color(tone));
    div()
        .w_full()
        .h(px(8.))
        .flex()
        .overflow_hidden()
        .rounded_full()
        .bg(color(theme::BORDER))
        .child(piece(balance.used, theme::ONLINE))
        .child(piece(balance.pending, theme::WARNING))
}

impl Calendar {
    fn change_year(&mut self, by: i32, cx: &mut Context<Self>) {
        self.year += by;
        self.allowance = None;
        self.load_balances(cx);
        for (from, to) in quarters(self.year) {
            self.load(from, to, cx);
        }
        cx.notify();
    }

    /// From the panel: asking for a vacation, or writing down one already agreed.
    fn ask_for_days(&mut self, direct: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.write_new(Some(Kind::Vacation), direct, window, cx);
    }

    // --- The days of the team ----------------------------------------------------------------

    fn edit_allowance(&mut self, of: &Balance, window: &mut Window, cx: &mut Context<Self>) {
        let input = kit::input("15", &of.allowance.to_string(), window, cx);
        input.update(cx, |input, cx| input.focus(window, cx));
        let _typing = cx.subscribe(&input, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                this.save_allowance(cx);
            }
        });
        self.allowance = Some(Allowance {
            user_id: of.user_id.clone(),
            input,
            busy: false,
            _typing,
        });
        cx.notify();
    }

    fn save_allowance(&mut self, cx: &mut Context<Self>) {
        let Some(editing) = self.allowance.as_mut().filter(|it| !it.busy) else {
            return;
        };
        let written = editing.input.read(cx).value().trim().parse::<i64>();
        let Some(days) = written.ok().filter(|it| (0..=MAX_ALLOWANCE).contains(it)) else {
            let says = format!("Use a number from 0 to {MAX_ALLOWANCE}.");
            return cx.emit(AppEvent::Toast(says));
        };
        editing.busy = true;
        let (api, user_id, year) = (self.host.api.clone(), editing.user_id.clone(), self.year);
        let work = async move { api.vacation_allow(&user_id, year, days).await };
        self.host.ask(work, cx, |this, answer, cx| {
            match answer {
                Ok(balance) => {
                    this.allowance = None;
                    this.book.set_balance(balance);
                }
                Err(err) => {
                    if let Some(editing) = &mut this.allowance {
                        editing.busy = false;
                    }
                    cx.emit(AppEvent::Toast(err.message));
                }
            }
            cx.notify();
        });
        cx.notify();
    }

    // --- Drawing -------------------------------------------------------------------------------

    pub(super) fn vacations(&self, cx: &Context<Self>) -> Div {
        let admin = self.host.is_admin(cx);
        let me = self.host.me(cx);
        let all = self.book.vacations(self.year);
        let (mine, others): (Vec<&Event>, Vec<&Event>) =
            all.into_iter().partition(|event| event.owner() == me);
        let mut waiting: Vec<&Event> = others.into_iter().filter(|it| it.is_pending()).collect();
        waiting.sort_by_key(|event| event.first_day());
        div()
            .flex()
            .flex_col()
            .gap_5()
            .child(self.my_days(cx))
            .child(self.my_vacations(&mine, cx))
            .children(admin.then(|| self.requests(&waiting, cx)))
            .children(admin.then(|| self.team(cx)))
    }

    fn my_days(&self, cx: &Context<Self>) -> Div {
        let year = div()
            .flex()
            .items_center()
            .child(
                kit::tool("year-before", Icon::ChevronLeft, "Previous year")
                    .on_click(cx.listener(|this, _, _, cx| this.change_year(-1, cx))),
            )
            .child(self.year.to_string())
            .child(
                kit::tool("year-after", Icon::ChevronRight, "Next year")
                    .on_click(cx.listener(|this, _, _, cx| this.change_year(1, cx))),
            );
        let of_year = |it: &&Balance| it.year == self.year.to_string();
        let days = match self.book.mine.as_ref().filter(of_year) {
            None => kit::muted("Loading your balance…"),
            Some(mine) => kit::card()
                .p_3()
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .flex()
                        .items_baseline()
                        .gap_1()
                        .child(kit::strong(mine.left().to_string()).text_size(px(24.)))
                        .child(kit::muted(format!("of {} days left", mine.allowance))),
                )
                .child(balance_bar(mine))
                .child(kit::small(format!(
                    "{} used · {} pending approval",
                    mine.used, mine.pending
                )))
                .child(
                    kit::primary("ask", "Request vacation")
                        .justify_center()
                        .on_click(
                            cx.listener(|this, _, window, cx| this.ask_for_days(false, window, cx)),
                        ),
                )
                .child(
                    kit::quiet("register", "Register agreed days")
                        .justify_center()
                        .on_click(
                            cx.listener(|this, _, window, cx| this.ask_for_days(true, window, cx)),
                        ),
                )
                .child(kit::small(
                    "Already agreed outside the app? Register them: no approval needed.",
                )),
        };
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(kit::title("My vacation"))
                    .child(year),
            )
            .child(days)
    }

    fn my_vacations(&self, mine: &[&Event], cx: &Context<Self>) -> Div {
        let rows = mine.iter().enumerate().map(|(ix, event)| {
            let key = event.key();
            div()
                .id(("mine", ix))
                .px_3()
                .py_2()
                .flex()
                .items_center()
                .justify_between()
                .gap_2()
                .rounded_lg()
                .border_1()
                .border_color(color(theme::BORDER))
                .cursor_pointer()
                .hover(|s| s.bg(color(theme::HOVER)))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .truncate()
                                .child(local::days(event.first_day(), event.last_day())),
                        )
                        .child(kit::small(count(event.days))),
                )
                .children(state_chip(event))
                .on_click(cx.listener(move |this, _, window, cx| this.open(&key, window, cx)))
        });
        let none = mine
            .is_empty()
            .then(|| kit::muted(format!("No vacations in {}.", self.year)));
        section("My vacations").children(rows).children(none)
    }

    /// Those that wait for an admin, the soonest first.
    fn requests(&self, waiting: &[&Event], cx: &Context<Self>) -> Div {
        let rows = waiting.iter().enumerate().map(|(ix, event)| {
            let (key, name) = (event.key(), self.host.name_of(event.owner(), cx));
            let when = local::days(event.first_day(), event.last_day());
            div()
                .id(("request", ix))
                .px_3()
                .py_2()
                .flex()
                .items_center()
                .gap_2()
                .rounded_lg()
                .border_1()
                .border_color(tint(theme::WARNING, 0.6))
                .bg(tint(theme::WARNING, 0.1))
                .cursor_pointer()
                .hover(|s| s.bg(tint(theme::WARNING, 0.2)))
                .child(avatar(&name, false, 26.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(div().truncate().font_weight(FontWeight::MEDIUM).child(name))
                        .child(kit::small(format!("{when} · {}", count(event.days))).truncate()),
                )
                .child(icon(Icon::ChevronRight, 15.))
                .on_click(cx.listener(move |this, _, window, cx| this.open(&key, window, cx)))
        });
        let name = match waiting.len() {
            0 => "Pending requests".to_owned(),
            count => format!("Pending requests ({count})"),
        };
        let none = waiting.is_empty().then(|| kit::muted("Nothing to review."));
        section(name).children(rows).children(none)
    }

    /// Everyone's days, for an admin to change.
    fn team(&self, cx: &Context<Self>) -> Div {
        let glyph = match self.team_open {
            true => Icon::ChevronUp,
            false => Icon::ChevronDown,
        };
        let head = div()
            .id("team")
            .flex()
            .items_center()
            .justify_between()
            .cursor_pointer()
            .child(kit::title(format!("Team balances {}", self.year)))
            .child(icon(glyph, 15.))
            .on_click(cx.listener(|this, _, _, cx| {
                this.team_open = !this.team_open;
                cx.notify();
            }));
        let rows = self.team_open.then(|| {
            let store = &self.host.chat.read(cx).store;
            let me = store.me().user_id.clone();
            let mine = (store.name_of(&me), me);
            let people = store.people().into_iter();
            let people = people.map(|person| (person.name, person.user_id));
            let mut people: Vec<(String, String)> = people.chain([mine]).collect();
            people.sort_by_cached_key(|(name, _)| normalize_for_search(name));
            let rows = people.into_iter().enumerate().map(|(ix, (name, user_id))| {
                let mut known = self.book.balances.iter();
                let known = known.find(|balance| balance.user_id == user_id);
                let balance = known.cloned();
                let balance = balance.unwrap_or_else(|| Balance::first(&user_id, self.year));
                self.member(ix, name, balance, cx)
            });
            div().flex().flex_col().gap_2().children(rows)
        });
        div().flex().flex_col().gap_2().child(head).children(rows)
    }

    fn member(&self, ix: usize, name: String, balance: Balance, cx: &Context<Self>) -> Div {
        let editing = self.allowance.as_ref();
        let days =
            match editing.filter(|it| it.user_id == balance.user_id) {
                Some(editing) => {
                    let save = kit::primary(("save-days", ix), "Save")
                        .on_click(cx.listener(|this, _, _, cx| this.save_allowance(cx)));
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .child(kit::boxed().w(px(56.)).child(Input::new(&editing.input)))
                        .child(kit::off_if(editing.busy, save))
                        .child(kit::tool(("no-days", ix), Icon::Close, "Cancel").on_click(
                            cx.listener(|this, _, _, cx| {
                                this.allowance = None;
                                cx.notify();
                            }),
                        ))
                        .into_any_element()
                }
                None => {
                    let left = format!("{} of {} left", balance.left(), balance.allowance);
                    let of = balance.clone();
                    kit::link(("days", ix), left)
                        .text_size(px(12.))
                        .text_color(color(theme::MUTED))
                        .tooltip(tip("Change the yearly allowance".into()))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.edit_allowance(&of, window, cx)
                        }))
                        .into_any_element()
                }
            };
        div()
            .px_3()
            .py_2()
            .flex()
            .flex_col()
            .gap(px(6.))
            .rounded_lg()
            .border_1()
            .border_color(color(theme::BORDER))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::MEDIUM)
                            .child(name),
                    )
                    .child(days),
            )
            .child(balance_bar(&balance))
    }
}

fn section(name: impl Into<SharedString>) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(6.))
        .child(kit::title(name).pb(px(2.)))
}
