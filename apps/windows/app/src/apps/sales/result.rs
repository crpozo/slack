//! What the assistant wrote, shown the same way for all it writes. Each point says what it is
//! worth and which records are behind it; a draft is changed here before anyone sends it; and a
//! change to the CRM is only made when a person confirms it.

use gpui::{
    AnyElement, AppContext as _, ClipboardItem, Context, Div, Entity, EventEmitter, FontWeight,
    InteractiveElement as _, IntoElement, ParentElement as _, Render,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, px,
};
use gpui_base::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use slack_core::apps::sales::form::apply_key;
use slack_core::apps::sales::text::{day_of, mailto};
use slack_core::apps::sales::{
    Artifact, Item, Outcome, Proposal, Section, Update, Worth, field_label, value_label,
};

use super::slides::SlidesEditor;
use super::work::{Work, change};
use super::{Said, parts};
use crate::theme::{self, color, tint};
use crate::ui::message::copyable;
use crate::ui::{kit, open_link, tip};

struct Draft {
    /// `None`: it is a message without one.
    subject: Option<Entity<InputState>>,
    body: Entity<TextareaState>,
}

/// A change that is proposed, as it is being reviewed.
struct Choice {
    update: Proposal,
    chosen: bool,
    /// `None`: it is one of a list, and isn't changed here.
    value: Option<Entity<InputState>>,
}

impl Choice {
    fn value(&self, cx: &gpui::App) -> String {
        match &self.value {
            Some(input) => input.read(cx).value().to_string(),
            None => self.update.value.clone(),
        }
    }
}

pub struct ResultView {
    work: Entity<Work>,
    artifact: Artifact,
    draft: Option<Draft>,
    choices: Vec<Choice>,
    slides: Option<Entity<SlidesEditor>>,
    applying: bool,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<Said> for ResultView {}

impl ResultView {
    pub fn new(
        work: Entity<Work>,
        artifact: Artifact,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let result = &artifact.result;
        let draft = (!result.draft.body.is_empty()).then(|| {
            let subject = result.draft.subject.as_str();
            let lines = result.draft.body.lines().count() + 1;
            Draft {
                subject: (!subject.is_empty()).then(|| kit::input("Asunto", subject, window, cx)),
                body: kit::area(
                    "Mensaje",
                    &result.draft.body,
                    (lines.clamp(5, 14), 14),
                    window,
                    cx,
                ),
            }
        });
        let choices = result.crm_updates.iter().map(|update| {
            let listed = matches!(update.field.as_str(), "stage" | "forecastCategory");
            Choice {
                chosen: true,
                value: (!listed).then(|| kit::input("", &update.value, window, cx)),
                update: update.clone(),
            }
        });
        let choices: Vec<Choice> = choices.collect();
        let slides = (!result.slides.is_empty()).then(|| {
            let (host, slides) = (work.read(cx).host.clone(), result.slides.clone());
            let name = result.title.clone();
            cx.new(|cx| SlidesEditor::new(host, name, slides, window, cx))
        });
        let mut _subscriptions = vec![cx.observe(&work, |_, _, cx| cx.notify())];
        for input in choices.iter().filter_map(|choice| choice.value.as_ref()) {
            _subscriptions.push(cx.subscribe(input, |_, _, event, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            }));
        }
        Self {
            work,
            artifact,
            draft,
            choices,
            slides,
            applying: false,
            _subscriptions,
        }
    }

    pub fn title(&self) -> &str {
        self.artifact.title()
    }

    pub fn outcome(&self) -> &Outcome {
        &self.artifact.result
    }

    /// Whether it shows this one, as it is now.
    pub fn is_of(&self, artifact: &Artifact) -> bool {
        self.artifact.id == artifact.id && self.artifact.updated_at == artifact.updated_at
    }

    // --- The changes that are proposed ---------------------------------------------------

    /// What the field of a proposal says now.
    fn current(&self, update: &Proposal, cx: &gpui::App) -> String {
        let book = self.work.read(cx).book.as_ref();
        let record = book.and_then(|book| book.record(&update.record_id));
        record.map_or_else(String::new, |record| record.current(&update.field))
    }

