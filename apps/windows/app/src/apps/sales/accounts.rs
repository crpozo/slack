//! The clients and, inside one, everything that hangs from it. What the assistant writes starts
//! where the work is: a meeting is prepared from the meeting, and the business case and the
//! strategy come from the opportunity. The web's `Accounts.tsx`.

use gpui::{
    AnyElement, Context, Div, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use serde_json::{Map, Value};
use slack_core::api::normalize_for_search;
use slack_core::apps::insights::plain;
use slack_core::apps::sales::book::Book;
use slack_core::apps::sales::forecast::total;
use slack_core::apps::sales::form::new_id;
use slack_core::apps::sales::place::Place;
use slack_core::apps::sales::text::{csv, day_of, moment, money, utc_day};
use slack_core::apps::sales::{
    About, Account, Change, Contact, Flow, Kind, Meeting, Opportunity, Part, Project, Record,
    Service, Stage, Tone, field_label, value_label,
};
use slack_core::dates::{self, now_ms};

use super::record_form::Target;
use super::work::{change, save_file};
use super::{Sales, Writes, parts};
use crate::apps::AppEvent;
use crate::theme::{self, color, tint};
use crate::ui::message::copyable;
use crate::ui::{kit, tip};

/// So many clients, or changes, are drawn at first: the rest, when they are asked for.
pub const DRAWN: usize = 60;
/// From this width of the window on, the clients go in two columns.
const WIDE: f32 = 1000.;

impl Sales {
    // --- The list ------------------------------------------------------------------------

    /// The ones the filters leave, by name.
    fn found<'a>(&self, book: &'a Book, cx: &Context<Self>) -> Vec<&'a Account> {
        let (kept, segment) = (self.kept.read(cx).value(), self.segment.read(cx).value());
        let wanted = self.query.read(cx).value().to_lowercase();
        let me = self.host.me(cx);
        let accounts = book.accounts().filter(|it| {
            let kept = match kept {
                "mias" => it.own.owner_id == me,
                "seguimiento" => it.watchers.iter().any(|id| id == me),
                "estrategicas" => it.strategic,
                _ => true,
            };
            let grouped = segment.is_empty() || it.segment() == segment;
            let text = || format!("{} {} {}", it.name, it.industry, it.country);
            kept && grouped && (wanted.is_empty() || text().to_lowercase().contains(&wanted))
        });
        let mut found: Vec<&Account> = accounts.collect();
        found.sort_by_cached_key(|it| normalize_for_search(&it.name));
        found
    }

    fn save_accounts(&mut self, cx: &mut Context<Self>) {
        let Some(book) = self.book(cx) else { return };
        let rows = self.found(book, cx).into_iter().map(|it| {
            vec![
                it.name.clone(),
                it.domain.clone(),
                it.industry.clone(),
                it.size.clone(),
                it.country.clone(),
                it.segment.clone(),
                it.status.label().to_owned(),
                it.own.owner_name.clone(),
                it.own.source.clone(),
                it.own.source_date.clone(),
            ]
        });
        let table = csv(
            &[
                "Empresa",
                "Sitio",
                "Industria",
                "Tamaño",
                "País",
                "Segmento",
                "Estado",
                "Responsable",
                "Fuente",
                "Fecha de la fuente",
            ],
            rows,
        );
        let host = self.host.clone();
        save_file(&host, "clientes.csv".into(), move || table.into_bytes(), cx);
    }

    /// A project of the app becomes a client: called like it, and with its hours.
    fn adopt(&mut self, project: &Project, window: &mut Window, cx: &mut Context<Self>) {
        if self.adopting.is_some() {
            return;
        }
        self.adopting = Some(project.channel_id.clone());
        cx.notify();
        let now = now_ms();
        let source = format!("Canal #{} de la plataforma", project.name);
        let values = [
            ("id", new_id(Kind::Account, now)),
            ("kind", Kind::Account.id().to_owned()),
            ("name", project.name.clone()),
            ("status", "cliente".to_owned()),
            ("channelId", project.channel_id.clone()),
            ("source", source),
            ("sourceDate", utc_day(now)),
        ];
        let values = values.map(|(key, value)| (key.to_owned(), Value::String(value)));
        let values: Map<String, Value> = values.into_iter().collect();
        let api = self.host.api.clone();
        let what = async move { api.save_sales_record(values).await };
        let work = self.work.clone();
        change(&work, what, window, cx, |this, done, window, cx| {
            this.adopting = None;
            match done {
                Ok(record) => this.go(Place::of(&record), window, cx),
                Err(err) => cx.emit(AppEvent::Toast(err.message)),
            }
            cx.notify();
        });
    }

    pub(super) fn accounts(&self, book: &Book, window: &Window, cx: &Context<Self>) -> Div {
        let found = self.found(book, cx);
        let none = found.is_empty();
        let select = |select: &gpui::Entity<kit::Select>, width: f32| {
            div().flex_none().w(px(width)).child(select.clone())
        };
        let export = parts::button("export", "Exportar CSV", false).on_click(cx.listener(
            move |this, _, _, cx| {
                if !none {
                    this.save_accounts(cx);
                }
            },
        ));
        let new = parts::button("new-account", "+ Cliente", true).on_click(cx.listener(
            |this, _, window, cx| this.open_form(Target::new(Kind::Account), window, cx),
        ));
        let bar = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .child(kit::search(&self.query).flex_1().min_w(px(200.)))
            .child(select(&self.kept, 200.))
            .child(select(&self.segment, 200.))
            .child(kit::off_if(none, export))
            .child(new);
        let loose = book.loose_projects();
        let loose = (!loose.is_empty()).then(|| self.loose(&loose, cx));
        let left = found.len().saturating_sub(self.drawn);
        let more = (left > 0).then(|| {
            let more = parts::button("more", format!("Mostrar {left} más"), false).on_click(
                cx.listener(|this, _, _, cx| {
                    this.drawn = usize::MAX;
                    cx.notify();
                }),
            );
            div().flex().justify_center().child(more)
        });
        let columns = if window.viewport_size().width >= px(WIDE) {
            2
        } else {
            1
        };
        let cards = found.iter().take(self.drawn).enumerate();
        let cards = cards.map(|(ix, it)| self.account_card(ix, book, it, cx));
        let cards = div().grid().grid_cols(columns).gap_2().children(cards);
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(kit::small(
                "Las empresas a las que vendes (clientes y prospectos), con sus contactos, \
                 oportunidades y reuniones. No son usuarios de la app: todo el equipo de \
                 MindfulTech ya tiene acceso a Ventas con su usuario de siempre.",
            ))
            .child(bar)
            .children(loose)
            .child(match none {
                true => parts::empty(
                    "No hay clientes aquí. Crea uno, impórtalos desde Prospección o carga la \
                     demo guiada.",
                ),
                false => cards,
            })
            .children(more)
    }

    fn account_card(&self, ix: usize, book: &Book, it: &Account, cx: &Context<Self>) -> AnyElement {
        let id = it.own.id.as_str();
        let open = book.opportunities();
        let open = open.filter(|deal| deal.account_id == id && deal.stage.is_open());
        let open: Vec<&Opportunity> = open.collect();
        let open = match open.len() {
            0 => "Sin oportunidades abiertas".to_owned(),
            count => format!(
                "{} · {}",
                parts::count(count, "oportunidad abierta", "oportunidades abiertas"),
                total(open)
            ),
        };
        let about = parts::joined([
            it.industry.as_str(),
            it.country.as_str(),
            it.own.owner_name.as_str(),
        ]);
        div()
            .id(("account", ix))
            .min_w_0()
            .p_3()
            .rounded_lg()
            .border_1()
            .border_color(color(theme::BORDER))
            .cursor_pointer()
            .hover(|s| s.bg(color(theme::HOVER)))
            .child(name_of(it))
            .child(kit::small(about).pt(px(2.)))
            .child(div().pt_1().text_size(px(12.)).child(open))
            .on_click(self.goes(Place::account(id), cx))
            .into_any_element()
    }

    /// The channels with work for a client that isn't here yet.
    fn loose(&self, projects: &[&Project], cx: &Context<Self>) -> Div {
        let busy = self.adopting.as_deref();
        let rows = projects.iter().enumerate().map(|(ix, project)| {
            let label = match busy == Some(project.channel_id.as_str()) {
                true => "Creando…",
                false => "Crear cliente",
            };
            let hours = format!(
                "{} h en 30 días · {} h en total",
                plain(project.hours30),
                plain(project.hours_total)
            );
            let clients = project.client_names.join(", ");
            let adopted = Project::clone(project);
            let adopt = parts::button(("adopt", ix), label, true)
                .on_click(cx.listener(move |this, _, window, cx| this.adopt(&adopted, window, cx)));
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(div().truncate().child(format!("#{}", project.name)))
                        .child(kit::small(parts::joined([hours.as_str(), &clients]))),
                )
                .child(kit::off_if(busy.is_some(), adopt))
        });
        let name = format!(
            "Proyectos de la plataforma sin cliente en Sales ({})",
            projects.len()
        );
        let about = "Canales donde ya se trabaja para un cliente (hay horas registradas o \
                     personas externas). Crea el cliente con un clic para llevar su relación, \
                     renovaciones y ampliaciones.";
        let content = div()
            .child(kit::small(about).pb_1())
            .child(parts::rows(rows));
        parts::card(name, [], content)
    }

    // --- One of them ---------------------------------------------------------------------

    /// It is on this person's list, or not any more.
    fn follow(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let me = self.host.me(cx).to_owned();
        let account = self.book(cx).and_then(|book| book.account(id));
        let Some(mut account) = account.cloned() else {
            return;
        };
        match account.watchers.iter().position(|it| *it == me) {
            Some(at) => drop(account.watchers.remove(at)),
            None => account.watchers.push(me),
        }
        let values = Record::Account(account).values();
        let api = self.host.api.clone();
        let what = async move { api.save_sales_record(values).await };
        let work = self.work.clone();
        change(&work, what, window, cx, |_, done, _, cx| {
            if let Err(err) = done {
                cx.emit(AppEvent::Toast(err.message));
            }
        });
    }

    pub(super) fn account(&self, book: &Book, it: &Account, cx: &Context<Self>) -> Div {
        let id = it.own.id.as_str();
        let about = About {
            account_id: id.to_owned(),
            ..About::default()
        };
        let outreach = Writes::new(
            Flow::Outreach,
            "Investigar y primer contacto",
            about.clone(),
        )
        .asking(
            "¿A quién le escribes y por qué canal? (también un socio o un referido)",
            "Destinatario: Marta Salazar, Gerente de Operaciones. Nos refirió…",
        );
        let quotes = Writes::new(Flow::Quotes, "Buscar citas textuales", about).asking(
            "¿Sobre qué tema buscas evidencia?",
            "integración con el ERP",
        );
        let notes =
            (!it.notes.is_empty()).then(|| kit::grey(copyable("account-notes", it.notes.clone())));
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(self.account_head(it, cx))
            .children(notes)
            .children(book.project(&it.channel_id).map(|it| self.project(it, cx)))
            .child(parts::line([
                self.writes(outreach, cx),
                self.writes(quotes, cx),
            ]))
            .child(self.deals(book, it, cx))
            .child(self.meetings(book, it, cx))
            .child(self.contacts(book, it, cx))
            .child(self.signals(book, it, cx))
    }

    fn account_head(&self, it: &Account, cx: &Context<Self>) -> Div {
        let id = it.own.id.clone();
        let me = self.host.me(cx);
        let follow = match it.watchers.iter().any(|id| id == me) {
            true => "★ En seguimiento",
            false => "☆ Seguir",
        };
        let follow = parts::button("follow", follow, false)
            .tooltip(tip("Tu lista de seguimiento".into()))
            .on_click(cx.listener(move |this, _, window, cx| this.follow(&id, window, cx)));
        let owner = format!("Responsable: {}", it.own.owner_name);
        let about = parts::joined([
            it.industry.as_str(),
            it.size.as_str(),
            it.country.as_str(),
            owner.as_str(),
        ]);
        let source = (!it.own.source.is_empty()).then(|| {
            let day = match it.own.source_date.as_str() {
                "" => String::new(),
                day => format!(" ({})", day_of(day)),
            };
            kit::small(format!("Fuente: {}{day}", it.own.source))
        });
        let back = parts::leads("back", "← Todos los clientes")
            .text_size(px(12.))
            .text_color(color(theme::MUTED))
            .on_click(self.goes(Place::account(""), cx));
        div()
            .flex()
            .items_start()
            .gap_3()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(div().flex().child(back))
                    .child(name_of(it).text_size(px(18.)).py_1())
                    .child(kit::small(about))
                    .children(source),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .gap(px(6.))
                    .child(follow)
                    .child(self.edits(&it.own.id, "Editar", cx)),
            )
    }

    /// The channel where it is worked for this client, and what its hours say.
    fn project(&self, it: &Project, cx: &Context<Self>) -> Div {
        let path = format!("/app/{}", it.channel_id);
        let open = parts::button("channel", "Abrir el canal", false)
            .on_click(cx.listener(move |_, _, _, cx| cx.emit(AppEvent::Go(path.clone()))));
        let before = format!("{} h los 30 anteriores", plain(it.hours_prev30));
        let people = parts::count(it.people.unsigned_abs() as usize, "persona", "personas");
        let mut stats = vec![
            parts::stat(
                "hours",
                "Horas, últimos 30 días",
                format!("{} h", plain(it.hours30)),
                Some(before),
                theme::TEXT,
                false,
            ),
            parts::stat(
                "all-hours",
                "Horas en total",
                format!("{} h", plain(it.hours_total)),
                Some(people),
                theme::TEXT,
                false,
            ),
        ];
        // Only the admins are told.
        if let Some(billed) = it.billed30 {
            let label = "Facturable, 30 días";
            let billed = money(billed, "USD");
            stats.push(parts::stat(
                "billed",
                label,
                billed,
                None,
                theme::ACCENT,
                false,
            ));
        }
        if let Some(billed) = it.billed_total {
            let label = "Facturable en total";
            let billed = money(billed, "USD");
            stats.push(parts::stat(
                "all-billed",
                label,
                billed,
                None,
                theme::TEXT,
                false,
            ));
        }
        let last = match it.last_entry.as_str() {
            "" => "Último registro: ninguno".to_owned(),
            day => format!("Último registro: {}", day_of(day)),
        };
        let clients = match it.client_names.is_empty() {
            true => String::new(),
            false => format!("Cliente en el canal: {}", it.client_names.join(", ")),
        };
        let private = match it.billed30 {
            Some(_) => "Los montos solo los ven los admins",
            None => "",
        };
        let signals = it.signals().into_iter().map(|(text, tone)| {
            let says = match tone {
                Tone::Good => "Oportunidad",
                Tone::Warn => "Revisar",
                Tone::Bad => "Atención",
            };
            div()
                .flex()
                .items_start()
                .gap_2()
                .child(kit::chip(says, parts::tone_of(tone)))
                .child(div().flex_1().min_w_0().child(text))
        });
        let content = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(parts::beside(165., stats))
            .child(kit::small(parts::joined([
                last.as_str(),
                clients.as_str(),
                private,
            ])))
            .children(signals);
        let name = format!("Proyecto en la plataforma · #{}", it.name);
        parts::card(name, [open.into_any_element()], content)
    }

    // --- Its opportunities ---------------------------------------------------------------

    fn deals(&self, book: &Book, account: &Account, cx: &Context<Self>) -> Div {
        let id = account.own.id.as_str();
        let deals = book.opportunities().filter(|it| it.account_id == id);
        let deals: Vec<&Opportunity> = deals.collect();
        let add = self.adds(Kind::Opportunity, "+ Oportunidad", id, cx);
        let name = format!("Oportunidades ({})", deals.len());
        let content = match deals.is_empty() {
            true => parts::empty("Sin oportunidades."),
            false => {
                let deals = deals.iter().enumerate();
                let deals = deals.map(|(ix, it)| self.deal(ix, book, it, cx));
                div().flex().flex_col().gap_2().children(deals)
            }
        };
        parts::card(name, [add], content)
    }

    fn deal(&self, ix: usize, book: &Book, it: &Opportunity, cx: &Context<Self>) -> AnyElement {
        let id = it.own.id.as_str();
        let focused = self.place.focus == id;
        let stage = match it.stage {
            Stage::Won => theme::ACCENT,
            Stage::Lost => theme::MUTED,
            _ => theme::SKY,
        };
        let mut name = vec![
            kit::strong(it.name.clone()).min_w_0().into_any_element(),
            kit::chip(it.stage.label(), stage).into_any_element(),
        ];
        if it.stage.is_open() {
            let category = kit::chip(it.forecast_category.label(), theme::MUTED);
            name.push(category.into_any_element());
        }
        if it.service != Service::Unknown {
            let service = kit::chip(it.service.label(), theme::ACCENT);
            name.push(service.into_any_element());
        }
        let closes = format!("cierre {}", day_of(&it.close_date));
        let step = match (it.next_step.as_str(), it.next_step_date.as_str()) {
            ("", _) => String::new(),
            (step, "") => format!("próximo paso: {step}"),
            (step, day) => format!("próximo paso: {step} ({})", day_of(day)),
        };
        let about = parts::joined([it.own.owner_name.as_str(), closes.as_str(), step.as_str()]);
        let gaps = book.gaps(id).iter();
        let gaps = gaps
            .map(|gap| parts::note(gap.text.clone(), parts::gap_tone(gap.risk)).into_any_element());
        let gaps = parts::line(gaps).pt_2();
        let written = [
            ("Criterios", &it.criteria),
            ("Proceso", &it.process),
            ("Riesgos", &it.risks),
        ];
        let written = written.into_iter().filter(|(_, text)| !text.is_empty());
        let written = written.map(|(name, text)| kit::small(format!("{name}: {text}")));
        let refs = || About {
            account_id: it.account_id.clone(),
            opportunity_id: id.to_owned(),
            ..About::default()
        };
        let strategy = Writes::new(Flow::Strategy, "Estrategia", refs()).main(true);
        let deck = Writes::new(Flow::Deck, "Presentación comercial", refs()).asking(
            "Brief, propuesta aprobada o datos para la presentación, y para quién es",
            "Audiencia: gerente financiero.\nPega aquí el brief o la propuesta aprobada…",
        );
        let rivals = Writes::new(Flow::Competitive, "Inteligencia competitiva", refs()).asking(
            "Criterios de compra del cliente y proveedores a comparar",
            "Criterios: integración con ERP, soporte local, costo total…",
        );
        let opened = id.to_owned();
        let roi = parts::button("roi", "Caso de negocio y ROI", false)
            .on_click(cx.listener(move |this, _, window, cx| this.open_roi(&opened, window, cx)))
            .into_any_element();
        let actions = [
            self.writes(strategy, cx),
            roi,
            self.writes(deck, cx),
            self.writes(rivals, cx),
            self.edits(id, "Editar", cx),
        ];
        let edge = if focused {
            theme::PRIMARY
        } else {
            theme::BORDER
        };
        div()
            .id(("deal", ix))
            .relative()
            .p_3()
            .rounded_lg()
            .border_1()
            .border_color(color(edge))
            .children(focused.then(|| self.brings_into_view()))
            .child(
                div()
                    .flex()
                    .items_start()
                    .gap_3()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(parts::line(name))
                            .child(kit::small(about).pt(px(2.))),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_size(px(18.))
                            .font_weight(FontWeight::BOLD)
                            .child(money(it.amount, &it.currency)),
                    ),
            )
            .child(gaps)
            .children(written)
            .child(parts::line(actions).pt_2())
            .into_any_element()
    }

    // --- Its meetings and its people -----------------------------------------------------

    fn meetings(&self, book: &Book, account: &Account, cx: &Context<Self>) -> Div {
        let id = account.own.id.as_str();
        let meetings = book.meetings().filter(|it| it.account_id == id);
        let mut meetings: Vec<&Meeting> = meetings.collect();
        meetings.sort_by(|a, b| b.date.cmp(&a.date));
        let deal = book.opportunities().find(|it| it.account_id == id);
        let deal = deal.map(|it| it.own.id.clone()).unwrap_or_default();
        let of = id.to_owned();
        let add = parts::button("new-meeting", "+ Reunión", false)
            .on_click(cx.listener(move |this, _, window, cx| {
                let target = Target {
                    opportunity_id: deal.clone(),
                    ..Target::of(Kind::Meeting, &of)
                };
                this.open_form(target, window, cx);
            }))
            .into_any_element();
        let name = format!("Reuniones ({})", meetings.len());
        let now = now_ms();
        let content = match meetings.is_empty() {
            true => parts::empty("Sin reuniones."),
            false => parts::rows(meetings.iter().map(|it| self.meeting(it, now, cx))),
        };
        parts::card(name, [add], content)
    }

    fn meeting(&self, it: &Meeting, now: i64, cx: &Context<Self>) -> Div {
        let id = it.own.id.as_str();
        let focused = self.place.focus == id;
        let next = it.at().is_some_and(|at| at > now);
        let state = match next {
            true => kit::chip("Próxima", theme::SKY),
            false => kit::chip("Realizada", theme::MUTED),
        };
        let when = it.at().map_or_else(|| it.date.clone(), parts::moment_at);
        let refs = || About {
            account_id: it.account_id.clone(),
            opportunity_id: it.opportunity_id.clone(),
            meeting_id: id.to_owned(),
        };
        let prepare = Writes::new(Flow::Prep, "Preparar", refs()).main(next);
        let follow = match it.notes.is_empty() {
            true => self.edits(id, "Agregar notas", cx),
            false => {
                let follow = Writes::new(Flow::FollowUp, "Seguimiento", refs());
                self.writes(follow.main(!next), cx)
            }
        };
        let row = div()
            .relative()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .children(focused.then(|| self.brings_into_view()))
            .child(
                div()
                    .flex_1()
                    .min_w(px(220.))
                    .child(parts::line([
                        div()
                            .min_w_0()
                            .font_weight(FontWeight::MEDIUM)
                            .child(it.title.clone())
                            .into_any_element(),
                        state.into_any_element(),
                    ]))
                    .child(kit::small(parts::joined([
                        when.as_str(),
                        it.attendees.as_str(),
                    ]))),
            )
            .child(parts::line([
                self.writes(prepare, cx),
                follow,
                self.edits(id, "Editar", cx),
            ]));
        lit(row, focused)
    }

    fn contacts(&self, book: &Book, account: &Account, cx: &Context<Self>) -> Div {
        let id = account.own.id.as_str();
        let contacts = book.contacts().filter(|it| it.account_id == id);
        let contacts: Vec<&Contact> = contacts.collect();
        let add = self.adds(Kind::Contact, "+ Contacto", id, cx);
        let name = format!("Contactos ({})", contacts.len());
        let content = match contacts.is_empty() {
            true => parts::empty("Sin contactos."),
            false => parts::rows(contacts.iter().map(|it| self.contact(it, cx))),
        };
        parts::card(name, [add], content)
    }

    fn contact(&self, it: &Contact, cx: &Context<Self>) -> Div {
        let id = it.own.id.as_str();
        let focused = self.place.focus == id;
        let known = !it.name.is_empty();
        let name = if known {
            it.name.clone()
        } else {
            "Persona por identificar".to_owned()
        };
        let title = match it.title.as_str() {
            "" => "sin cargo",
            title => title,
        };
        let role = (it.role != Part::Unknown).then(|| {
            let tone = if it.role == Part::Decides {
                theme::ACCENT
            } else {
                theme::MUTED
            };
            kit::chip(it.role.label(), tone)
        });
        let row = div()
            .relative()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .children(focused.then(|| self.brings_into_view()))
            .child(
                div()
                    .flex_1()
                    .min_w(px(220.))
                    .child(div().font_weight(FontWeight::MEDIUM).child(name))
                    .child(
                        kit::grey(copyable(
                            SharedString::from(format!("contact-{id}")),
                            parts::joined([title, it.email.as_str()]),
                        ))
                        .text_size(px(12.))
                        .line_height(px(17.)),
                    ),
            )
            .children((!known).then(|| kit::chip("Falta identificar al contacto", theme::WARNING)))
            .children(role)
            .child(self.edits(id, "Editar", cx));
        lit(row, focused)
    }

    // --- What changed --------------------------------------------------------------------

    fn signals(&self, book: &Book, account: &Account, cx: &Context<Self>) -> Div {
        let id = account.own.id.as_str();
        let since = self.since.read(cx).value();
        let since = since.map(dates::iso).unwrap_or_default();
        let from = moment(&since).unwrap_or(0);
        // Of its calls nothing is said here.
        let is_its = |change: &Change| match book.record(&change.record_id) {
            Some(Record::Account(it)) => it.own.id == id,
            Some(Record::Call(_)) | None => false,
            Some(record) => record.account_id() == Some(id),
        };
        let changes = book.changes().filter(|change| change.at >= from);
        let changes: Vec<&Change> = changes.filter(|change| is_its(change)).collect();
        let older = changes.len().saturating_sub(DRAWN);
        let older = (older > 0).then(|| {
            kit::small(format!(
                "Y {older} más antiguos. Elige una fecha más reciente para ver menos."
            ))
        });
        let changes = changes.into_iter().take(DRAWN).enumerate();
        let changes = changes.map(|(ix, change)| {
            let place = Place::focus(id, &change.record_id);
            self.change(ix, change, place, cx)
        });
        let changes: Vec<Div> = changes.collect();
        let about = About {
            account_id: id.to_owned(),
            ..About::default()
        };
        let sum_up = Writes::new(Flow::Signals, "Resumir estado", about).since(since);
        let actions = [
            kit::small("desde").into_any_element(),
            div()
                .w(px(172.))
                .child(self.since.clone())
                .into_any_element(),
            self.writes(sum_up, cx),
        ];
        let content = match changes.is_empty() {
            true => parts::empty("Sin cambios registrados desde esa fecha."),
            false => parts::rows(changes).children(older),
        };
        parts::card("Señales: qué cambió", actions, content)
    }

    /// One of the log of changes. `place`: where its record is.
    pub(super) fn change(&self, ix: usize, it: &Change, place: Place, cx: &Context<Self>) -> Div {
        let new = it.field == "creado";
        let field = if new {
            "Creado"
        } else {
            field_label(&it.field)
        };
        let label = parts::leads(("change", ix), it.label.clone())
            .font_weight(FontWeight::MEDIUM)
            .tooltip(tip("Abrir el registro".into()))
            .on_click(self.goes(place, cx));
        let values = (!new).then(|| {
            [
                kit::muted(value_label(&it.field, &it.from)).line_through(),
                div().child("→"),
                kit::strong(value_label(&it.field, &it.to)),
            ]
            .map(|it| it.min_w_0())
        });
        div()
            .flex()
            .items_start()
            .gap_2()
            .child(
                kit::small(parts::day_at(it.at))
                    .flex_none()
                    .w(px(92.))
                    .pt(px(2.)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_wrap()
                    .gap_x(px(6.))
                    .child(label)
                    .child(match new {
                        true => format!("· {field}"),
                        false => format!("· {field}:"),
                    })
                    .children(values.into_iter().flatten()),
            )
            .child(kit::small(it.by_name.clone()).flex_none().pt(px(2.)))
    }
}

/// Its name with how it is.
pub(super) fn name_of(it: &Account) -> Div {
    let mut items = vec![
        kit::strong(it.name.clone()).min_w_0().into_any_element(),
        kit::chip(it.status.label(), parts::status_tone(it.status)).into_any_element(),
    ];
    if it.strategic {
        items.push(kit::chip("Estratégica", theme::SKY).into_any_element());
    }
    if it.own.demo {
        items.push(parts::demo_tag().into_any_element());
    }
    parts::line(items)
}

/// A row that something led to.
pub(super) fn lit(row: Div, on: bool) -> Div {
    match on {
        true => row.px_2().rounded_md().bg(tint(theme::PRIMARY, 0.08)),
        false => row,
    }
}
