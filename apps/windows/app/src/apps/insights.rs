//! Platform Insights (`/app/insights`): how the team used the app in the last thirty days, and
//! what the AI would improve. Only for its owners. The web's `PlatformInsightsView.tsx`, in
//! Spanish as there.

use std::time::Duration;

use gpui::{
    AnyElement, Context, Div, EventEmitter, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, ScrollHandle, SharedString, StatefulInteractiveElement as _,
    Styled as _, Task, Window, div, px, relative,
};
use slack_core::api::ApiError;
use slack_core::apps::insights::{
    Analysis, Insights as Answer, Metrics, Report, WAIT_MS, day_label, plain, short_date, spanish,
};

use super::{AppEvent, Host, Page};
use crate::assets::{Icon, icon};
use crate::chat::now_ms;
use crate::theme::{self, Token, color, tint};
use crate::ui::message::copyable;
use crate::ui::{kit, tip, when};

/// How often it is asked for while it is being written: nothing says so by itself.
const POLL: Duration = Duration::from_secs(4);

pub struct Insights {
    host: Host,
    /// `None`: not known yet.
    allowed: Option<bool>,
    loading: bool,
    report: Option<Report>,
    error: Option<String>,
    /// Waits for the one being written, three minutes at most.
    writing: Option<Task<()>>,
    scroll: ScrollHandle,
}

impl EventEmitter<AppEvent> for Insights {}

impl Page for Insights {
    fn reconnected(&mut self, cx: &mut Context<Self>) {
        if self.writing.is_none() {
            self.look(cx);
        }
    }
}

impl Insights {
    pub fn new(host: Host, _path: &[String], _: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut this = Self {
            host,
            allowed: None,
            loading: false,
            report: None,
            error: None,
            writing: None,
            scroll: ScrollHandle::new(),
        };
        this.look(cx);
        this
    }

    /// Whether it is for this person, and then the last report.
    fn look(&mut self, cx: &mut Context<Self>) {
        if self.allowed == Some(true) {
            return self.load(cx);
        }
        let api = self.host.api.clone();
        let work = async move { api.insights_access().await };
        self.host.ask(work, cx, |this, answer, cx| {
            match answer {
                Ok(allowed) => {
                    this.error = None;
                    this.allowed = Some(allowed);
                    if allowed {
                        this.load(cx);
                    }
                }
                Err(err) => this.error = Some(err.message),
            }
            cx.notify();
        });
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        if self.loading {
            return;
        }
        self.loading = true;
        self.error = None;
        cx.notify();
        let api = self.host.api.clone();
        let work = async move { api.insights().await };
        self.host.ask(work, cx, |this, answer, cx| {
            this.loading = false;
            match answer {
                Ok(answer) => {
                    this.report = answer.report;
                    this.error = answer.error;
                    if let Some(since) = answer.generating_since {
                        this.wait(since, cx);
                    }
                }
                Err(err) => this.error = Some(err.message),
            }
            cx.notify();
        });
    }

    fn write(&mut self, cx: &mut Context<Self>) {
        if self.writing.is_some() {
            return;
        }
        // It is busy from now, until the wait takes its place.
        self.writing = Some(Task::ready(()));
        self.error = None;
        cx.notify();
        let api = self.host.api.clone();
        let work = async move { api.write_insights().await };
        self.host.ask(work, cx, |this, answer, cx| match answer {
            Ok(()) => this.wait(now_ms(), cx),
            Err(err) => this.stop(Some(err.message), cx),
        });
    }

    /// Until there is one newer than the one here, or word that it couldn't be written.
    fn wait(&mut self, since: i64, cx: &mut Context<Self>) {
        let host = self.host.clone();
        self.writing = Some(cx.spawn(async move |this, cx| {
            while now_ms() - since < WAIT_MS {
                cx.background_executor().timer(POLL).await;
                let api = host.api.clone();
                let answer = host.background.run(async move { api.insights().await });
                // Dropped only when the app is closing.
                let Ok(answer) = answer.await else { return };
                let goes_on = this.update(cx, |this, cx| this.heard_of(answer, cx));
                if !goes_on.unwrap_or(false) {
                    return;
                }
            }
            let _ = this.update(cx, |this, cx| {
                let late = "El informe está tardando demasiado. Vuelve a intentarlo.";
                this.stop(Some(late.into()), cx);
            });
        }));
        cx.notify();
    }