    /// The ones chosen that would change something.
    fn pending(&self, cx: &gpui::App) -> Vec<Update> {
        let chosen = self.choices.iter().filter(|choice| choice.chosen);
        let updates = chosen.filter_map(|choice| {
            let value = choice.value(cx);
            (self.current(&choice.update, cx) != value).then(|| Update {
                record_id: choice.update.record_id.clone(),
                field: choice.update.field.clone(),
                value,
            })
        });
        updates.collect()
    }

    fn apply(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let updates = self.pending(cx);
        if self.applying || updates.is_empty() {
            return;
        }
        self.applying = true;
        cx.notify();
        let api = self.work.read(cx).host.api.clone();
        let key = apply_key(&self.artifact.id, self.artifact.updated_at, &updates);
        let what = async move { api.apply_to_crm(&key, &updates).await };
        let work = self.work.clone();
        change(&work, what, window, cx, |this, done, _, cx| {
            this.applying = false;
            let says = match done {
                Ok(done) if done.repeated => {
                    "Esos cambios ya estaban aplicados: no se duplicó nada.".into()
                }
                Ok(done) => {
                    let count = parts::count(done.count, "cambio", "cambios");
                    format!("CRM actualizado: {count}.")
                }
                Err(err) => err.message,
            };
            cx.emit(Said::Toast(says));
            cx.notify();
        });
    }

