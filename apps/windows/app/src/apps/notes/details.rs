//! All there is of a call: its minutes, the transcript they come from, and what this person
//! asks about it, which only they see. The web's `NoteDetails.tsx`.

use gpui::{
    AnyElement, Context, Div, Entity, EventEmitter, FontWeight, InteractiveElement as _,
    IntoElement, ListAlignment, ListState, ParentElement as _, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, list, px,
};
use gpui_base::Scrollbar;
use gpui_base::input::{Input, InputEvent, InputState};
use slack_core::apps::notes::{Detail, MAX_QUESTION, MAX_QUESTIONS, as_markdown};

use crate::apps::Host;
use crate::assets::{Icon, icon};
use crate::theme::{self, color, tint};
use crate::ui::kit::{self, muted, small};
use crate::ui::message::markdown;

/// How tall the transcript is; it can have thousands of lines.
const TRANSCRIPT: f32 = 384.;

/// Something was written at its end.
pub struct Grew;

pub struct FullNotes {
    host: Host,
    call_id: String,
    /// `None`: it hasn't come.
    detail: Option<Detail>,
    error: Option<String>,
    /// The transcript is shown, and not the minutes.
    original: bool,
    /// Of the transcript.
    lines: Vec<SharedString>,
    list: ListState,
    question: Entity<InputState>,
    /// What is being answered.
    asking: Option<String>,
    refused: Option<String>,
    _typing: Subscription,
}

impl EventEmitter<Grew> for FullNotes {}

impl FullNotes {
    pub fn new(host: Host, call_id: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let question = kit::input("Ask a question about this note…", "", window, cx);
        let _typing = cx.subscribe_in(&question, window, |this, question, event, window, cx| {
            match event {
                InputEvent::Change => super::keep_to(question, MAX_QUESTION, window, cx),
                InputEvent::PressEnter { .. } => this.ask(window, cx),
                _ => return,
            }
            cx.notify();
        });
        let (api, id) = (host.api.clone(), call_id.clone());
        let work = async move { api.note_detail(&id).await };
        host.ask(work, cx, |this: &mut Self, answer, cx| {
            match answer {
                Ok(detail) => {
                    let lines = detail.raw_transcript.lines();
                    this.lines = lines.map(|line| line.to_owned().into()).collect();
                    this.list.reset(this.lines.len());
                    this.detail = Some(detail);
                }
                Err(err) => this.error = Some(err.message),
            }
            cx.notify();
        });
        Self {
            host,
            call_id,
            detail: None,
            error: None,
            original: false,
            lines: Vec::new(),
            list: ListState::new(0, ListAlignment::Top, px(200.)),
            question,
            asking: None,
            refused: None,
            _typing,
        }
    }

    /// How many questions are left about this call.
    fn left(&self) -> usize {
        let asked = self.detail.as_ref().map_or(0, |it| it.questions.len());
        MAX_QUESTIONS.saturating_sub(asked)
    }

    fn ask(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let question = self.question.read(cx).value().trim().to_owned();
        if question.is_empty() || self.asking.is_some() || self.left() == 0 {
            return;
        }
        self.asking = Some(question.clone());
        self.refused = None;
        self.question.update(cx, |input, cx| {
            input.set_value("", window, cx);
            input.set_disabled(true, cx);
        });
        cx.emit(Grew);
        cx.notify();
        let (api, id) = (self.host.api.clone(), self.call_id.clone());
        let asked = question.clone();
        let work = async move { api.ask_note(&id, &asked).await };
        let host = self.host.clone();
        host.ask_in(work, window, cx, move |this, answer, window, cx| {
            this.asking = None;
            this.question
                .update(cx, |input, cx| input.set_disabled(false, cx));
            match (answer, &mut this.detail) {
                (Ok(answered), Some(detail)) => detail.questions.push(answered),
                (Ok(_), None) => {}
                (Err(err), _) => {
                    // Back in the field, to try again.
                    this.question
                        .update(cx, |input, cx| input.set_value(question, window, cx));
                    this.refused = Some(err.message);
                }
            }
            cx.emit(Grew);
            cx.notify();
        });
    }

    // --- Drawing -------------------------------------------------------------------------------

