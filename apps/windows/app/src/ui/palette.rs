//! Ctrl+K: conversations and people as you type, then the messages that say it.

use std::collections::VecDeque;
use std::ops::Range;
use std::rc::Rc;
use std::time::Duration;

use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, EventEmitter, FontWeight, HighlightStyle,
    InteractiveElement as _, IntoElement, KeyBinding, ParentElement as _, Render, ScrollHandle,
    StatefulInteractiveElement as _, Styled as _, StyledText, Subscription, Task, Window, actions,
    div, px, rgba,
};
use gpui_base::input::{Input, InputEvent, InputState};
use slack_core::api::{SearchResponse, SearchResult, search_terms};
use slack_core::store::{Found, Mark, Target};

use super::sidebar::channel_icon;
use super::when;
use crate::chat::{Chat, now_ms};
use crate::theme::{self, color};

actions!(palette, [Up, Down, Close]);

const CONTEXT: &str = "Palette";
/// The server is asked this long after the last key.
const ASK_DELAY: Duration = Duration::from_millis(300);
const KEPT_ANSWERS: usize = 20;

/// After `gpui_base::init`: of two bindings for the box, the last one wins.
pub fn init(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("up", Up, Some("Palette > Input")),
        KeyBinding::new("down", Down, Some("Palette > Input")),
        KeyBinding::new("escape", Close, Some("Palette > Input")),
        KeyBinding::new("escape", Close, Some(CONTEXT)),
    ]);
}

pub enum PaletteEvent {
    Channel(String),
    Person(String),
    Message {
        channel_id: String,
        sk: String,
        parent_sk: Option<String>,
    },
    Close,
}

/// To be drawn from the window's top left corner, over everything.
pub struct Palette {
    chat: Entity<Chat>,
    input: Entity<InputState>,
    found: Vec<Found>,
    answer: Option<Rc<SearchResponse>>,
    /// The latest first, to go back over a query without asking again.
    kept: VecDeque<(String, Rc<SearchResponse>)>,
    note: Option<&'static str>,
    selected: usize,
    scroll: ScrollHandle,
    /// Dropped by the next key: only the last query's answer is shown.
    asking: Option<Task<()>>,
    _typed: Subscription,
}

impl EventEmitter<PaletteEvent> for Palette {}

