//! What each one has to look after, what is expected to be sold, and how the team goes. Every
//! number opens the opportunities that add up to it. The web's `Panels.tsx`.

use gpui::{
    AnyElement, Context, Div, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, div, px,
};
use slack_core::apps::sales::book::Book;
use slack_core::apps::sales::forecast::{
    Bucket, Filter, Period, Priority, Totals, forecast, total, upcoming,
};
use slack_core::apps::sales::place::{Place, Tab};
use slack_core::apps::sales::text::{DAY_MS, day_of, money};
use slack_core::apps::sales::{
    About, Account, Category, Flow, Meeting, Opportunity, Record, Service,
};
use slack_core::dates::now_ms;

use super::{Drill, Sales, Writes, parts};
use crate::theme::{self, color, tint};
use crate::ui::{kit, tip};

/// How many of each there are in the panel of one.
const PRIORITIES: usize = 6;
const REASONS: usize = 5;
const NEXT: usize = 5;
const RECENT: usize = 8;
const RECENT_DAYS: i64 = 14;

const RISKY: &str = "En riesgo";
const OPEN: &str = "Oportunidades abiertas";

fn ids_of<'a>(deals: impl IntoIterator<Item = &'a Opportunity>) -> Vec<String> {
    let ids = deals.into_iter().map(|it| it.own.id.clone());
    ids.collect()
}

fn deals(count: usize) -> String {
    parts::count(count, "oportunidad", "oportunidades")
}

fn risk_tone(risky: usize) -> theme::Token {
    if risky > 0 {
        theme::DANGER
    } else {
        theme::ACCENT
    }
}

/// What one of the team has.
struct Rep<'a> {
    id: &'a str,
    name: &'a str,
    totals: Vec<Totals>,
    open: Vec<&'a Opportunity>,
    risky: Vec<&'a Opportunity>,
}

impl Rep<'_> {
    fn sum(&self, category: Category) -> String {
        let sums = self.totals.iter();
        let sums = sums.map(|it| money(it.of(Bucket::In(category)).amount, &it.currency));
        let sums: Vec<String> = sums.collect();
        match sums.is_empty() {
            true => "—".into(),
            false => sums.join(" + "),
        }
    }
}

impl Sales {
    /// What a click on a number does: shows what it is made of.
    fn drills(
        &self,
        name: String,
        ids: Vec<String>,
        cx: &Context<Self>,
    ) -> impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static + use<> {
        let view = cx.weak_entity();
        move |_, _, cx| {
            let _ = view.update(cx, |this, cx| {
                this.drill = Some(Drill {
                    name: name.clone(),
                    ids: ids.clone(),
                });
                cx.notify();
            });
        }
    }

    // --- Opportunities, listed -------------------------------------------------------------