    fn transcript(&self, cx: &Context<Self>) -> AnyElement {
        let lines = list(
            self.list.clone(),
            cx.processor(|this: &mut Self, ix: usize, _, _| {
                let line = this.lines.get(ix).cloned().unwrap_or_default();
                muted(line)
                    .px_3()
                    .py(px(1.))
                    .line_height(px(21.))
                    .into_any_element()
            }),
        );
        div()
            .relative()
            .h(px(TRANSCRIPT))
            .py_2()
            .rounded_lg()
            .bg(color(theme::BACKGROUND))
            .child(lines.size_full())
            .child(Scrollbar::vertical(&self.list))
            .into_any_element()
    }

    fn minutes(&self, detail: &Detail) -> AnyElement {
        match &detail.polished_text {
            Some(text) => markdown(&format!("minutes-{}", self.call_id), &as_markdown(text)),
            None => muted(
                "The polished minutes aren't available for this call. The original transcript is.",
            )
            .into_any_element(),
        }
    }

    fn questions(&self, detail: &Detail, cx: &Context<Self>) -> Div {
        let asked = |text: String| {
            div().flex().justify_end().child(
                div()
                    .max_w(px(480.))
                    .px_3()
                    .py(px(6.))
                    .rounded(px(14.))
                    .bg(tint(theme::PRIMARY, 0.15))
                    .child(text),
            )
        };
        let turns = detail.questions.iter().enumerate().map(|(ix, it)| {
            let id = format!("answer-{}-{ix}", self.call_id);
            let answer = div()
                .max_w(px(540.))
                .px_3()
                .py(px(6.))
                .rounded(px(14.))
                .bg(color(theme::BACKGROUND))
                .child(markdown(&id, &as_markdown(&it.answer)));
            div()
                .flex()
                .flex_col()
                .items_start()
                .gap(px(6.))
                .child(asked(it.question.clone()).w_full())
                .child(answer)
        });
        let waiting = self.asking.clone().map(|question| {
            div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(asked(question))
                .child(
                    div()
                        .px_3()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(icon(Icon::Sparkles, 14.).text_color(color(theme::ACCENT)))
                        .child(muted("Reading the notes…")),
                )
        });
        let ready = self.asking.is_none() && !self.question.read(cx).value().trim().is_empty();
        let field = match self.left() {
            0 => small(format!(
                "You've asked the {MAX_QUESTIONS} questions a call's notes allow."
            )),
            _ => div()
                .flex()
                .items_center()
                .gap_2()
                .child(kit::off_if(
                    self.asking.is_some(),
                    kit::boxed()
                        .flex_1()
                        .min_w_0()
                        .child(Input::new(&self.question)),
                ))
                .child(kit::off_if(
                    !ready,
                    kit::primary("ask-note", "Ask")
                        .on_click(cx.listener(|this, _, window, cx| this.ask(window, cx))),
                )),
        };
        div()
            .pt_3()
            .flex()
            .flex_col()
            .gap_3()
            .border_t_1()
            .border_color(color(theme::BORDER))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(icon(Icon::Sparkles, 13.).text_color(color(theme::ACCENT)))
                    .child(heading("Ask about this call").flex_1())
                    .child(small("Only you see these")),
            )
            .children(turns)
            .children(waiting)
            .children(self.refused.clone().map(|text| kit::told(text, false)))
            .child(field)
    }
}

fn heading(text: &str) -> Div {
    small(text.to_uppercase()).font_weight(FontWeight::SEMIBOLD)
}

impl Render for FullNotes {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let all = div()
            .pt_3()
            .flex()
            .flex_col()
            .gap_3()
            .border_t_1()
            .border_color(color(theme::BORDER));
        if let Some(error) = &self.error {
            return all.child(muted(error.clone()));
        }
        let Some(detail) = &self.detail else {
            return all.child(muted("Loading the notes…"));
        };
        let (name, other) = match self.original {
            true => ("Original transcript", "View polished minutes"),
            false => ("Minutes", "View original transcript"),
        };
        let copy = self.original.then(|| {
            kit::link("copy-transcript", "Copy").on_click(cx.listener(|this, _, _, cx| {
                if let Some(detail) = &this.detail {
                    let text = detail.raw_transcript.clone();
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
                }
            }))
        });
        let turn = kit::link("other-text", other).on_click(cx.listener(|this, _, _, cx| {
            this.original = !this.original;
            cx.notify();
        }));
        let content = match self.original {
            true => self.transcript(cx),
            false => self.minutes(detail),
        };
        let asks = detail.polished_text.is_some();
        all.child(
            div()
                .flex()
                .items_center()
                .gap_3()
                .text_size(px(12.))
                .child(heading(name).flex_1())
                .children(copy)
                .child(turn),
        )
        .child(content)
        .children(asks.then(|| self.questions(detail, cx)))
    }
}
