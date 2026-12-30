//! "Pregunta a la IA": questions about the day's news, which cite the stories they rest on. The
//! web's `NewsChat.tsx`. What was said is kept by [`Today`], so it is still here on coming back.

use gpui::{
    AnyElement, Context, Div, Entity, EventEmitter, FontWeight, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, ScrollHandle, StatefulInteractiveElement as _,
    Styled as _, Subscription, Window, div, px,
};
use gpui_base::input::{InputEvent, Textarea, TextareaState};
use slack_core::apps::assistant::Speaker;
use slack_core::apps::news::{Citation, MAX_QUESTION, Said, with_links};

use super::today::Today;
use crate::apps::AppEvent;
use crate::apps::tasks::keep_to;
use crate::assets::{Icon, icon};
use crate::theme::{self, color, tint};
use crate::ui::message::markdown;
use crate::ui::{kit, open_link, tip};

const SUGGESTIONS: [&str; 4] = [
    "¿Cuál es la noticia más importante de hoy y por qué?",
    "¿Qué deberíamos probar o hacer esta semana en MindfulTech?",
    "¿Qué noticias afectan a nuestros clientes?",
    "Resume las tendencias en 3 puntos.",
];

/// It says [`AppEvent::Close`] for its ✕.
pub struct NewsChat {
    today: Entity<Today>,
    draft: Entity<TextareaState>,
    scroll: ScrollHandle,
    /// What was on screen: something more is scrolled to.
    seen: (usize, bool, bool),
    _events: [Subscription; 2],
}

impl EventEmitter<AppEvent> for NewsChat {}

impl NewsChat {
    pub fn new(today: Entity<Today>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let draft = kit::area("Pregunta sobre las noticias…", "", (1, 5), window, cx);
        draft.update(cx, |input, cx| input.set_submit_on_enter(true, cx));
        let _events = [
            cx.observe(&today, |this, _, cx| this.follow(cx)),
            cx.subscribe_in(
                &draft,
                window,
                |this, draft, event, window, cx| match event {
                    InputEvent::PressEnter { shift: false, .. } => this.submit(window, cx),
                    InputEvent::Change => {
                        keep_to(draft, MAX_QUESTION, window, cx);
                        cx.notify();
                    }
                    _ => {}
                },
            ),
        ];
        let scroll = ScrollHandle::new();
        scroll.scroll_to_bottom();
        Self {
            seen: Self::now(&today, cx),
            today,
            draft,
            scroll,
            _events,
        }
    }

    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.draft.update(cx, |input, cx| input.focus(window, cx));
    }

    fn now(today: &Entity<Today>, cx: &gpui::App) -> (usize, bool, bool) {
        let today = today.read(cx);
        (today.said.len(), today.asking, today.ask_error.is_some())
    }

    fn follow(&mut self, cx: &mut Context<Self>) {
        let now = Self::now(&self.today, cx);
        if now != self.seen {
            self.seen = now;
            self.scroll.scroll_to_bottom();
        }
        cx.notify();
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let question = self.draft.read(cx).value().trim().to_owned();
        self.send(&question, window, cx);
    }

    fn send(&mut self, question: &str, window: &mut Window, cx: &mut Context<Self>) {
        if question.is_empty() || self.today.read(cx).asking {
            return;
        }
        self.draft.update(cx, |input, cx| {
            input.set_value("", window, cx);
            input.focus(window, cx);
        });
        self.today.update(cx, |today, cx| today.ask(question, cx));
    }

    // --- Drawing -------------------------------------------------------------------------

    fn header(&self, cx: &Context<Self>) -> Div {
        let today = self.today.read(cx);
        let about = format!(
            "Sobre las {} historias de hoy y su análisis",
            today.story_count()
        );
        let clear = (!today.said.is_empty()).then(|| {
            kit::tool("clear-news", Icon::Trash, "Borrar la conversación").on_click(
                cx.listener(|this, _, _, cx| this.today.update(cx, |today, cx| today.clear(cx))),
            )
        });
        div()
            .flex_none()
            .px_4()
            .py_3()
            .flex()
            .items_center()
            .gap(px(10.))
            .border_b_1()
            .border_color(color(theme::BORDER))
            .child(
                div()
                    .flex_none()
                    .size(px(32.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_lg()
                    .border_1()
                    .border_color(tint(theme::PRIMARY, 0.4))
                    .bg(tint(theme::PRIMARY, 0.15))
                    .child(icon(Icon::Sparkles, 16.).text_color(color(theme::ACCENT))),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(kit::strong("Pregunta a la IA").truncate())
                    .child(kit::small(about).text_size(px(11.)).truncate()),
            )
            .children(clear)
            .child(
                kit::tool("close-news-chat", Icon::Close, "Cerrar")
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(AppEvent::Close))),
            )
    }

    /// What to ask, while nothing has been.
    fn start(&self, cx: &Context<Self>) -> Div {
        let ideas = SUGGESTIONS.iter().enumerate().map(|(ix, idea)| {
            div()
                .id(("idea", ix))
                .px_3()
                .py_2()
                .rounded(px(12.))
                .border_1()
                .border_color(color(theme::BORDER))
                .bg(tint(theme::TEXT, 0.03))
                .cursor_pointer()
                .text_size(px(13.))
                .hover(|s| {
                    s.bg(tint(theme::PRIMARY, 0.08))
                        .border_color(tint(theme::PRIMARY, 0.5))
                })
                .child(*idea)
                .on_click(cx.listener(|this, _, window, cx| this.send(idea, window, cx)))
        });
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(kit::muted(
                "Pregunta lo que quieras sobre las noticias de hoy: qué significan, cómo se \
                 relacionan, qué hacer con ellas. La IA cita las historias en las que se basa.",
            ))
            .child(div().flex().flex_col().gap_2().children(ideas))
    }

    /// Why there is no answer, and to try again.
    fn failed(&self, error: String, cx: &Context<Self>) -> Div {
        let last = self.today.read(cx).said.last();
        let unanswered = last.is_some_and(|it| it.who == Speaker::User);
        let again = unanswered.then(|| {
            kit::link("retry-news", "Reintentar")
                .font_weight(FontWeight::SEMIBOLD)
                .on_click(
                    cx.listener(|this, _, _, cx| this.today.update(cx, |it, cx| it.retry(cx))),
                )
        });
        div()
            .px_3()
            .py_2()
            .flex()
            .items_center()
            .gap_2()
            .rounded(px(12.))
            .border_1()
            .border_color(tint(theme::WARNING, 0.4))
            .bg(tint(theme::WARNING, 0.1))
            .text_size(px(12.))
            .child(div().flex_1().min_w_0().child(error))
            .children(again)
    }

    fn writing(&self, cx: &Context<Self>) -> Div {
        let ready = {
            let draft = self.draft.read(cx).value();
            !self.today.read(cx).asking && !draft.trim().is_empty()
        };
        let send = div()
            .id("ask-news")
            .flex_none()
            .size(px(36.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(12.))
            .bg(color(theme::PRIMARY))
            .cursor_pointer()
            .tooltip(tip("Enviar (Enter)".into()))
            .child(icon(Icon::Send, 16.).text_color(color(theme::ON_ACCENT)))
            .on_click(cx.listener(|this, _, window, cx| this.submit(window, cx)));
        div()
            .flex_none()
            .p_3()
            .flex()
            .items_end()
            .gap_2()
            .border_t_1()
            .border_color(color(theme::BORDER))
            .child(
                kit::boxed()
                    .flex_1()
                    .min_w_0()
                    .child(Textarea::new(&self.draft)),
            )
            .child(kit::off_if(!ready, send))
    }
}