    /// `true`: it is still being written.
    fn heard_of(&mut self, answer: Result<Answer, ApiError>, cx: &mut Context<Self>) -> bool {
        let answer = match answer {
            Ok(answer) => answer,
            Err(err) => {
                self.stop(Some(err.message), cx);
                return false;
            }
        };
        let had = self.report.as_ref().map_or(0, |report| report.generated_at);
        match answer.report {
            Some(report) if report.generated_at > had => {
                self.report = Some(report);
                self.stop(None, cx);
                false
            }
            _ if answer.generating_since.is_some() => true,
            _ => {
                let why = answer.error;
                let why = why.unwrap_or_else(|| "No se pudo escribir el informe.".into());
                self.stop(Some(why), cx);
                false
            }
        }
    }

    fn stop(&mut self, error: Option<String>, cx: &mut Context<Self>) {
        self.writing = None;
        self.error = error;
        cx.notify();
    }

    // --- Drawing -------------------------------------------------------------------------

    fn about(&self) -> String {
        let about = "Cómo usa el equipo la plataforma y qué mejorar.";
        match &self.report {
            None => about.into(),
            Some(report) => format!(
                "{about} {} – {} · actualizado {}, {}",
                short_date(&report.metrics.from),
                short_date(&report.metrics.to),
                day_label(when::day_of(report.generated_at)),
                when::time_of(report.generated_at),
            ),
        }
    }

    fn contents(&self) -> Div {
        let writing = self.writing.is_some().then(|| {
            div()
                .px_4()
                .py_3()
                .rounded_lg()
                .border_1()
                .border_color(tint(theme::PRIMARY, 0.3))
                .bg(tint(theme::PRIMARY, 0.08))
                .child(
                    "Leyendo los datos de la plataforma y escribiendo el análisis. Suele tardar \
                     cerca de un minuto; puedes cambiar de página mientras tanto.",
                )
        });
        let allowed = self.allowed == Some(true);
        let rest = match (self.allowed, &self.report) {
            (Some(false), _) => {
                Some(boxed().child("Esta sección no está disponible para tu cuenta."))
            }
            (Some(true), Some(report)) => Some(whole(report)),
            _ if self.loading => Some(boxed().child(kit::muted("Cargando…"))),
            (Some(true), None) if self.error.is_none() && self.writing.is_none() => Some(
                boxed()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_2()
                    .child(icon(Icon::Sparkles, 30.).text_color(color(theme::ACCENT)))
                    .child(
                        "Todavía no hay un informe. Pulsa Analizar ahora para leer los últimos \
                         30 días.",
                    ),
            ),
            _ => None,
        };
        div()
            .p_5()
            .pb(px(60.))
            .flex()
            .flex_col()
            .gap_4()
            .child(kit::muted(self.about()))
            .children(self.error.clone().map(|error| kit::told(error, false)))
            .children(writing.filter(|_| allowed))
            .children(rest)
    }
}

impl Render for Insights {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let header = kit::header(Icon::Chart, "Insights");
        let again = (self.allowed == Some(true)).then(|| {
            let label = match (&self.writing, &self.report) {
                (Some(_), _) => "Analizando…",
                (None, Some(_)) => "Analizar de nuevo",
                (None, None) => "Analizar ahora",
            };
            kit::off_if(self.writing.is_some(), kit::primary("write", label))
                .on_click(cx.listener(|this, _, _, cx| this.write(cx)))
        });
        kit::page(
            header.children(again),
            kit::scrolls("insights", &self.scroll, self.contents()),
        )
    }
}

// --- The report --------------------------------------------------------------------------

fn boxed() -> Div {
    kit::card().p_4()
}

/// Side by side while each has `least`, and then one under another.
fn beside(least: f32, items: impl IntoIterator<Item = Div>) -> Div {
    let items = items.into_iter();
    div()
        .flex()
        .flex_wrap()
        .gap_3()
        .children(items.map(move |item| item.flex_1().min_w(px(least))))
}

