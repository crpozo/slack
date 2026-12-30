//! The hours as the client of a project sees them: only to look at, with what each one is
//! billed. The web's `ClientHours`, and what an admin sets of it (`ClientSettings`).

use std::path::PathBuf;

use gpui::{
    AnyElement, Context, Div, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, div, px,
};
use slack_core::apps::timelog::{self as rules, Period, Rates, Totals, format_minutes, money};
use slack_core::model::Role;

use super::hours::{TimeLog, Worth};
use super::work::say;
use crate::theme::{self, color, tint};
use crate::ui::{avatar, kit};

const PERIODS: [Period; 4] = [Period::Month, Period::LastMonth, Period::Week, Period::All];

/// `1 persona`, `3 personas`
fn count(count: usize, one: &str, many: &str) -> String {
    format!("{count} {}", if count == 1 { one } else { many })
}

impl TimeLog {
    /// Everyone whose hours are here, and what the client pays for them.
    fn billed(&self) -> Rates {
        let log = self.log.as_ref();
        log.map(|log| log.bill_rates.clone()).unwrap_or_default()
    }

    /// `preview`: an admin looks at what the client sees.
    pub(super) fn client_hours(&self, preview: bool, cx: &Context<Self>) -> Div {
        let rates = self.billed();
        let period = self.client_period;
        let entries = self.entries(period);
        let totals = rules::totals(entries.iter().copied(), &rates);
        let unpriced = (totals.unpriced_minutes > 0).then(|| {
            let then = match preview {
                true => ": ponle el cobro por hora a esa persona arriba.",
                false => "; no se suman al total.",
            };
            let hours = format_minutes(totals.unpriced_minutes);
            kit::small(format!("{hours} aún sin tarifa{then}")).text_color(color(theme::WARNING))
        });
        let state = match &self.log {
            None => Some("Cargando…"),
            Some(_) if entries.is_empty() => Some("No hay horas registradas en este periodo."),
            Some(_) => None,
        };
        let download = kit::off_if(
            entries.is_empty(),
            kit::quiet("download-hours", "Descargar CSV"),
        )
        .on_click(cx.listener(|this, _, _, cx| this.download(cx)));
        let pick = |this: &mut Self, period| this.client_period = period;
        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(self.periods("client-period", &PERIODS, period, pick, cx))
                    .child(download),
            )
            .child(self.summary(&totals, entries.len()))
            .children((!totals.people.is_empty()).then(|| self.bill(&totals, cx)))
            .children(unpriced)
            .children(state.map(kit::muted))
            .children((!entries.is_empty()).then(|| kit::strong("Detalle")))
            .child(self.days(&entries, &rates, true, cx))
            .children((!preview).then(|| {
                kit::small(
                    "Vista de solo lectura. Los montos se calculan con la tarifa por hora \
                     acordada con MindfulTech.",
                )
            }))
    }

    /// The three boxes above: the hours, what they come to, and of when.
    fn summary(&self, totals: &Totals, entries: usize) -> Div {
        let tile = |label: &'static str| {
            div()
                .flex_1()
                .min_w_0()
                .px_3()
                .py(px(10.))
                .rounded_lg()
                .border_1()
                .border_color(color(theme::BORDER))
                .child(kit::small(label))
        };
        let figure = |text: String| kit::strong(text).text_size(px(20.)).line_height(px(28.));
        let name = self.client_period.name(kit::today());
        let mut letters = name.chars();
        let first = letters.next().into_iter().flat_map(char::to_uppercase);
        let name: String = first.chain(letters).collect();
        div()
            .flex()
            .gap_2()
            .child(tile("Horas registradas").child(figure(format_minutes(totals.minutes))))
            .child(
                tile("Total a cobrar")
                    .border_color(tint(theme::ACCENT, 0.4))
                    .bg(tint(theme::PRIMARY, 0.1))
                    .child(figure(money(totals.cost)).text_color(color(theme::ACCENT))),
            )
            .child(
                tile("Periodo")
                    .child(kit::strong(name).truncate())
                    .child(kit::small(format!(
                        "{} · {}",
                        count(totals.people.len(), "persona", "personas"),
                        count(entries, "registro", "registros")
                    ))),
            )
    }

    /// Each person's hours, what one of them is billed, and what they come to.
    fn bill(&self, totals: &Totals, cx: &Context<Self>) -> Div {
        let line = |who: AnyElement, hours: String, rate: String, amount: String| {
            let number =
                |text: String, width: f32| div().w(px(width)).flex_none().text_right().child(text);
            div()
                .px_3()
                .py_2()
                .flex()
                .items_center()
                .gap_2()
                .child(div().flex_1().min_w_0().child(who))
                .child(number(hours, 80.))
                .child(number(rate, 100.))
                .child(number(amount, 100.))
        };
        let word = |text: &'static str| div().child(text).into_any_element();
        let people = totals.people.iter().map(|person| {
            let name = self.name_of(&person.user_id, &person.user_name, cx);
            let who = div()
                .flex()
                .items_center()
                .gap_2()
                .child(avatar(&name, false, 26.))
                .child(div().min_w_0().truncate().child(name));
            let (rate, amount) = match person.rate {
                Some(rate) => (format!("{}/h", money(rate)), money(person.cost)),
                None => ("—".to_owned(), "Por definir".to_owned()),
            };
            line(
                who.into_any_element(),
                format_minutes(person.minutes),
                rate,
                amount,
            )
            .border_t_1()
            .border_color(color(theme::BORDER))
        });
        let head = line(
            word("Persona"),
            "Horas".into(),
            "Tarifa".into(),
            "Monto".into(),
        );
        let total = line(
            word("Total"),
            format_minutes(totals.minutes),
            String::new(),
            money(totals.cost),
        );
        div()
            .rounded_lg()
            .border_1()
            .border_color(color(theme::BORDER))
            .child(
                head.text_size(px(12.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(color(theme::MUTED)),
            )
            .children(people)
            .child(
                total
                    .border_t_1()
                    .border_color(color(theme::BORDER))
                    .bg(tint(theme::MUTED, 0.08))
                    .font_weight(FontWeight::SEMIBOLD),
            )
    }

    // --- What an admin sets --------------------------------------------------------------

    /// Who, from outside, reviews the hours, and what they pay for each person's.
    pub(super) fn client_settings(&self, cx: &Context<Self>) -> Div {
        let mut outside = self.host.chat.read(cx).store.members(&self.channel_id);
        outside.retain(|it| it.role == Role::Guest);
        let clients = self.log.iter().flat_map(|log| &log.client_ids);
        let clients: Vec<&String> = clients.collect();
        let who = match outside.is_empty() {
            true => kit::small(
                "No hay externos en este canal. Invita al cliente por correo desde los miembros \
                 del canal.",
            ),
            false => {
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(6.))
                    .children(outside.into_iter().enumerate().map(|(ix, person)| {
                        let on = clients.contains(&&person.user_id);
                        let (name, id) = (person.display_name, person.user_id);
                        let chip = div()
                            .id(("client", ix))
                            .pl_1()
                            .pr_3()
                            .py_1()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .rounded_full()
                            .border_1()
                            .cursor_pointer()
                            .opacity(if self.choosing { 0.5 } else { 1. })
                            .text_size(px(12.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(avatar(&name, false, 22.).rounded_full())
                            .child(name)
                            .children(on.then_some("✓"))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.toggle_client(&id, window, cx)
                            }));
                        match on {
                            true => chip
                                .border_color(color(theme::PRIMARY))
                                .bg(tint(theme::PRIMARY, 0.15))
                                .text_color(color(theme::ACCENT)),
                            false => chip
                                .border_color(color(theme::BORDER))
                                .text_color(color(theme::MUTED)),
                        }
                    }))
            }
        };
        let entries = self.log.iter().flat_map(|log| &log.entries);
        let people = rules::totals(entries, &Rates::new()).people;
        let bills = (!people.is_empty()).then(|| {
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(kit::strong("Cobro por hora al cliente"))
                .children(people.iter().map(|person| {
                    let name = self.name_of(&person.user_id, &person.user_name, cx);
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(div().flex_1().min_w_0().truncate().child(name))
                        .children(self.rate(Worth::Bill, &person.user_id).cloned())
                }))
        });
        div()
            .p_3()
            .flex()
            .flex_col()
            .gap_3()
            .rounded_lg()
            .border_1()
            .border_color(color(theme::BORDER))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(kit::strong("¿Quién es el cliente?"))
                    .child(kit::small(
                        "Los externos marcados ven todas las horas de este canal y lo que se les \
                         cobrará, sin poder editar nada.",
                    ))
                    .child(who),
            )
            .children(bills)
    }

    fn toggle_client(&mut self, user_id: &str, window: &mut gpui::Window, cx: &mut Context<Self>) {
        let Some(log) = self.log.as_ref().filter(|_| !self.choosing) else {
            return;
        };
        let mut clients = log.client_ids.clone();
        match clients.iter().position(|id| id == user_id) {
            Some(at) => drop(clients.remove(at)),
            None => clients.push(user_id.to_owned()),
        }
        self.choosing = true;
        cx.notify();
        let (api, id) = (self.host.api.clone(), self.channel_id.clone());
        let asked = async move { api.set_time_clients(&id, &clients).await };
        self.host
            .ask_in(asked, window, cx, |this, answer, window, cx| {
                this.choosing = false;
                this.changed(answer, window, cx);
            });
    }

    // --- The spreadsheet -----------------------------------------------------------------

    /// Asks where to save the hours on screen, as a spreadsheet.
    fn download(&self, cx: &mut Context<Self>) {
        let entries = self.entries(self.client_period);
        if entries.is_empty() {
            return;
        }
        let name_of = |it: &rules::TimeEntry| self.name_of(&it.user_id, &it.user_name, cx);
        let csv = rules::csv(&entries, name_of, &self.billed());
        let channel = self.channel(cx).map(|it| it.name.clone());
        let period = match self.client_period {
            Period::All => "todo".to_owned(),
            period => period.name(kit::today()).replace(' ', "-"),
        };
        let name = format!("horas-{}-{period}.csv", channel.unwrap_or_default());
        // What Windows doesn't take in a file's name.
        let name = name.replace(['<', '>', ':', '"', '/', '\\', '|', '?', '*'], "-");
        let home = std::env::var_os("USERPROFILE").map(PathBuf::from);
        let folder = home.unwrap_or_default().join("Downloads");
        let chosen = cx.prompt_for_new_path(&folder, Some(&name));
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(path))) = chosen.await else {
                return;
            };
            // With this mark at its beginning, Excel reads the accents right. The disk may be a
            // slow one: the window doesn't wait for it.
            let to = path.clone();
            let written = cx
                .background_executor()
                .spawn(async move { std::fs::write(to, format!("\u{feff}{csv}")) });
            let text = match written.await {
                Ok(()) => {
                    let name = path.file_name().unwrap_or_default().to_string_lossy();
                    format!("Guardado: {name}")
                }
                Err(_) => "No se pudo guardar el archivo.".to_owned(),
            };
            let _ = this.update(cx, |this, cx| say(&this.host, text, cx));
        })
        .detach();
    }
}
