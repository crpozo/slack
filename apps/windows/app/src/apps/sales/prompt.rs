//! What the assistant needs to be told before it writes: a recipient, a brief, a question.

use gpui::{
    Context, Entity, EventEmitter, IntoElement, ParentElement as _, Render, ScrollHandle,
    StatefulInteractiveElement as _, Subscription, Window, div,
};
use gpui_base::input::{InputEvent, Textarea, TextareaState};

use super::work::Work;
use super::{Said, parts};
use crate::ui::kit;

/// What is asked, and an example of it.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Question {
    pub asks: &'static str,
    pub example: &'static str,
}

/// It stays while the assistant writes, and whoever opened it closes it when it is done.
pub struct Prompt {
    work: Entity<Work>,
    name: &'static str,
    question: Question,
    input: Entity<TextareaState>,
    scroll: ScrollHandle,
    _subscriptions: [Subscription; 2],
}

impl EventEmitter<Said> for Prompt {}

impl Prompt {
    pub fn new(
        work: Entity<Work>,
        name: &'static str,
        question: Question,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = kit::area(question.example, "", (6, 14), window, cx);
        input.update(cx, |input, cx| input.focus(window, cx));
        let _subscriptions = [
            cx.observe(&work, |_, _, cx| cx.notify()),
            cx.subscribe(&input, |_, _, event, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            }),
        ];
        Self {
            work,
            name,
            question,
            input,
            scroll: ScrollHandle::new(),
            _subscriptions,
        }
    }

    fn write(&mut self, cx: &mut Context<Self>) {
        let input = self.input.read(cx).value().trim().to_owned();
        if !input.is_empty() && self.work.read(cx).running.is_none() {
            cx.emit(Said::Write(input));
        }
    }
}

impl Render for Prompt {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let running = self.work.read(cx).running.is_some();
        let empty = self.input.read(cx).value().trim().is_empty();
        let label = if running { "Generando…" } else { "Generar" };
        let write =
            kit::primary("write", label).on_click(cx.listener(|this, _, _, cx| this.write(cx)));
        let body = div().child(kit::field(
            self.question.asks,
            kit::boxed().child(Textarea::new(&self.input)),
        ));
        kit::dialog(
            self.name,
            560.,
            &self.scroll,
            body,
            vec![
                parts::cancel("Cancelar", cx),
                kit::off_if(running || empty, write).into_any_element(),
            ],
            parts::closes(cx),
        )
    }
}