/// Something that was said: a question at the right, and an answer with its stories.
fn turn((ix, said): (usize, &Said)) -> AnyElement {
    if said.who == Speaker::User {
        return div()
            .ml(px(32.))
            .px_3()
            .py_2()
            .rounded(px(16.))
            .bg(tint(theme::PRIMARY, 0.2))
            .child(said.content.clone())
            .into_any_element();
    }
    let text = with_links(&said.content, &said.sources);
    let sources = said.sources.iter().enumerate();
    let sources: Vec<_> = sources.map(|(at, it)| source(ix, at, it)).collect();
    div()
        .flex()
        .flex_col()
        .gap_2()
        .child(markdown(&format!("news-{ix}"), &text))
        .children((!sources.is_empty()).then(|| div().flex().flex_col().children(sources)))
        .into_any_element()
}

fn source(ix: usize, at: usize, source: &Citation) -> AnyElement {
    let link = source.link.clone();
    div()
        .id(("source", ix * 1000 + at))
        .px(px(6.))
        .py_1()
        .flex()
        .items_center()
        .gap_2()
        .rounded_lg()
        .cursor_pointer()
        .text_size(px(11.))
        .text_color(color(theme::MUTED))
        .hover(|s| s.bg(color(theme::HOVER)).text_color(color(theme::TEXT)))
        .tooltip(tip(source.title.clone().into()))
        .child(
            div()
                .flex_none()
                .min_w(px(18.))
                .h(px(18.))
                .px_1()
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .bg(tint(theme::PRIMARY, 0.15))
                .text_color(color(theme::ACCENT))
                .font_family(crate::ui::MONO)
                .text_size(px(10.))
                .child(source.n.to_string()),
        )
        .child(kit::strong(source.source_name.clone()).flex_none())
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .child(source.title.clone()),
        )
        .on_click(move |_, _, cx| open_link(&link, cx))
        .into_any_element()
}

impl Render for NewsChat {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let today = self.today.read(cx);
        let empty = today.said.is_empty().then(|| self.start(cx));
        let said = today.said.iter().enumerate().map(turn);
        let thinking = today.asking.then(|| {
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(icon(Icon::Sparkles, 14.).text_color(color(theme::ACCENT)))
                .child(kit::small("Pensando sobre las noticias…"))
        });
        let error = today.ask_error.clone().filter(|_| !today.asking);
        let list = div()
            .p_4()
            .flex()
            .flex_col()
            .gap_4()
            .children(empty)
            .children(said)
            .children(thinking)
            .children(error.map(|error| self.failed(error, cx)));
        div()
            .size_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .rounded(px(18.))
            .border_1()
            .border_color(color(theme::BORDER))
            .bg(color(theme::RAISED))
            .child(self.header(cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .child(kit::scrolls("news-said", &self.scroll, list)),
            )
            .child(self.writing(cx))
    }
}
