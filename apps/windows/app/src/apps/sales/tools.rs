//! Looking for clients, answering the ones there are with what the team knows, and the guided
//! demo. The web's `Tools.tsx`.

use gpui::{
    AnyElement, Context, Div, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use gpui_base::input::Textarea;
use slack_core::apps::sales::book::Book;
use slack_core::apps::sales::place::{Place, Tab};
use slack_core::apps::sales::text::{csv, day_of};
use slack_core::apps::sales::{
    About, Ask, Competitor, DEMO_ACCOUNT, DEMO_MEETING, DEMO_OPPORTUNITY, DEMO_PAST_MEETING, Doc,
    Flow, Kind, Lead, Own,
};

use super::accounts::lit;
use super::panels::numbered;
use super::record_form::Target;
use super::work::{change, save_file};
use super::{Sales, Writes, parts};
use crate::apps::AppEvent;
use crate::theme::{self, color, tint};
use crate::ui::kit;

const EXAMPLES: [&str; 3] = [
    "¿Cuánto cuesta y cuánto tarda un proyecto como este?",
    "¿Qué incluye el soporte después de la entrega?",
    "¿Con qué sistemas se pueden integrar?",
];

/// One of the guided demo's: who does it, what it is, and where it is seen.
struct Step {
    leader: bool,
    name: &'static str,
    about: &'static str,
    action: &'static str,
    place: Place,
    /// What the demo has already written, by its flow.
    result: &'static str,
}

impl Sales {
    // --- Prospecting ---------------------------------------------------------------------

    fn search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let ideal = self.ideal.read(cx).value();
        let sources = self.sources.read(cx).value();
        if ideal.trim().is_empty() || sources.trim().is_empty() {
            return;
        }
        let ask = Ask {
            flow: Flow::Discovery,
            input: format!("Perfil de cliente ideal:\n{ideal}\n\nFuentes:\n{sources}"),
            ..Ask::default()
        };
        // What is found shows under it.
        self.ask(ask, window, cx, |this, _, _, cx| {
            this.picked.clear();
            cx.notify();
        });
    }

    /// The ones of the segment that was chosen, each with its place.
    fn shown_leads(&self, cx: &Context<Self>) -> Vec<(usize, &Lead, bool)> {
        let segment = self.lead_segment.read(cx).value();
        let leads = self.leads.iter().enumerate();
        let leads = leads.map(|(ix, (lead, known))| (ix, lead, *known));
        let is_in = |lead: &Lead| segment.is_empty() || lead.industry == segment;
        leads.filter(|(_, lead, _)| is_in(lead)).collect()
    }

    fn save_leads(&mut self, cx: &mut Context<Self>) {
        let leads = self.shown_leads(cx).into_iter();
        let rows = leads.map(|(_, it, _)| {
            let contact = match it.contact_name.as_str() {
                "" => "(por identificar)",
                name => name,
            };
            vec![
                it.company.clone(),
                it.domain.clone(),
                it.industry.clone(),
                it.country.clone(),
                it.size.clone(),
                contact.to_owned(),
                it.contact_title.clone(),
                it.email.clone(),
                it.fit.clone(),
                it.source.clone(),
            ]
        });
        let table = csv(
            &[
                "Empresa",
                "Sitio",
                "Industria",
                "País",
                "Tamaño",
                "Contacto",
                "Cargo",
                "Correo",
                "Por qué encaja",
                "Fuente",
            ],
            rows,
        );
        let host = self.host.clone();
        let name = "prospectos.csv".to_owned();
        save_file(&host, name, move || table.into_bytes(), cx);
    }

    /// The ones picked become clients.
    fn add_leads(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let leads = self.leads.iter().enumerate();
        let picked = leads.filter(|(ix, _)| self.picked.contains(ix));
        let picked: Vec<Lead> = picked.map(|(_, (lead, _))| lead.clone()).collect();
        if self.adding || picked.is_empty() {
            return;
        }
        self.adding = true;
        cx.notify();
        let api = self.host.api.clone();
        let what = async move { api.import_leads(&picked).await };
        let work = self.work.clone();
        change(&work, what, window, cx, |this, done, _, cx| {
            this.adding = false;
            let says = match done {
                Ok(done) => {
                    this.picked.clear();
                    let added =
                        parts::count(done.added, "registro agregado", "registros agregados");
                    match done.skipped {
                        0 => added,
                        skipped => format!("{added} · {skipped} ya existían"),
                    }
                }
                Err(err) => err.message,
            };
            cx.emit(AppEvent::Toast(says));
            cx.notify();
        });
    }

    pub(super) fn prospecting(&self, cx: &Context<Self>) -> Div {
        let running = self.work.read(cx).running.as_deref();
        let searching = Ask {
            flow: Flow::Discovery,
            ..Ask::default()
        };
        let label = match running == Some(searching.key().as_str()) {
            true => "Buscando…",
            false => "Encontrar empresas y contactos",
        };
        let is_empty = |input: &gpui::Entity<gpui_base::input::TextareaState>| {
            input.read(cx).value().trim().is_empty()
        };
        let off = running.is_some() || is_empty(&self.ideal) || is_empty(&self.sources);
        let search = kit::primary("search", label)
            .on_click(cx.listener(|this, _, window, cx| this.search(window, cx)));
        let written = [
            ("Perfil de cliente ideal", &self.ideal),
            (
                "Fuentes (pega listados, directorios, notas o un CSV)",
                &self.sources,
            ),
        ];
        let written =
            written.map(|(name, input)| kit::field(name, kit::boxed().child(Textarea::new(input))));
        let asked = div()
            .flex()
            .flex_col()
            .gap_3()
            .child(parts::beside(300., written))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_3()
                    .child(kit::off_if(off, search))
                    .child(kit::small(
                        "Trabaja con lo que pegas: no hay una integración de datos externa \
                         conectada.",
                    )),
            );
        let found = self.answer.is_some().then(|| self.found_leads(cx));
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(parts::card("Descubrimiento y enriquecimiento", [], asked))
            .children(found)
    }

    fn found_leads(&self, cx: &Context<Self>) -> Div {
        let shown = self.shown_leads(cx);
        let none = shown.is_empty();
        let export = parts::button("export-leads", "Exportar CSV", false).on_click(cx.listener(
            move |this, _, _, cx| {
                if !none {
                    this.save_leads(cx);
                }
            },
        ));
        let count = self.picked.len();
        let label = match count {
            0 => "Agregar a Clientes".to_owned(),
            count => format!("Agregar {count} a Clientes"),
        };
        let add = parts::button("add-leads", label, true)
            .on_click(cx.listener(|this, _, window, cx| this.add_leads(window, cx)));
        let actions = [
            div()
                .w(px(180.))
                .child(self.lead_segment.clone())
                .into_any_element(),
            kit::off_if(none, export).into_any_element(),
            kit::off_if(self.adding || count == 0, add).into_any_element(),
        ];
        let answer = self.answer.as_ref().map(|(view, _)| view.clone());
        let outcome = answer.as_ref().map(|view| view.read(cx).outcome());
        let summary = outcome.map(|it| it.summary.as_str()).unwrap_or_default();
        let list = match self.leads.is_empty() {
            true => parts::empty(match summary {
                "" => "No se encontraron empresas que encajen en esas fuentes.".to_owned(),
                summary => summary.to_owned(),
            }),
            false => parts::rows(shown.into_iter().map(|lead| self.lead(lead, cx))),
        };
        let has_more = outcome.is_some_and(|it| !it.sections.is_empty());
        let more = answer.filter(|_| has_more).map(under);
        let name = format!("Resultados ({})", self.leads.len());
        parts::card(name, actions, div().child(list).children(more))
    }

    fn lead(&self, (ix, it, known): (usize, &Lead, bool), cx: &Context<Self>) -> Div {
        let pick = kit::check(("lead", ix), self.picked.contains(&ix), "").on_click(cx.listener(
            move |this, _, _, cx| {
                if !known && !this.picked.remove(&ix) {
                    this.picked.insert(ix);
                }
                cx.notify();
            },
        ));
        let mut name = vec![
            div()
                .min_w_0()
                .font_weight(FontWeight::MEDIUM)
                .child(it.company.clone())
                .into_any_element(),
        ];
        if known {
            let known = kit::chip("Duplicado: ya es un cliente", theme::WARNING);
            name.push(known.into_any_element());
        }
        if it.contact_name.is_empty() {
            let nobody = kit::chip("Falta identificar al contacto", theme::MUTED);
            name.push(nobody.into_any_element());
        }
        let about = parts::joined([
            it.industry.as_str(),
            it.country.as_str(),
            it.size.as_str(),
            it.domain.as_str(),
        ]);
        let contact = match (it.contact_name.as_str(), it.contact_title.as_str()) {
            ("", "") => "Cargo objetivo: por definir".to_owned(),
            ("", title) => format!("Cargo objetivo: {title}"),
            (name, title) => parts::joined([name, title]),
        };
        let contact = parts::joined([contact.as_str(), it.email.as_str()]);
        let source = match it.source.as_str() {
            "" => "la fuente pegada",
            source => source,
        };
        div()
            .flex()
            .items_start()
            .gap_2()
            .child(kit::off_if(known, pick).flex_none())
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(parts::line(name))
                    .child(kit::small(about))
                    .child(kit::small(contact).text_color(color(theme::TEXT)))
                    .children((!it.fit.is_empty()).then(|| kit::small(it.fit.clone())))
                    .child(kit::small(format!("Fuente: {source}")).text_size(px(11.))),
            )
    }

    // --- Answers to clients --------------------------------------------------------------

    fn prepare_answer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let input = self.question.read(cx).value().trim().to_owned();
        if input.is_empty() {
            return;
        }
        let ask = Ask {
            flow: Flow::Answer,
            input,
            ..Ask::default()
        };
        // The answer shows under the question.
        self.ask(ask, window, cx, |_, _, _, cx| cx.notify());
    }

    /// Whether this person changes it. The server says it too.
    fn is_mine(&self, own: &Own, cx: &Context<Self>) -> bool {
        own.demo || own.owner_id == self.host.me(cx) || self.is_leader(cx)
    }

    pub(super) fn knowledge(&self, book: &Book, cx: &Context<Self>) -> Div {
        let docs: Vec<&Doc> = book.docs().collect();
        let rivals: Vec<&Competitor> = book.competitors().collect();
        let doc_rows = docs.iter().enumerate().map(|(ix, it)| {
            let expert = match it.expert_name.as_str() {
                "" => String::new(),
                name => format!("Experto: {name}"),
            };
            let day = match it.own.source_date.as_str() {
                "" => String::new(),
                day => day_of(day),
            };
            let about = parts::joined([expert.as_str(), it.tags.as_str(), day.as_str()]);
            self.known(("doc", ix), &it.own, &it.title, about, cx)
        });
        let docs_card = parts::card(
            format!("Documentos de MindfulTech ({})", docs.len()),
            [self.adds(Kind::Doc, "+ Documento", "", cx)],
            match docs.is_empty() {
                true => parts::empty(
                    "Agrega fichas técnicas, políticas comerciales o respuestas aprobadas: el \
                     asistente responde con ellas.",
                ),
                false => parts::rows(doc_rows),
            },
        );
        let rival_rows = rivals.iter().enumerate().map(|(ix, it)| {
            let about = match it.pricing.as_str() {
                "" => it.strengths.chars().take(90).collect(),
                pricing => pricing.to_owned(),
            };
            self.known(("rival", ix), &it.own, &it.name, about, cx)
        });
        let compare = Writes::new(Flow::Competitive, "Comparar", About::default()).asking(
            "Criterios de compra del cliente",
            "Integración con ERP, soporte local, costo total a 2 años…",
        );
        let rivals_card = parts::card(
            format!("Competidores ({})", rivals.len()),
            [
                self.writes(compare, cx),
                self.adds(Kind::Competitor, "+ Competidor", "", cx),
            ],
            match rivals.is_empty() {
                true => parts::empty(
                    "Agrega lo que se sabe de cada proveedor, con su fuente: la ficha \
                     comparativa sale de aquí.",
                ),
                false => parts::rows(rival_rows),
            },
        );
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(how_it_works())
            .child(self.asked_by_a_client(docs.len(), cx))
            .child(docs_card)
            .child(rivals_card)
    }

    fn known(
        &self,
        id: (&'static str, usize),
        own: &Own,
        name: &str,
        about: String,
        cx: &Context<Self>,
    ) -> AnyElement {
        let focused = self.place.focus == own.id;
        let edit = self
            .is_mine(own, cx)
            .then(|| self.edits(&own.id, "Editar", cx));
        let title = div()
            .flex()
            .items_center()
            .gap_2()
            .child(
                div()
                    .min_w_0()
                    .font_weight(FontWeight::MEDIUM)
                    .child(name.to_owned()),
            )
            .children(own.demo.then(parts::demo_tag));
        let row = div()
            .relative()
            .flex()
            .items_center()
            .gap_2()
            .children(focused.then(|| self.brings_into_view()))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(title)
                    .child(kit::small(about)),
            )
            .children(edit);
        lit(row, focused).id(id).into_any_element()
    }

    fn asked_by_a_client(&self, docs: usize, cx: &Context<Self>) -> Div {
        let content = match docs {
            0 => div()
                .flex()
                .flex_col()
                .items_center()
                .gap_2()
                .child(kit::muted(
                    "Todavía no hay documentos, así que el asistente no tiene de dónde responder.",
                ))
                .child(
                    kit::primary("first-doc", "Cargar el primer documento").on_click(cx.listener(
                        |this, _, window, cx| {
                            let target = Target::new(Kind::Doc);
                            this.open_form(target, window, cx);
                        },
                    )),
                ),
            docs => self.question(docs, cx),
        };
        let answer = self.answer.as_ref().map(|(view, _)| under(view.clone()));
        let content = div().child(content).children(answer);
        parts::card("Pregunta de un cliente", [], content)
    }

    fn question(&self, docs: usize, cx: &Context<Self>) -> Div {
        let running = self.work.read(cx).running.as_deref();
        let asking = Ask {
            flow: Flow::Answer,
            ..Ask::default()
        };
        let label = match running == Some(asking.key().as_str()) {
            true => "Buscando en los documentos…",
            false => "Preparar la respuesta",
        };
        let empty = self.question.read(cx).value().trim().is_empty();
        let prepare = kit::primary("prepare", label)
            .on_click(cx.listener(|this, _, window, cx| this.prepare_answer(window, cx)));
        let examples = EXAMPLES.iter().enumerate().map(|(ix, example)| {
            div()
                .id(("example", ix))
                .px(px(10.))
                .py(px(4.))
                .rounded_full()
                .border_1()
                .border_color(color(theme::BORDER))
                .cursor_pointer()
                .text_size(px(12.))
                .text_color(color(theme::MUTED))
                .hover(|s| s.text_color(color(theme::TEXT)).bg(color(theme::HOVER)))
                .child(*example)
                .on_click(cx.listener(move |this, _, window, cx| {
                    let question = this.question.clone();
                    question.update(cx, |input, cx| input.set_value(*example, window, cx));
                    cx.notify();
                }))
                .into_any_element()
        });
        let uses = format!(
            "Usa los {} de abajo y cita cada uno.",
            parts::count(docs, "documento", "documentos")
        );
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(kit::boxed().child(Textarea::new(&self.question)))
            .child(parts::line(examples))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_3()
                    .child(kit::off_if(running.is_some() || empty, prepare))
                    .child(kit::small(uses)),
            )
    }

    // --- The guided demo -----------------------------------------------------------------

    fn follow_step(&mut self, step: &Step, window: &mut Window, cx: &mut Context<Self>) {
        self.go(step.place.clone(), window, cx);
        if !step.result.is_empty() {
            let id = format!("demo_art_{}", step.result);
            self.show_result(&id, window, cx);
        }
    }

    pub(super) fn demo(&self, book: &Book, cx: &Context<Self>) -> Div {
        let loading = self.work.read(cx).loading;
        let loaded = book.opportunity(DEMO_OPPORTUNITY).is_some();
        let resets = |clear: bool, says: &'static str| {
            cx.listener(move |this, _: &gpui::ClickEvent, _, cx| {
                this.work
                    .update(cx, |work, cx| work.reset_demo(clear, Some(says), cx));
            })
        };
        let clear = loaded.then(|| {
            let says = "Demo quitada: quedan solo tus datos reales";
            let clear =
                parts::button("clear", "Quitar la demo", false).on_click(resets(true, says));
            kit::off_if(loading, clear).into_any_element()
        });
        let label = match () {
            () if loading => "Cargando…",
            () if loaded => "Reiniciar demo",
            () => "Cargar la demo",
        };
        let says = "Demo cargada con sus datos originales";
        let reset = parts::button("reset", label, !loaded).on_click(resets(false, says));
        let reset = kit::off_if(loading, reset).into_any_element();
        let about = kit::muted(
            "Un recorrido con un solo cliente y una sola oportunidad, de principio a fin. Todos \
             los datos son ficticios y llevan la marca DEMO: no se mezclan con tus clientes y \
             funcionan sin credenciales externas. El interruptor «Datos demo» de arriba los \
             muestra u oculta solo para ti; «Reiniciar demo» los devuelve a su estado original y \
             «Quitar la demo» los borra (tus datos reales no se tocan).",
        );
        let steps = match loaded {
            false => parts::empty("Carga la demo para empezar el recorrido."),
            true => {
                let steps = steps().into_iter().enumerate();
                let steps = steps.map(|(ix, step)| self.step(ix, step, cx));
                div().flex().flex_col().gap_2().children(steps)
            }
        };
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(parts::card(
                "Demo guiada",
                clear.into_iter().chain([reset]),
                about,
            ))
            .child(steps)
    }

    fn step(&self, ix: usize, step: Step, cx: &Context<Self>) -> Div {
        let who = match step.leader {
            true => kit::chip("Líder", theme::SKY),
            false => kit::chip("Vendedor", theme::MUTED),
        };
        let name = kit::strong(step.name).min_w_0();
        let about = kit::small(step.about);
        let action = parts::button(("step", ix), step.action, true)
            .on_click(cx.listener(move |this, _, window, cx| this.follow_step(&step, window, cx)));
        div()
            .p_3()
            .flex()
            .items_center()
            .gap_3()
            .rounded_lg()
            .border_1()
            .border_color(color(theme::BORDER))
            .child(numbered(ix + 1, 32.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(parts::line([
                        name.into_any_element(),
                        who.into_any_element(),
                    ]))
                    .child(about),
            )
            .child(action)
    }
}