impl Palette {
    pub fn new(chat: Entity<Chat>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Search conversations, people and messages")
        });
        input.update(cx, |input, cx| input.focus(window, cx));
        let _typed = cx.subscribe(&input, |this, _, event, cx| match event {
            InputEvent::Change => this.typed(cx),
            InputEvent::PressEnter { .. } => this.choose(this.selected, cx),
            _ => {}
        });
        let found = chat.read(cx).store.find("");
        Self {
            chat,
            input,
            found,
            answer: None,
            kept: VecDeque::new(),
            note: None,
            selected: 0,
            scroll: ScrollHandle::new(),
            asking: None,
            _typed,
        }
    }

    fn typed(&mut self, cx: &mut Context<Self>) {
        let query = self.input.read(cx).value().trim().to_owned();
        self.found = self.chat.read(cx).store.find(&query);
        self.answer = None;
        self.note = None;
        self.asking = None;
        self.select(0, cx);
        if search_terms(&query).is_empty() {
            return;
        }
        if let Some((_, answer)) = self.kept.iter().find(|(kept, _)| *kept == query) {
            self.answer = Some(answer.clone());
            return;
        }
        self.note = Some("Searching messages…");
        self.asking = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(ASK_DELAY).await;
            let asked = this.update(cx, |this, cx| {
                let query = query.clone();
                this.chat.update(cx, |chat, cx| chat.search(query, cx))
            });
            let Ok(asked) = asked else { return };
            let answer = asked.await;
            let _ = this.update(cx, |this, cx| {
                this.asking = None;
                this.answered(query, answer.ok(), cx);
            });
        }));
    }

    fn answered(&mut self, query: String, answer: Option<SearchResponse>, cx: &mut Context<Self>) {
        self.note = match &answer {
            None => Some("Couldn't search the messages."),
            Some(_) => None,
        };
        if let Some(answer) = answer.map(Rc::new) {
            self.kept.push_front((query, answer.clone()));
            self.kept.truncate(KEPT_ANSWERS);
            self.answer = Some(answer);
        }
        cx.notify();
    }

    fn results(&self) -> &[SearchResult] {
        match &self.answer {
            Some(answer) => &answer.results,
            None => &[],
        }
    }

    fn select(&mut self, ix: usize, cx: &mut Context<Self>) {
        self.selected = ix;
        self.scroll.scroll_to_item(ix);
        cx.notify();
    }

    /// Round from one end to the other.
    fn step(&mut self, down: bool, cx: &mut Context<Self>) {
        let count = self.found.len() + self.results().len();
        if count > 0 {
            let by = if down { 1 } else { count - 1 };
            self.select((self.selected + by) % count, cx);
        }
    }

    fn choose(&mut self, ix: usize, cx: &mut Context<Self>) {
        let event = if let Some(found) = self.found.get(ix) {
            match &found.target {
                Target::Channel(id) => PaletteEvent::Channel(id.clone()),
                Target::Person(id) => PaletteEvent::Person(id.clone()),
            }
        } else if let Some(result) = self.results().get(ix - self.found.len()) {
            PaletteEvent::Message {
                channel_id: result.channel_id.clone(),
                sk: result.sk.clone(),
                parent_sk: result.parent_sk.clone(),
            }
        } else {
            return;
        };
        cx.emit(event);
    }

    fn row(&self, ix: usize, cx: &Context<Self>) -> gpui::Stateful<gpui::Div> {
        let row = div()
            .id(ix)
            .w_full()
            .px_3()
            .py(px(6.))
            .rounded_md()
            .cursor_pointer()
            .hover(|s| s.bg(color(theme::HOVER)))
            .on_click(cx.listener(move |this, _, _, cx| this.choose(ix, cx)));
        match ix == self.selected {
            true => row.bg(color(theme::BORDER)),
            false => row,
        }
    }

    fn conversation(&self, ix: usize, found: &Found, cx: &Context<Self>) -> AnyElement {
        let mark = match found.mark {
            Mark::Channel(kind) => channel_icon(kind, 15.).into_any_element(),
            Mark::Person { online } => {
                let dot = div().size(px(8.)).rounded_full().border_1();
                match online {
                    true => dot
                        .bg(color(theme::ONLINE))
                        .border_color(color(theme::ONLINE)),
                    false => dot.border_color(color(theme::MUTED)),
                }
                .into_any_element()
            }
        };
        self.row(ix, cx)
            .flex()
            .items_center()
            .gap_2()
            .child(
                div()
                    .w(px(16.))
                    .flex_none()
                    .flex()
                    .justify_center()
                    .text_color(color(theme::MUTED))
                    .child(mark),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(color(theme::STRONG))
                    .child(found.label.clone()),
            )
            .into_any_element()
    }

    fn message(
        &self,
        ix: usize,
        result: &SearchResult,
        first: bool,
        cx: &Context<Self>,
    ) -> AnyElement {
        let store = &self.chat.read(cx).store;
        let day = when::day_label(when::day_of(result.created_at), when::day_of(now_ms()));
        let thread = if result.parent_sk.is_some() {
            " · thread"
        } else {
            ""
        };
        let context = format!(
            "{} · {} · {day}, {}{thread}",
            store.name_of(&result.user_id),
            store.label_of(&result.channel_id),
            when::time_of(result.created_at),
        );
        let marked = HighlightStyle {
            color: Some(color(theme::ACCENT).into()),
            font_weight: Some(FontWeight::SEMIBOLD),
            ..Default::default()
        };
        let snippet = &result.snippet;
        let highlights = byte_ranges(&snippet.text, &snippet.highlights);
        let text = StyledText::new(snippet.text.clone())
            .with_highlights(highlights.into_iter().map(|range| (range, marked)));
        let row = self
            .row(ix, cx)
            .child(
                div()
                    .truncate()
                    .text_size(px(12.))
                    .text_color(color(theme::MUTED))
                    .child(context),
            )
            .child(div().line_clamp(2).text_sm().child(text));
        // Its title goes with the first one: each child of the list is one result.
        div()
            .children(first.then(|| {
                div()
                    .px_3()
                    .pt_2()
                    .pb_1()
                    .text_size(px(12.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(color(theme::MUTED))
                    .child("Messages")
            }))
            .child(row)
            .into_any_element()
    }
}

/// The server counts as JavaScript does, in UTF-16 units; Rust counts bytes.
fn byte_ranges(text: &str, marks: &[(usize, usize)]) -> Vec<Range<usize>> {
    let byte_at = |unit: usize| {
        let mut units = 0;
        for (byte, c) in text.char_indices() {
            if units >= unit {
                return byte;
            }
            units += c.len_utf16();
        }
        text.len()
    };
    let mut ranges: Vec<Range<usize>> = Vec::with_capacity(marks.len());
    for &(start, end) in marks {
        // In order and apart from each other, whatever came.
        let after = ranges.last().map_or(0, |range| range.end);
        let range = byte_at(start).max(after)..byte_at(end);
        if !range.is_empty() {
            ranges.push(range);
        }
    }
    ranges
}

impl Render for Palette {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let results = self.results();
        let mut rows: Vec<AnyElement> = self
            .found
            .iter()
            .enumerate()
            .map(|(ix, found)| self.conversation(ix, found, cx))
            .collect();
        rows.extend(
            results
                .iter()
                .enumerate()
                .map(|(ix, result)| self.message(self.found.len() + ix, result, ix == 0, cx)),
        );
        let note = match (self.note, rows.is_empty()) {
            (None, true) => Some("Nothing found."),
            (note, _) => note,
        };
        div()
            .id("palette")
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .justify_center()
            .items_start()
            .pt(px(72.))
            .bg(rgba(0x00000080))
            .key_context(CONTEXT)
            .on_action(cx.listener(|this, _: &Up, _, cx| this.step(false, cx)))
            .on_action(cx.listener(|this, _: &Down, _, cx| this.step(true, cx)))
            .on_action(cx.listener(|_, _: &Close, _, cx| cx.emit(PaletteEvent::Close)))
            .child(
                div()
                    .w(px(600.))
                    .overflow_hidden()
                    .rounded_lg()
                    .border_1()
                    .border_color(color(theme::BORDER))
                    .bg(color(theme::RAISED))
                    .shadow_lg()
                    .on_mouse_down_out(cx.listener(|_, _, _, cx| cx.emit(PaletteEvent::Close)))
                    .child(
                        div()
                            .px_4()
                            .py_3()
                            .border_b_1()
                            .border_color(color(theme::BORDER))
                            .child(Input::new(&self.input)),
                    )
                    .child(
                        div()
                            .id("results")
                            .max_h(px(460.))
                            .p_2()
                            .overflow_y_scroll()
                            .track_scroll(&self.scroll)
                            .children(rows)
                            .children(note.map(|note| {
                                div()
                                    .px_3()
                                    .py_2()
                                    .text_sm()
                                    .text_color(color(theme::MUTED))
                                    .child(note)
                            })),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::byte_ranges;

    #[test]
    fn highlights_fall_on_the_same_letters_as_in_the_web() {
        let text = "🎉 mañana café";
        let marked = |marks: &[(usize, usize)]| -> Vec<&str> {
            byte_ranges(text, marks)
                .into_iter()
                .map(|range| &text[range])
                .collect()
        };
        assert_eq!(marked(&[(3, 9), (10, 14)]), ["mañana", "café"]);
        // Out of order, over each other or past the end: never a panic.
        assert_eq!(
            marked(&[(3, 9), (5, 9), (10, 99), (50, 60)]),
            ["mañana", "café"]
        );
    }
}