fn whole(report: &Report) -> Div {
    let m = &report.metrics;
    let messages = &m.messages;
    let analysis = match &report.analysis {
        Some(analysis) => analyzed(analysis),
        None => boxed().child(match &report.analysis_error {
            Some(error) => error.clone(),
            None => "El análisis con IA no está disponible; los números sí.".into(),
        }),
    };
    let weekdays = ["Lun", "Mar", "Mié", "Jue", "Vie", "Sáb", "Dom"];
    let weekdays = weekdays.iter().zip(&messages.per_weekday);
    let weekdays: Vec<String> = weekdays.map(|(day, n)| format!("{day} {n}")).collect();
    let days = messages.per_day.iter();
    let hours = messages.per_hour.iter().enumerate();
    let people = m.people.list.iter().map(|person| {
        let outside = if person.role == "guest" {
            " (externo)"
        } else {
            ""
        };
        vec![
            format!("{}{outside}", person.name),
            person.messages.to_string(),
            person.active_days.to_string(),
            person.open_tasks.to_string(),
            person.tasks_done.to_string(),
            plain(person.hours_logged),
        ]
    });
    let channels = m.channels.list.iter().map(|channel| {
        let outside = if channel.has_externals {
            " · externos"
        } else {
            ""
        };
        let last = channel.last_message.as_deref();
        vec![
            format!("{}{outside}", channel.name),
            channel.messages.to_string(),
            channel.people.to_string(),
            last.map_or_else(|| "nunca".into(), short_date),
        ]
    });
    div()
        .flex()
        .flex_col()
        .gap_4()
        .child(numbers(m))
        .child(analysis)
        .child(beside(
            420.,
            [
                bars(
                    "Mensajes por día",
                    days.map(|day| (short_date(&day.date), day.count)).collect(),
                    None,
                ),
                bars(
                    "Mensajes por hora (hora de Ecuador)",
                    hours
                        .map(|(hour, count)| (format!("{hour}:00"), *count))
                        .collect(),
                    Some(format!(
                        "{} fuera de 8:00–18:00 o en fin de semana · por día: {}",
                        messages.outside_hours,
                        weekdays.join(" · ")
                    )),
                ),
            ],
        ))
        .child(beside(
            460.,
            [
                table(
                    "Personas",
                    &[
                        "Persona",
                        "Mensajes",
                        "Días activos",
                        "Abiertas",
                        "Hechas",
                        "Horas",
                    ],
                    people.collect(),
                    None,
                ),
                table(
                    "Canales",
                    &["Canal", "Mensajes", "Personas", "Último mensaje"],
                    channels.collect(),
                    Some(format!(
                        "Mensajes directos: {} (en conjunto, sin detallar entre quiénes).",
                        messages.in_direct_messages
                    )),
                ),
            ],
        ))
        .child(beside(460., [tasks(m), hours_logged(m)]))
        .child(
            kit::small(
                "Este informe usa solo conteos: quién escribió cuántos mensajes, dónde y cuándo; \
                 tareas por estado; horas registradas. No lee el texto de ningún mensaje, \
                 archivo, nota ni secreto. Un conteo no mide el trabajo de nadie: úsalo para \
                 hacer preguntas, no para sacar conclusiones sobre personas.",
            )
            .pt_4()
            .border_t_1()
            .border_color(color(theme::BORDER)),
        )
}