    fn table(
        &self,
        id: &'static str,
        name: String,
        deals: &[&Opportunity],
        book: &Book,
        cx: &Context<Self>,
    ) -> Div {
        let close = (id == "drill").then(|| {
            kit::link("close-drill", "Cerrar ✕")
                .text_size(px(12.))
                .text_color(color(theme::MUTED))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.drill = None;
                    cx.notify();
                }))
                .into_any_element()
        });
        let rows = deals.iter().enumerate().map(|(ix, it)| {
            let account = book.account(&it.account_id);
            let account = account.map_or("—", |account| account.name.as_str());
            let closes = format!("cierre {}", day_of(&it.close_date));
            let about = parts::joined([
                account,
                it.own.owner_name.as_str(),
                it.stage.label(),
                closes.as_str(),
            ]);
            let gaps = book.gaps(&it.own.id);
            let lacks = (!gaps.is_empty()).then(|| {
                let gaps = gaps.iter().map(|gap| {
                    let gap = parts::note(gap.text.clone(), parts::gap_tone(gap.risk));
                    gap.into_any_element()
                });
                parts::line(gaps).pt_1()
            });
            let mut title = vec![
                div()
                    .min_w_0()
                    .font_weight(FontWeight::MEDIUM)
                    .child(it.name.clone())
                    .into_any_element(),
            ];
            if it.own.demo {
                title.push(parts::demo_tag().into_any_element());
            }
            pressable((id, ix))
                .flex()
                .items_center()
                .gap_3()
                .tooltip(tip("Abrir la oportunidad en su cliente".into()))
                .on_click(self.goes(Place::focus(&it.account_id, &it.own.id), cx))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(parts::line(title))
                        .child(kit::small(about))
                        .children(lacks),
                )
                .child(kit::strong(money(it.amount, &it.currency)).flex_none())
        });
        let content = match deals.is_empty() {
            true => parts::empty("Ninguna oportunidad."),
            false => parts::rows(rows),
        };
        parts::card(name, close, content)
    }

    /// The ones behind the number that was clicked. `counted`: how many are said after its name.
    fn drilled(
        &self,
        book: &Book,
        counted: impl Fn(usize) -> String,
        cx: &Context<Self>,
    ) -> Option<Div> {
        let drill = self.drill.as_ref()?;
        let deals = book.opportunities();
        let deals = deals.filter(|it| drill.ids.contains(&it.own.id));
        let deals: Vec<&Opportunity> = deals.collect();
        let name = format!("{}{}", drill.name, counted(deals.len()));
        Some(self.table("drill", name, &deals, book, cx))
    }

    // --- Filters -------------------------------------------------------------------------

    fn filter(&self, now: i64, cx: &Context<Self>) -> Filter {
        Filter::new(self.period, self.owner.read(cx).value(), now)
    }

    fn filters(&self, cx: &Context<Self>) -> Div {
        let names = Period::ALL.map(|period| SharedString::from(period.label()));
        let current = Period::ALL.iter().position(|it| *it == self.period);
        let view = cx.weak_entity();
        let current = current.unwrap_or_default();
        let periods = kit::tabs("periods", &names, current, move |ix, _, cx| {
            let _ = view.update(cx, |this, cx| {
                this.period = Period::ALL[ix];
                cx.notify();
            });
        });
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_3()
            .child(periods)
            .child(div().w(px(220.)).child(self.owner.clone()))
    }

    fn totals(&self, totals: &[Totals], cx: &Context<Self>) -> Div {
        if totals.is_empty() {
            return parts::empty("No hay oportunidades con fecha de cierre en este periodo.");
        }
        let several = totals.len() > 1;
        let lines = totals.iter().enumerate().map(|(line, total)| {
            let stats = Bucket::SHOWN.into_iter().enumerate().map(|(ix, bucket)| {
                let (sum, currency) = (total.of(bucket), &total.currency);
                let label = match several {
                    true => format!("{} · {currency}", bucket.label()),
                    false => bucket.label().to_owned(),
                };
                let tone = match bucket {
                    Bucket::Won => theme::ACCENT,
                    Bucket::In(_) => theme::TEXT,
                };
                let hint = Some(deals(sum.ids.len()));
                let name = format!("{} · {currency}", bucket.label());
                let id = SharedString::from(format!("total-{line}-{ix}"));
                parts::stat(id, label, money(sum.amount, currency), hint, tone, true)
                    .on_click(self.drills(name, sum.ids.clone(), cx))
            });
            parts::beside(165., stats)
        });
        let apart = several.then(|| kit::small("Los totales no se suman entre monedas."));
        div()
            .flex()
            .flex_col()
            .gap_2()
            .children(lines)
            .children(apart)
    }

    // --- The forecast --------------------------------------------------------------------

    pub(super) fn forecast(&self, book: &Book, cx: &Context<Self>) -> Div {
        let filter = self.filter(now_ms(), cx);
        let totals = forecast(book.opportunities(), &filter);
        // Of what is said to be sure or likely, what nothing shows to be.
        let unsure = book.opportunities().filter(|it| {
            let counted = matches!(it.forecast_category, Category::Commit | Category::BestCase);
            filter.has(it) && counted && !book.gaps(&it.own.id).is_empty()
        });
        let mut unsure: Vec<&Opportunity> = unsure.collect();
        unsure.sort_by(|a, b| b.amount.total_cmp(&a.amount));
        let name = format!(
            "En riesgo o sin evidencia entre lo comprometido y lo adicional ({})",
            unsure.len()
        );
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(self.filters(cx))
            .child(self.totals(&totals, cx))
            .children(self.drilled(book, |count| format!(": {}", deals(count)), cx))
            .child(self.table("unsure", name, &unsure, book, cx))
            .child(kit::small(
                "Cada oportunidad cuenta una sola vez, en su categoría de pronóstico (o como \
                 cerrada ganada). Las perdidas y las que no tienen fecha de cierre en el periodo \
                 no entran.",
            ))
    }

    // --- The panel of one ----------------------------------------------------------------

    pub(super) fn panel(&self, book: &Book, cx: &Context<Self>) -> Div {
        let (me, now) = (self.host.me(cx), now_ms());
        // What the demo has is nobody's: everyone sees it as an example.
        let mine: Vec<&Record> = book.mine(me).collect();
        let accounts = mine.iter().filter_map(|record| match record {
            Record::Account(it) => Some(it),
            _ => None,
        });
        let accounts: Vec<&Account> = accounts.collect();
        if accounts.is_empty() {
            let demo = kit::link("to-demo", "Carga la demo guiada")
                .font_weight(FontWeight::SEMIBOLD)
                .on_click(self.goes(Place::tab(Tab::Demo), cx));
            return div()
                .py_6()
                .flex()
                .flex_wrap()
                .justify_center()
                .gap_1()
                .child(kit::muted("Aún no tienes clientes ni prospectos cargados."))
                .child(demo)
                .child(kit::muted("o agrega tu primer cliente en Clientes."));
        }
        let open = mine.iter().filter_map(|record| match record {
            Record::Opportunity(it) if it.stage.is_open() => Some(it),
            _ => None,
        });
        let open: Vec<&Opportunity> = open.collect();
        let risky = open
            .iter()
            .copied()
            .filter(|it| book.is_at_risk(&it.own.id));
        let risky: Vec<&Opportunity> = risky.collect();
        let meetings = mine.iter().filter_map(|record| match record {
            Record::Meeting(it) => Some(it),
            _ => None,
        });
        let mut next = upcoming(meetings, now);
        next.truncate(NEXT);
        let sum = total(open.iter().copied());
        let stats = [
            parts::stat(
                "mine",
                "Clientes en mi cartera",
                accounts.len().to_string(),
                None,
                theme::TEXT,
                true,
            )
            .on_click(self.goes(Place::tab(Tab::Accounts), cx)),
            parts::stat(
                "open",
                OPEN,
                open.len().to_string(),
                (!sum.is_empty()).then_some(sum),
                theme::TEXT,
                true,
            )
            .on_click(self.drills(OPEN.into(), ids_of(open.iter().copied()), cx)),
            parts::stat(
                "risky",
                RISKY,
                risky.len().to_string(),
                None,
                risk_tone(risky.len()),
                true,
            )
            .on_click(self.drills(
                "Oportunidades en riesgo".into(),
                ids_of(risky.iter().copied()),
                cx,
            )),
            parts::stat(
                "next",
                "Reuniones próximas",
                next.len().to_string(),
                None,
                theme::TEXT,
                false,
            ),
        ];
        let from = now - RECENT_DAYS * DAY_MS;
        let recent = book.changes().take_while(|it| it.at >= from);
        let recent = recent.filter(|it| mine.iter().any(|record| record.own().id == it.record_id));
        let recent = recent.take(RECENT).enumerate().map(|(ix, it)| {
            let place = Place::focus(&it.account_id, &it.record_id);
            self.change(ix, it, place, cx)
        });
        let recent: Vec<Div> = recent.collect();
        let recent = match recent.is_empty() {
            true => parts::empty("Sin cambios."),
            false => parts::rows(recent),
        };
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(parts::beside(165., stats))
            .children(self.drilled(book, |_| String::new(), cx))
            .child(parts::card(
                "Prioridades de la semana",
                [],
                self.first_ones(book, cx),
            ))
            .child(parts::beside(
                380.,
                [self.next_meetings(&next, cx), self.next_steps(&open, cx)],
            ))
            .child(parts::card("Cambios recientes (14 días)", [], recent))
    }

    fn first_ones(&self, book: &Book, cx: &Context<Self>) -> Div {
        let first = self.priorities.iter().take(PRIORITIES);
        let first = first.filter_map(|it| Some((it, book.account(&it.account_id)?)));
        let first = first.enumerate();
        let rows = first.map(|(ix, (it, account))| self.first_one(ix, it, account, cx));
        let rows: Vec<AnyElement> = rows.collect();
        match rows.is_empty() {
            true => parts::empty("Nada urgente esta semana."),
            false => div().flex().flex_col().gap_2().children(rows),
        }
    }

    fn first_one(
        &self,
        ix: usize,
        it: &Priority,
        account: &Account,
        cx: &Context<Self>,
    ) -> AnyElement {
        let id = account.own.id.as_str();
        let name = parts::leads("name", account.name.clone())
            .font_weight(FontWeight::SEMIBOLD)
            .on_click(self.goes(Place::account(id), cx));
        let reasons = it.reasons.iter().take(REASONS).enumerate();
        let reasons = reasons.map(|(ix, reason)| {
            let why = parts::leads(("reason", ix), format!("↗ {}", reason.text))
                .text_size(px(12.))
                .line_height(px(18.))
                .text_color(color(theme::MUTED))
                .tooltip(tip("Abrir el registro que lo justifica".into()))
                .on_click(self.goes(Place::focus(id, &reason.record_id), cx));
            div().flex().child(why)
        });
        div()
            .id(("priority", ix))
            .p(px(10.))
            .rounded_lg()
            .border_1()
            .border_color(color(theme::BORDER))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(numbered(ix + 1, 20.))
                    .child(name)
                    .children(account.own.demo.then(parts::demo_tag)),
            )
            .child(div().pt_1().pl(px(28.)).children(reasons))
            .into_any_element()
    }

    fn next_meetings(&self, next: &[&Meeting], cx: &Context<Self>) -> Div {
        let agenda = Writes::new(Flow::Agenda, "Agenda con preparación", About::default());
        let agenda = (next.len() > 1).then(|| self.writes(agenda, cx));
        let rows = next.iter().enumerate().map(|(ix, it)| {
            let prepare = Writes::new(
                Flow::Prep,
                "Preparar",
                About {
                    account_id: it.account_id.clone(),
                    opportunity_id: it.opportunity_id.clone(),
                    meeting_id: it.own.id.clone(),
                },
            );
            let when = it.at().map(parts::moment_at).unwrap_or_default();
            let title = parts::leads(("meeting", ix), it.title.clone())
                .on_click(self.goes(Place::focus(&it.account_id, &it.own.id), cx));
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(title)
                        .child(kit::small(when)),
                )
                .child(self.writes(prepare, cx))
        });
        let content = match next.is_empty() {
            true => parts::empty("Sin reuniones agendadas."),
            false => parts::rows(rows),
        };
        parts::card("Próximas reuniones", agenda, content)
    }

    fn next_steps(&self, open: &[&Opportunity], cx: &Context<Self>) -> Div {
        let steps = open.iter().filter(|it| !it.next_step.is_empty());
        let mut steps: Vec<&&Opportunity> = steps.collect();
        // The ones without a date, last.
        steps.sort_by_cached_key(|it| match it.next_step_date.as_str() {
            "" => "9".to_owned(),
            day => day.to_owned(),
        });
        steps.truncate(NEXT);
        let rows = steps.iter().enumerate().map(|(ix, it)| {
            let day = match it.next_step_date.as_str() {
                "" => "sin fecha".to_owned(),
                day => day_of(day),
            };
            div()
                .child(
                    parts::leads(("step", ix), it.next_step.clone())
                        .on_click(self.goes(Place::focus(&it.account_id, &it.own.id), cx)),
                )
                .child(kit::small(format!("{} · {day}", it.name)))
        });
        let content = match steps.is_empty() {
            true => parts::empty("Ninguna oportunidad tiene un próximo paso."),
            false => parts::rows(rows),
        };
        parts::card("Próximas acciones", [], content)
    }

    // --- The team ------------------------------------------------------------------------

    pub(super) fn leadership(&self, book: &Book, cx: &Context<Self>) -> Div {
        if !self.is_leader(cx) {
            return parts::empty(
                "El panel de liderazgo es para los admins. Tu cartera está en «Mi panel» y tu \
                 pronóstico en «Pronóstico».",
            );
        }
        let filter = self.filter(now_ms(), cx);
        let scoped = book.opportunities().filter(|it| filter.has(it));
        let scoped: Vec<&Opportunity> = scoped.collect();
        let open = scoped.iter().copied().filter(|it| it.stage.is_open());
        let open: Vec<&Opportunity> = open.collect();
        let risky = open
            .iter()
            .copied()
            .filter(|it| book.is_at_risk(&it.own.id));
        let risky: Vec<&Opportunity> = risky.collect();
        let strategic = book.accounts().filter(|it| {
            it.strategic && (filter.owner_id.is_empty() || it.own.owner_id == filter.owner_id)
        });
        let strategic: Vec<&Account> = strategic.collect();
        let stats = [
            parts::stat(
                "open",
                OPEN,
                open.len().to_string(),
                None,
                theme::TEXT,
                true,
            )
            .on_click(self.drills(OPEN.into(), ids_of(open.iter().copied()), cx)),
            parts::stat(
                "risky",
                RISKY,
                risky.len().to_string(),
                None,
                risk_tone(risky.len()),
                true,
            )
            .on_click(self.drills(RISKY.into(), ids_of(risky.iter().copied()), cx)),
            parts::stat(
                "strategic",
                "Clientes estratégicos",
                strategic.len().to_string(),
                None,
                theme::TEXT,
                false,
            ),
        ];
        let totals = forecast(scoped.iter().copied(), &Filter::default());
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(self.filters(cx))
            .child(self.totals(&totals, cx))
            .child(parts::beside(165., stats))
            .children(self.drilled(book, |count| format!(": {count}"), cx))
            .child(self.strategic(&strategic, book, cx))
            .child(self.by_service(&open, cx))
            .child(self.team(&scoped, book, cx))
    }

    fn strategic(&self, accounts: &[&Account], book: &Book, cx: &Context<Self>) -> Div {
        let rows = accounts.iter().enumerate().map(|(ix, it)| {
            let id = it.own.id.as_str();
            let open = book.opportunities();
            let open = open.filter(|deal| deal.account_id == id && deal.stage.is_open());
            let open: Vec<&Opportunity> = open.collect();
            let gaps = open.iter().flat_map(|deal| book.gaps(&deal.own.id));
            let risks = gaps.filter(|gap| gap.risk).count();
            let says = match risks {
                0 => "Sin riesgos".to_owned(),
                risks => parts::count(risks, "riesgo", "riesgos"),
            };
            let count = parts::count(open.len(), "oportunidad abierta", "oportunidades abiertas");
            pressable(("strategic", ix))
                .flex()
                .items_center()
                .gap_2()
                .on_click(self.goes(Place::account(id), cx))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(div().min_w_0().child(it.name.clone()))
                                .children(it.own.demo.then(parts::demo_tag)),
                        )
                        .child(kit::small(parts::joined([
                            it.own.owner_name.as_str(),
                            count.as_str(),
                        ]))),
                )
                .child(kit::chip(says, risk_tone(risks)))
        });
        let content = match accounts.is_empty() {
            true => parts::empty("Ningún cliente marcado como estratégico."),
            false => parts::rows(rows),
        };
        parts::card("Clientes estratégicos", [], content)
    }

    fn by_service(&self, open: &[&Opportunity], cx: &Context<Self>) -> Div {
        // The ones nobody has said, last.
        let services = Service::ALL.iter().filter(|it| **it != Service::Unknown);
        let services = services.chain([&Service::Unknown]);
        let rows = services.filter_map(|service| {
            let theirs = open.iter().copied().filter(|it| it.service == *service);
            let theirs: Vec<&Opportunity> = theirs.collect();
            let label = match service {
                Service::Unknown => "Sin servicio definido",
                service => service.label(),
            };
            (!theirs.is_empty()).then(|| {
                pressable(label)
                    .flex()
                    .items_center()
                    .gap_2()
                    .on_click(self.drills(label.into(), ids_of(theirs.iter().copied()), cx))
                    .child(div().child(label))
                    .child(kit::small(format!("· {}", deals(theirs.len()))).flex_1())
                    .child(kit::strong(total(theirs.iter().copied())))
            })
        });
        let content = match open.is_empty() {
            true => parts::empty("Sin oportunidades abiertas en el periodo."),
            false => parts::rows(rows),
        };
        parts::card(
            "Por línea de servicio (oportunidades abiertas)",
            [],
            content,
        )
    }

    fn team(&self, scoped: &[&Opportunity], book: &Book, cx: &Context<Self>) -> Div {
        const WIDTH: f32 = 118.;
        // Everyone who has any, also out of the period.
        let mut reps: Vec<Rep> = Vec::new();
        for it in book.opportunities() {
            if reps.iter().any(|rep| rep.id == it.own.owner_id) {
                continue;
            }
            let theirs = scoped.iter().copied();
            let theirs = theirs.filter(|deal| deal.own.owner_id == it.own.owner_id);
            let theirs: Vec<&Opportunity> = theirs.collect();
            let open = theirs.iter().copied().filter(|deal| deal.stage.is_open());
            let open: Vec<&Opportunity> = open.collect();
            let risky = open.iter().copied();
            let risky = risky.filter(|deal| book.is_at_risk(&deal.own.id));
            reps.push(Rep {
                id: &it.own.owner_id,
                name: &it.own.owner_name,
                totals: forecast(theirs.iter().copied(), &Filter::default()),
                risky: risky.collect(),
                open,
            });
        }
        let rows = reps.iter().enumerate().map(|(ix, rep)| {
            let owner = rep.id.to_owned();
            let name = parts::leads(("rep", ix), rep.name.to_owned())
                .font_weight(FontWeight::MEDIUM)
                .tooltip(tip("Filtrar por este responsable".into()))
                .on_click(cx.listener(move |this, _, _, cx| {
                    let owner = owner.clone();
                    this.owner.update(cx, |select, cx| select.set(owner, cx));
                    cx.notify();
                }));
            let number = |id: &'static str, what: &str, deals: &[&Opportunity]| {
                parts::leads((id, ix), deals.len().to_string()).on_click(self.drills(
                    format!("{what} de {}", rep.name),
                    ids_of(deals.iter().copied()),
                    cx,
                ))
            };
            let risky = number("rep-risky", RISKY, &rep.risky);
            let risky = match rep.risky.is_empty() {
                true => risky,
                false => risky
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(color(theme::DANGER)),
            };
            let cells = [
                name.into_any_element(),
                rep.sum(Category::Commit).into_any_element(),
                rep.sum(Category::BestCase).into_any_element(),
                number("rep-open", "Abiertas", &rep.open).into_any_element(),
                risky.into_any_element(),
            ];
            parts::table_row(cells, WIDTH)
                .border_t_1()
                .border_color(tint(theme::BORDER, 0.6))
        });
        let head = [
            "Responsable",
            "Comprometido",
            "Adicional",
            "Abiertas",
            RISKY,
        ];
        let content = match reps.is_empty() {
            true => parts::empty("Sin oportunidades todavía."),
            false => div().child(parts::table_head(&head, WIDTH)).children(rows),
        };
        parts::card("Desempeño del equipo", [], content)
    }
}

/// A row that opens something.
fn pressable(id: impl Into<gpui::ElementId>) -> gpui::Stateful<Div> {
    div()
        .id(id)
        .px_1()
        .rounded_md()
        .cursor_pointer()
        .hover(|s| s.bg(color(theme::HOVER)))
}

/// Its place in a list.
pub(super) fn numbered(place: usize, side: f32) -> Div {
    div()
        .flex_none()
        .size(px(side))
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .bg(tint(theme::PRIMARY, 0.2))
        .text_size(px(12.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(color(theme::ACCENT))
        .child(place.to_string())
}