    fn proposal(&self, (ix, choice): (usize, &Choice), cx: &Context<Self>) -> Div {
        let update = &choice.update;
        let (now, value) = (self.current(update, cx), choice.value(cx));
        let done = now == value;
        let field = update.field.as_str();
        let book = self.work.read(cx).book.as_ref();
        let record = book.and_then(|book| book.record(&update.record_id));
        let of = record.map_or_else(|| update.record_id.clone(), |record| record.label());
        let pick = kit::check(("pick", ix), choice.chosen && !done, "").on_click(cx.listener(
            move |this, _, _, cx| {
                if let Some(choice) = this.choices.get_mut(ix).filter(|_| !done) {
                    choice.chosen = !choice.chosen;
                    cx.notify();
                }
            },
        ));
        let name = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(6.))
            .child(kit::strong(field_label(field).to_owned()))
            .child(kit::muted(format!("en {of}")).min_w_0())
            .children(done.then(|| kit::chip("Aplicado", theme::ACCENT)));
        let before = parts::note(value_label(field, &now), theme::DANGER)
            .font_weight(FontWeight::NORMAL)
            .text_color(color(theme::MUTED))
            .line_through();
        let after: AnyElement = match &choice.value {
            Some(input) => kit::boxed()
                .flex_1()
                .min_w(px(180.))
                .py(px(3.))
                .child(Input::new(input))
                .into_any_element(),
            None => parts::note(value_label(field, &value), theme::ACCENT).into_any_element(),
        };
        let reason = (!update.reason.is_empty()).then(|| kit::small(update.reason.clone()));
        div()
            .p_2()
            .flex()
            .items_start()
            .gap_2()
            .rounded_lg()
            .border_1()
            .border_color(color(theme::BORDER))
            .bg(color(theme::BACKGROUND))
            .child(kit::off_if(done, pick))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(name)
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(px(6.))
                            .child(before)
                            .child(kit::muted("→"))
                            .child(after),
                    )
                    .children(reason)
                    .children(self.sources(("change", ix), &update.sources, cx)),
            )
    }

    fn proposals(&self, cx: &Context<Self>) -> Option<Div> {
        if self.choices.is_empty() {
            return None;
        }
        let pending = self.pending(cx).len();
        let label = match pending {
            _ if self.applying => "Aplicando…".to_owned(),
            0 => "Sin cambios por aplicar".to_owned(),
            count => format!(
                "Confirmar y aplicar {}",
                parts::count(count, "cambio", "cambios")
            ),
        };
        let apply = kit::primary("apply", label)
            .on_click(cx.listener(|this, _, window, cx| this.apply(window, cx)));
        let choices = self.choices.iter().enumerate();
        let choices = choices.map(|choice| self.proposal(choice, cx));
        Some(
            div()
                .p_3()
                .flex()
                .flex_col()
                .gap_2()
                .rounded_lg()
                .border_1()
                .border_color(tint(theme::PRIMARY, 0.4))
                .bg(tint(theme::PRIMARY, 0.05))
                .child(kit::strong("Actualización propuesta del CRM"))
                .child(kit::small(
                    "Nada se ha guardado. Revisa cada cambio, edita el valor si hace falta y \
                     confirma.",
                ))
                .children(choices)
                .child(
                    div()
                        .flex()
                        .child(kit::off_if(self.applying || pending == 0, apply)),
                ),
        )
    }

    // --- The draft -----------------------------------------------------------------------

    /// Its subject and its text, as they are now.
    fn letter(&self, cx: &Context<Self>) -> Option<(String, String)> {
        let draft = self.draft.as_ref()?;
        let subject = draft.subject.as_ref();
        let subject = subject.map(|input| input.read(cx).value().to_string());
        Some((
            subject.unwrap_or_default(),
            draft.body.read(cx).value().to_string(),
        ))
    }

    fn copy(&mut self, cx: &mut Context<Self>) {
        let Some((subject, body)) = self.letter(cx) else {
            return;
        };
        let text = match subject.is_empty() {
            true => body,
            false => format!("{subject}\n\n{body}"),
        };
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        cx.emit(Said::Toast("Borrador copiado".into()));
    }

    /// All that it says but the draft, which has its own button.
    fn copy_all(&mut self, cx: &mut Context<Self>) {
        let result = &self.artifact.result;
        let mut text = result.summary.clone();
        for section in &result.sections {
            text.push_str(&format!("\n\n{}", section.heading));
            for item in &section.items {
                let quote = match item.quote.as_str() {
                    "" => String::new(),
                    quote => format!("«{quote}»"),
                };
                let line = parts::joined([
                    quote.as_str(),
                    item.text.as_str(),
                    item.owner.as_str(),
                    item.due.as_str(),
                ]);
                text.push_str(&format!("\n- {line}"));
            }
        }
        cx.write_to_clipboard(ClipboardItem::new_string(text.trim().to_owned()));
        cx.emit(Said::Toast("Copiado".into()));
    }

    fn mail(&mut self, cx: &mut Context<Self>) {
        if let Some((subject, body)) = self.letter(cx) {
            open_link(&mailto(&subject, &body), cx);
        }
    }

    fn drafted(&self, cx: &Context<Self>) -> Option<Div> {
        let draft = self.draft.as_ref()?;
        let subject = draft.subject.as_ref();
        let mail = "Abre tu programa de correo con el borrador; tú decides si lo envías";
        Some(
            div()
                .p_3()
                .flex()
                .flex_col()
                .gap_2()
                .rounded_lg()
                .border_1()
                .border_color(color(theme::BORDER))
                .child(kit::strong("Borrador (edítalo antes de enviar)"))
                .children(subject.map(|input| kit::boxed().child(Input::new(input))))
                .child(kit::boxed().child(Textarea::new(&draft.body)))
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .child(
                            parts::button("copy", "Copiar", false)
                                .on_click(cx.listener(|this, _, _, cx| this.copy(cx))),
                        )
                        .child(
                            parts::button("mail", "Abrir en mi correo", false)
                                .tooltip(tip(mail.into()))
                                .on_click(cx.listener(|this, _, _, cx| this.mail(cx))),
                        ),
                )
                .child(kit::small(
                    "El asistente no envía nada: el mensaje sale solo cuando tú lo envías desde \
                     tu correo.",
                )),
        )
    }

    // --- The points ----------------------------------------------------------------------

    /// The records behind something. The ones this person can't see aren't told.
    fn sources(
        &self,
        (part, at): (&'static str, usize),
        ids: &[String],
        cx: &Context<Self>,
    ) -> Option<Div> {
        let book = self.work.read(cx).book.as_ref()?;
        let sources = ids.iter().filter_map(|id| book.record(id));
        let sources = sources.enumerate().map(|(ix, record)| {
            let day = match record.date() {
                "" => String::new(),
                date => format!(" · {}", day_of(date)),
            };
            let id = record.own().id.clone();
            div()
                .id(("source", ix))
                .max_w_full()
                .px(px(6.))
                .rounded_md()
                .border_1()
                .border_color(color(theme::BORDER))
                .cursor_pointer()
                .text_size(px(11.))
                .line_height(px(18.))
                .text_color(color(theme::MUTED))
                .hover(|s| s.text_color(color(theme::TEXT)).bg(color(theme::HOVER)))
                .tooltip(tip("Abrir la fuente".into()))
                .child(div().truncate().child(format!("↗ {}{day}", record.label())))
                .on_click(cx.listener(move |_, _, _, cx| cx.emit(Said::Open(id.clone()))))
        });
        let sources: Vec<_> = sources.collect();
        (!sources.is_empty()).then(|| {
            div().child(
                div()
                    .id((part, at))
                    .flex()
                    .flex_wrap()
                    .gap_1()
                    .children(sources),
            )
        })
    }

    fn point(&self, (ix, item): (usize, &Item), cx: &Context<Self>) -> AnyElement {
        let exact = item.kind == Worth::Quote;
        let quote = (!item.quote.is_empty()).then(|| {
            let quote = div().pl_2().border_l_2();
            match exact {
                true => quote
                    .border_color(color(theme::PRIMARY))
                    .child(copyable("quote", format!("«{}»", item.quote))),
                false => quote
                    .border_color(color(theme::BORDER))
                    .italic()
                    .text_color(color(theme::MUTED))
                    .child(copyable("quote", item.quote.clone())),
            }
        });
        let ink = if quote.is_some() {
            theme::MUTED
        } else {
            theme::TEXT
        };
        let text = (!item.text.is_empty()).then(|| {
            div()
                .text_color(color(ink))
                .child(copyable("text", item.text.clone()))
        });
        let owner = match item.owner.as_str() {
            "" => String::new(),
            owner => format!("Responsable: {owner}"),
        };
        let due = match item.due.as_str() {
            "" => String::new(),
            due => format!("Fecha: {due}"),
        };
        let who = parts::joined([owner.as_str(), due.as_str()]);
        div()
            .id(("point", ix))
            .px_3()
            .py_2()
            .flex()
            .items_start()
            .gap_2()
            .rounded_lg()
            .bg(tint(theme::MUTED, 0.08))
            .child(kit::chip(item.kind.label(), parts::worth_tone(item.kind)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .children(quote)
                    .children(text)
                    .children((!who.is_empty()).then(|| kit::small(who)))
                    .children(self.sources(("sources", ix), &item.sources, cx)),
            )
            .into_any_element()
    }

    fn section(&self, (ix, section): (usize, &Section), cx: &Context<Self>) -> AnyElement {
        let points = section.items.iter().enumerate();
        div()
            .id(("section", ix))
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(kit::small(section.heading.to_uppercase()).font_weight(FontWeight::SEMIBOLD))
            .children(points.map(|point| self.point(point, cx)))
            .into_any_element()
    }
}

impl Render for ResultView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (artifact, result) = (&self.artifact, &self.artifact.result);
        let about = format!(
            "{} · {}",
            artifact.owner_name,
            parts::day_at(artifact.updated_at)
        );
        let summary = (!result.summary.is_empty())
            .then(|| div().child(copyable("summary", result.summary.clone())));
        let sections = result.sections.iter().enumerate();
        let nothing = result
            .is_empty()
            .then(|| kit::muted("El asistente no devolvió contenido."));
        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(kit::chip(artifact.flow.label(), theme::SKY))
                    .children(artifact.demo.then(parts::demo_tag))
                    .child(kit::small(about))
                    .children((!result.is_empty()).then(|| {
                        kit::link("copy-all", "Copiar todo")
                            .text_size(px(12.))
                            .on_click(cx.listener(|this, _, _, cx| this.copy_all(cx)))
                    })),
            )
            .children(summary)
            .children(sections.map(|section| self.section(section, cx)))
            .children(self.drafted(cx))
            .children(self.proposals(cx))
            .children(self.slides.clone())
            .children(nothing)
    }
}