/// What was written, under what it was asked with.
fn under(view: impl IntoElement) -> Div {
    div()
        .mt_3()
        .pt_3()
        .border_t_1()
        .border_color(tint(theme::BORDER, 0.8))
        .child(view)
}

fn how_it_works() -> Div {
    let steps = [
        (
            "1. Carga documentos.",
            "Propuestas tipo, tarifas, metodología, casos de éxito, respuestas ya aprobadas. Pega \
             el texto y di quién es el experto.",
        ),
        ("2. Haz la pregunta.", "Tal como te la hizo el cliente."),
        (
            "3. Revisa y envía.",
            "Sale un borrador editable, con el documento del que salió cada dato y a quién \
             consultar. Lo que no esté en los documentos, lo dice.",
        ),
    ];
    let steps = steps.map(|(name, about)| {
        div()
            .p_2()
            .rounded_lg()
            .border_1()
            .border_color(color(theme::BORDER))
            .child(kit::strong(name).text_size(px(12.)))
            .child(kit::small(about))
    });
    let content = div()
        .flex()
        .flex_col()
        .gap_2()
        .child(
            "Cuando un cliente te pregunta algo (precios, plazos, qué tecnologías usamos, cómo \
             trabajamos), escríbelo aquí y el asistente te da la respuesta lista para enviar, \
             usando solo los documentos de MindfulTech que el equipo haya cargado abajo.",
        )
        .child(parts::beside(200., steps));
    parts::card("¿Qué es esto?", [], content)
}