fn numbers(m: &Metrics) -> Div {
    let done = match m.tasks.median_days_to_done {
        None => format!("{} creadas", m.tasks.created),
        Some(days) => format!("mediana {} días", plain(days)),
    };
    let hours = match m.time.cost {
        None => format!("{} llamadas con notas", m.calls.with_notes),
        Some(cost) => format!("${} de costo", spanish(cost)),
    };
    let stats = [
        (
            "Mensajes",
            m.messages.total.to_string(),
            m.messages.change(),
        ),
        (
            "Personas activas",
            format!("{}/{}", m.people.active, m.people.total),
            format!("{} externos", m.people.guests),
        ),
        (
            "Canales activos",
            format!("{}/{}", m.channels.active, m.channels.total),
            format!("{} sin mensajes", m.channels.quiet.len()),
        ),
        (
            "Tareas abiertas",
            m.tasks.open.to_string(),
            format!("{} sin tocar en 14 días", m.tasks.stale),
        ),
        ("Tareas terminadas", m.tasks.done.to_string(), done),
        ("Horas registradas", plain(m.time.hours), hours),
    ];
    let stat = |(label, value, note): (&'static str, String, String)| {
        boxed()
            .child(kit::small(label))
            .child(
                div()
                    .text_size(px(24.))
                    .line_height(px(32.))
                    .font_weight(FontWeight::BOLD)
                    .child(value),
            )
            .child(kit::muted(note).text_size(px(11.)))
    };
    beside(165., stats.map(stat))
}

fn analyzed(analysis: &Analysis) -> Div {
    let summary = boxed()
        .border_color(tint(theme::PRIMARY, 0.3))
        .child(
            div()
                .font_family(crate::ui::MONO)
                .text_size(px(11.))
                .text_color(color(theme::ACCENT))
                .child("ANÁLISIS DE LA IA"),
        )
        .child(
            div()
                .pt_2()
                .text_size(px(15.))
                .line_height(px(23.))
                .child(copyable("analysis", analysis.summary.clone())),
        );
    let advice = analysis.recommendations.iter().enumerate();
    let advice = advice.map(|(ix, it)| {
        let tone = match it.impact.as_str() {
            "alto" => theme::DANGER,
            "bajo" => theme::MUTED,
            _ => theme::WARNING,
        };
        let impact = format!("IMPACTO {}", it.impact.to_uppercase());
        let how = div()
            .pl_3()
            .border_l_2()
            .border_color(color(theme::PRIMARY))
            .child(kit::strong("Cómo:").text_color(color(theme::ACCENT)))
            .child(copyable(("how", ix), it.how.clone()));
        boxed()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_start()
                    .gap_3()
                    .child(
                        kit::title(format!("{}. {}", ix + 1, it.title))
                            .flex_1()
                            .min_w_0(),
                    )
                    .child(kit::chip(impact, tone)),
            )
            .child(
                div()
                    .text_color(color(theme::MUTED))
                    .child(copyable(("why", ix), it.why.clone())),
            )
            .child(how)
    });
    let advice: Vec<Div> = advice.collect();
    let lists = [
        ("Va bien", theme::ONLINE, &analysis.wins),
        ("Riesgos", theme::DANGER, &analysis.risks),
        (
            "Para preguntar al equipo",
            theme::ACCENT,
            &analysis.questions,
        ),
    ];
    div()
        .flex()
        .flex_col()
        .gap_4()
        .child(summary)
        .child(
            div()
                .flex()
                .flex_col()
                .gap_3()
                .child(
                    div()
                        .text_size(px(18.))
                        .font_weight(FontWeight::BOLD)
                        .child("Qué mejorar"),
                )
                .child(beside(400., advice)),
        )
        .child(beside(
            260.,
            lists.map(|(title, tone, items)| points(title, tone, items)),
        ))
}

fn points(title: &'static str, tone: Token, items: &[String]) -> Div {
    let items = items.iter().enumerate().map(|(ix, item)| {
        div()
            .flex()
            .gap_2()
            .child(div().flex_none().text_color(color(tone)).child("•"))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(copyable((title, ix), item.clone())),
            )
    });
    boxed()
        .child(kit::strong(title).text_color(color(tone)))
        .child(div().pt_2().flex().flex_col().gap_2().children(items))
}

