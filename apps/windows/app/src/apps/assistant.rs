//! The AI of a conversation: questions about what was said in it. The web's
//! `ChannelAssistant.tsx`.

use std::collections::HashMap;

use gpui::{
    Context, Entity, EventEmitter, FontWeight, Global, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, ScrollHandle, StatefulInteractiveElement as _, Styled as _,
    Subscription, Window, div, px,
};
use gpui_base::input::{InputEvent, Textarea, TextareaState};
use slack_core::apps::assistant::{Speaker, Turn};

use super::tasks::keep_to;
use super::{AppEvent, Host};
use crate::assets::{Icon, icon};
use crate::theme::{self, color, tint};
use crate::ui::kit::{self, small};
use crate::ui::message::markdown;

const SUGGESTIONS: [&str; 4] = [
    "¿Qué queda pendiente y quién lo tiene?",
    "Resume lo más importante de esta semana",
    "¿Qué decisiones o aprobaciones se tomaron?",
    "¿Qué me falta responder?",
];
const MAX_QUESTION: usize = 1000;

/// What was asked in each conversation, until the app closes.
#[derive(Default)]
struct Asked(HashMap<String, Vec<Turn>>);

impl Global for Asked {}

pub struct Assistant {
    host: Host,
    channel_id: String,
    title: String,
    turns: Vec<Turn>,
    question: Entity<TextareaState>,
    asking: bool,
    error: Option<String>,
    scroll: ScrollHandle,
    _typed: Subscription,
}

impl EventEmitter<AppEvent> for Assistant {}

impl crate::apps::Sheet for Assistant {}

impl Assistant {
    pub fn new(
        host: Host,
        channel_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let store = &host.chat.read(cx).store;
        let title = match store.is_dm(&channel_id) {
            true => store.label_of(&channel_id),
            false => format!("#{}", store.label_of(&channel_id)),
        };
        let question = kit::area("Pregunta sobre este chat…", "", (2, 5), window, cx);
        question.update(cx, |input, cx| {
            input.set_submit_on_enter(true, cx);
            input.focus(window, cx);
        });
        let _typed =
            cx.subscribe_in(
                &question,
                window,
                |this, question, event, window, cx| match event {
                    InputEvent::PressEnter { shift: false, .. } => this.submit(window, cx),
                    InputEvent::Change => {
                        keep_to(question, MAX_QUESTION, window, cx);
                        cx.notify();
                    }
                    _ => {}
                },
            );
        let turns = cx.default_global::<Asked>().0.get(&channel_id).cloned();
        Self {
            host,
            channel_id,
            title,
            turns: turns.unwrap_or_default(),
            question,
            asking: false,
            error: None,
            scroll: ScrollHandle::new(),
            _typed,
        }
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let question = self.question.read(cx).value().trim().to_owned();
        self.ask(question, window, cx);
    }

    fn ask(&mut self, question: String, window: &mut Window, cx: &mut Context<Self>) {
        if question.is_empty() || self.asking {
            return;
        }
        let question: String = question.chars().take(MAX_QUESTION).collect();
        let before = self.turns.clone();
        self.turns.push(Turn {
            who: Speaker::User,
            content: question.clone(),
            read: None,
        });
        self.asking = true;
        self.error = None;
        self.question
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.scroll.scroll_to_bottom();
        cx.notify();
        let (api, channel_id) = (self.host.api.clone(), self.channel_id.clone());
        let asked = question.clone();
        self.host.clone().ask_in(
            async move { api.ask_channel(&channel_id, &asked, &before).await },
            window,
            cx,
            move |this, answer, window, cx| {
                this.asking = false;
                match answer {
                    Ok(turn) => {
                        this.turns.push(turn);
                        let kept = this.turns.clone();
                        let all = &mut cx.default_global::<Asked>().0;
                        all.insert(this.channel_id.clone(), kept);
                    }
                    Err(err) => {
                        // Back in the box, to try again.
                        this.turns.pop();
                        this.error = Some(err.message);
                        this.question
                            .update(cx, |input, cx| input.set_value(question, window, cx));
                    }
                }
                this.scroll.scroll_to_bottom();
                cx.notify();
            },
        );
    }

    fn turn(&self, (ix, turn): (usize, &Turn)) -> gpui::Div {
        match turn.who {
            Speaker::User => div().flex().justify_end().child(
                div()
                    .max_w(px(440.))
                    .px_3()
                    .py_2()
                    .rounded(px(14.))
                    .bg(tint(theme::PRIMARY, 0.2))
                    .child(turn.content.clone()),
            ),
            Speaker::Assistant => div()
                .child(
                    kit::card()
                        .px_3()
                        .py_2()
                        .child(markdown(&format!("answer-{ix}"), &turn.content)),
                )
                .children(turn.read.map(|read| {
                    let unit = if read == 1 { "mensaje" } else { "mensajes" };
                    small(format!("Según {read} {unit} de este chat")).px_1()
                })),
        }
    }

    fn start(&self, cx: &Context<Self>) -> gpui::Div {
        let ideas = SUGGESTIONS.iter().enumerate().map(|(ix, idea)| {
            div()
                .id(("idea", ix))
                .px_3()
                .py(px(6.))
                .rounded_full()
                .border_1()
                .border_color(tint(theme::PRIMARY, 0.4))
                .cursor_pointer()
                .text_size(px(12.))
                .font_weight(FontWeight::MEDIUM)
                .hover(|s| s.bg(tint(theme::PRIMARY, 0.1)))
                .child(*idea)
                .on_click(
                    cx.listener(|this, _, window, cx| this.ask((*idea).to_owned(), window, cx)),
                )
        });
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(icon(Icon::Sparkles, 16.).text_color(color(theme::ACCENT)))
                    .child(kit::muted(
                        "Pregúntame sobre esta conversación: leo sus mensajes (hilos incluidos) y \
                         te respondo con lo que dicen.",
                    )
                    .flex_1()
                    .min_w_0()),
            )
            .child(div().flex().flex_wrap().gap_2().children(ideas))
    }
}

impl Render for Assistant {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let empty = self.turns.is_empty().then(|| self.start(cx));
        let body = div()
            .min_h(px(240.))
            .flex()
            .flex_col()
            .gap_3()
            .children(empty)
            .children(self.turns.iter().enumerate().map(|turn| self.turn(turn)))
            .children(self.asking.then(|| {
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(icon(Icon::Sparkles, 15.).text_color(color(theme::ACCENT)))
                    .child(kit::muted("Leyendo la conversación…"))
            }))
            .children(self.error.clone().map(|text| kit::told(text, false)));
        let ready = !self.asking && !self.question.read(cx).value().trim().is_empty();
        let writing = div()
            .flex_1()
            .flex()
            .items_end()
            .gap_2()
            .child(
                kit::boxed()
                    .flex_1()
                    .min_w_0()
                    .child(Textarea::new(&self.question)),
            )
            .child(kit::off_if(
                !ready,
                kit::primary("ask", "Preguntar")
                    .on_click(cx.listener(|this, _, window, cx| this.submit(window, cx))),
            ));
        let view = cx.weak_entity();
        kit::dialog(
            format!("IA de {}", self.title),
            620.,
            &self.scroll,
            body,
            vec![writing.into_any_element()],
            move |_, cx| {
                let _ = view.update(cx, |_, cx| cx.emit(AppEvent::Close));
            },
        )
    }
}