fn steps() -> [Step; 6] {
    let client = |focus: &str| Place::focus(DEMO_ACCOUNT, focus);
    [
        Step {
            leader: true,
            name: "Detecta un riesgo en el pronóstico",
            about: "En lo comprometido de los próximos 30 días hay una oportunidad de USD 84.000 \
                    sin próximo paso, sin decisor identificado y sin reuniones recientes.",
            action: "Abrir el pronóstico",
            place: Place::tab(Tab::Forecast),
            result: "",
        },
        Step {
            leader: false,
            name: "Revisa el cliente",
            about: "Farmacias Andina: la oportunidad, sus riesgos, los contactos y qué cambió \
                    (se movió a comprometida y subió de monto).",
            action: "Abrir el cliente",
            place: client(DEMO_OPPORTUNITY),
            result: "",
        },
        Step {
            leader: false,
            name: "Prepara la reunión con Finanzas",
            about: "Asistentes, historial con citas textuales de la reunión anterior, bloqueos, \
                    preguntas sugeridas y resultado deseado.",
            action: "Ver la preparación",
            place: client(DEMO_MEETING),
            result: "prep",
        },
        Step {
            leader: false,
            name: "Genera la presentación del caso de negocio",
            about: "Diez diapositivas construidas desde el modelo de ROI de la oportunidad: las \
                    mismas cifras, exportables a PowerPoint.",
            action: "Ver la presentación",
            place: client(DEMO_OPPORTUNITY),
            result: "deck",
        },
        Step {
            leader: false,
            name: "Revisa el seguimiento y la actualización del CRM",
            about: "Acuerdos, objeciones y tareas de la reunión, el correo editable y los cambios \
                    propuestos a la oportunidad: se aplican solo al confirmar.",
            action: "Ver el seguimiento",
            place: client(DEMO_PAST_MEETING),
            result: "followup",
        },
        Step {
            leader: true,
            name: "Vuelve al pronóstico",
            about: "Con los cambios confirmados, la oportunidad sale de lo comprometido y queda \
                    con próximo paso y fecha. El total se recalcula.",
            action: "Ver el pronóstico actualizado",
            place: Place::tab(Tab::Forecast),
            result: "",
        },
    ]
}