/// One for each value; how much, for whoever rests the pointer on it.
fn bars(title: &'static str, values: Vec<(String, i64)>, note: Option<String>) -> Div {
    let most = values.iter().map(|(_, count)| *count).max();
    let most = most.unwrap_or(0).max(1) as f32;
    let end = |of: Option<&(String, i64)>| {
        let label = of.map(|(label, _)| label.clone()).unwrap_or_default();
        kit::small(label)
            .font_family(crate::ui::MONO)
            .text_size(px(10.))
    };
    let ends = div()
        .pt_1()
        .flex()
        .justify_between()
        .child(end(values.first()))
        .child(end(values.last()));
    let bars = values.into_iter().enumerate().map(|(ix, (label, count))| {
        let least = if count > 0 { 0.04 } else { 0.01 };
        div()
            .id((title, ix))
            .flex_1()
            .min_w_0()
            .h(relative((count as f32 / most).max(least)))
            .rounded_t(px(3.))
            .bg(tint(theme::PRIMARY, 0.7))
            .hover(|s| s.bg(color(theme::PRIMARY)))
            .tooltip(tip(format!("{label}: {count}").into()))
    });
    boxed()
        .child(kit::strong(title))
        .child(
            div()
                .mt_3()
                .h(px(112.))
                .flex()
                .items_end()
                .gap(px(3.))
                .children(bars),
        )
        .child(ends)
        .children(note.map(|note| kit::small(note).pt_2()))
}

/// The first of each row is its name; the rest, numbers.
fn table(
    title: &'static str,
    head: &[&'static str],
    rows: Vec<Vec<String>>,
    foot: Option<String>,
) -> Div {
    let line = |cells: Vec<SharedString>| {
        let cells = cells.into_iter().enumerate().map(|(ix, cell)| match ix {
            0 => div().flex_1().min_w(px(90.)).truncate().child(cell),
            _ => kit::small(cell)
                .flex_none()
                .w(px(72.))
                .text_right()
                .truncate(),
        });
        div()
            .py(px(6.))
            .flex()
            .items_center()
            .gap_2()
            .children(cells)
    };
    let head = head.iter().copied().map(SharedString::new_static);
    let head = line(head.collect())
        .text_color(color(theme::MUTED))
        .text_size(px(12.));
    let rows = rows.into_iter().map(|row| {
        line(row.into_iter().map(SharedString::from).collect())
            .border_t_1()
            .border_color(tint(theme::BORDER, 0.6))
    });
    boxed()
        .child(kit::strong(title))
        .child(div().pt_2().child(head))
        .child(scrolled(
            title,
            rows.map(IntoElement::into_any_element).collect(),
        ))
        .children(foot.map(|foot| kit::small(foot).pt_2()))
}

fn scrolled(id: &'static str, rows: Vec<AnyElement>) -> impl IntoElement {
    div()
        .id(id)
        .max_h(px(290.))
        .overflow_y_scroll()
        .children(rows)
}

fn tasks(m: &Metrics) -> Div {
    let of = |status: &str| m.tasks.by_status.get(status).copied().unwrap_or(0);
    let rows = [
        ("Tableros", m.tasks.boards),
        ("Por hacer", of("TODO")),
        ("En curso", of("IN_PROGRESS")),
        ("Creadas en el periodo", m.tasks.created),
        ("Terminadas en el periodo", m.tasks.done),
        ("Abiertas sin responsable", m.tasks.unassigned),
    ];
    let rows = rows.map(|(label, value)| {
        div()
            .py(px(6.))
            .flex()
            .justify_between()
            .gap_2()
            .border_b_1()
            .border_color(tint(theme::BORDER, 0.6))
            .child(kit::muted(label))
            .child(kit::strong(value.to_string()))
    });
    boxed()
        .child(kit::strong("Tareas"))
        .child(div().pt_2().grid().grid_cols(2).gap_x_4().children(rows))
}

fn hours_logged(m: &Metrics) -> Div {
    let rows = m.time.by_channel.iter().map(|channel| {
        let cost = channel.cost;
        vec![
            channel.name.clone(),
            plain(channel.hours),
            cost.map_or_else(|| "sin tarifa".into(), |cost| format!("${}", spanish(cost))),
        ]
    });
    let foot = match m.time.by_channel.is_empty() {
        true => "Nadie registró horas en el periodo.".to_owned(),
        false => format!(
            "{} llamadas con notas de IA ({} min).",
            m.calls.with_notes,
            plain(m.calls.minutes)
        ),
    };
    table(
        "Horas por canal",
        &["Canal", "Horas", "Costo"],
        rows.collect(),
        Some(foot),
    )
}
