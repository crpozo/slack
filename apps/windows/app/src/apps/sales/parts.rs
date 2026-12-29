//! What the sections of sales and its pop-ups share.

use gpui::{
    AnyElement, App, Context, Div, ElementId, EventEmitter, FontWeight, InteractiveElement as _,
    IntoElement, ParentElement as _, SharedString, Stateful, StatefulInteractiveElement as _,
    Styled as _, Window, div, px,
};
use slack_core::apps::sales::text::{day, day_and_time};
use slack_core::apps::sales::{Status, Tone, Worth};

use super::Said;
use crate::apps::calendar;
use crate::theme::{self, Token, color, tint};
use crate::ui::{kit, tip, when};

// --- Words -------------------------------------------------------------------------------

pub fn tone_of(tone: Tone) -> Token {
    match tone {
        Tone::Good => theme::ACCENT,
        Tone::Warn => theme::WARNING,
        Tone::Bad => theme::DANGER,
    }
}

/// Of a risk, or of something that nobody has written down.
pub fn gap_tone(risk: bool) -> Token {
    if risk { theme::DANGER } else { theme::WARNING }
}

pub fn status_tone(status: Status) -> Token {
    match status {
        Status::Client => theme::ACCENT,
        Status::AtRisk => theme::DANGER,
        Status::Prospect | Status::Inactive => theme::MUTED,
    }
}

pub fn worth_tone(worth: Worth) -> Token {
    match worth {
        Worth::Fact | Worth::Quote => theme::ACCENT,
        Worth::Hypothesis => theme::WARNING,
        Worth::Missing => theme::DANGER,
        Worth::Action => theme::SKY,
        Worth::Paraphrase => theme::MUTED,
    }
}

/// A `kit::chip` of a text that may take more than one line.
pub fn note(text: impl Into<SharedString>, tone: Token) -> Div {
    div()
        .max_w_full()
        .px(px(7.))
        .py(px(2.))
        .rounded(px(10.))
        .text_size(px(11.))
        .line_height(px(16.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(color(tone))
        .bg(tint(tone, 0.14))
        .child(text.into())
}

/// On all that is invented.
pub fn demo_tag() -> Stateful<Div> {
    kit::chip("DEMO", theme::WARNING)
        .id("demo-tag")
        .tooltip(tip("Datos ficticios de la demo".into()))
}

/// Several things in a line, or in more if they don't fit.
pub fn line(items: impl IntoIterator<Item = AnyElement>) -> Div {
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(6.))
        .children(items)
}

/// What there is of these, one after another.
pub fn joined<'a>(texts: impl IntoIterator<Item = &'a str>) -> String {
    let texts = texts.into_iter().filter(|text| !text.is_empty());
    texts.collect::<Vec<_>>().join(" · ")
}

/// `1 oportunidad`, `3 oportunidades`
pub fn count(count: usize, one: &str, more: &str) -> String {
    format!("{count} {}", if count == 1 { one } else { more })
}

/// `20 nov 2026`, on this computer's clock.
pub fn day_at(at: i64) -> String {
    day(when::day_of(at))
}

/// `vie, 20 nov, 15:00`, on this computer's clock.
pub fn moment_at(at: i64) -> String {
    day_and_time(when::day_of(at), calendar::time_of(at))
}

// --- Buttons -----------------------------------------------------------------------------

/// `main`: filled. It has a hover: don't give it another.
pub fn button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    main: bool,
) -> Stateful<Div> {
    let button = match main {
        true => kit::primary(id, label),
        false => kit::quiet(id, label),
    };
    button.h(px(26.)).px(px(10.)).text_size(px(12.))
}

/// A text that leads somewhere, underlined under the pointer.
pub fn leads(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Stateful<Div> {
    div()
        .id(id)
        .min_w_0()
        .cursor_pointer()
        .hover(|s| s.underline())
        .child(label.into())
}

// --- Boxes -------------------------------------------------------------------------------

/// A part of a section: its name, what is done with it, and its content.
pub fn card(
    name: impl Into<SharedString>,
    actions: impl IntoIterator<Item = AnyElement>,
    content: impl IntoElement,
) -> Div {
    kit::card()
        .child(
            div()
                .min_h(px(42.))
                .px_3()
                .py(px(6.))
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .border_b_1()
                .border_color(color(theme::BORDER))
                .child(kit::strong(name).flex_1().min_w(px(160.)))
                .children(actions),
        )
        .child(div().p_3().child(content))
}

/// One under another, with a line between them.
pub fn rows<E: IntoElement>(rows: impl IntoIterator<Item = E>) -> Div {
    let rows = rows.into_iter().enumerate().map(|(ix, row)| {
        let row = div().py(px(7.)).child(row);
        match ix {
            0 => row,
            _ => row.border_t_1().border_color(tint(theme::BORDER, 0.6)),
        }
    });
    div().flex().flex_col().children(rows)
}

pub fn empty(says: impl Into<SharedString>) -> Div {
    kit::muted(says).py_4().text_center()
}

/// Side by side while each has `least`, and then one under another.
pub fn beside<E: IntoElement>(least: f32, items: impl IntoIterator<Item = E>) -> Div {
    let items = items.into_iter();
    div()
        .flex()
        .flex_wrap()
        .items_start()
        .gap_3()
        .children(items.map(move |item| div().flex_1().min_w(px(least)).child(item)))
}

/// A number with its name. `opens`: a click shows the records it comes from.
pub fn stat(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    value: impl Into<SharedString>,
    hint: Option<String>,
    tone: Token,
    opens: bool,
) -> Stateful<Div> {
    let stat = div()
        .id(id)
        .px_3()
        .py_2()
        .rounded_lg()
        .border_1()
        .border_color(color(theme::BORDER))
        .child(kit::small(label))
        .child(
            div()
                .text_size(px(20.))
                .line_height(px(28.))
                .font_weight(FontWeight::BOLD)
                .text_color(color(tone))
                .child(value.into()),
        )
        .children(hint.map(kit::small));
    match opens {
        true => stat
            .cursor_pointer()
            .hover(|s| s.bg(color(theme::HOVER)))
            .tooltip(tip("Ver los registros que lo explican".into())),
        false => stat,
    }
}

/// A row of a table. The first cell takes the room that is left; the others, `width`.
pub fn table_row(cells: impl IntoIterator<Item = AnyElement>, width: f32) -> Div {
    let cells = cells.into_iter().enumerate().map(|(ix, cell)| match ix {
        0 => div().flex_1().min_w(px(110.)).child(cell),
        _ => div()
            .flex_none()
            .w(px(width))
            .flex()
            .justify_end()
            .text_right()
            .child(cell),
    });
    div()
        .py(px(6.))
        .flex()
        .items_center()
        .gap_2()
        .children(cells)
}

pub fn table_head(names: &[&'static str], width: f32) -> Div {
    let names = names.iter().map(|name| {
        let name = kit::small(*name).font_weight(FontWeight::SEMIBOLD);
        name.into_any_element()
    });
    table_row(names, width)
}

// --- Pop-ups -----------------------------------------------------------------------------

/// Closes the pop-up this belongs to.
pub fn closes<V: EventEmitter<Said> + 'static>(
    cx: &Context<V>,
) -> impl Fn(&mut Window, &mut App) + Clone + 'static + use<V> {
    let view = cx.weak_entity();
    move |_, cx| {
        let _ = view.update(cx, |_, cx| cx.emit(Said::Close));
    }
}

pub fn cancel<V: EventEmitter<Said> + 'static>(label: &'static str, cx: &Context<V>) -> AnyElement {
    kit::quiet("cancel", label)
        .on_click(cx.listener(|_, _, _, cx| cx.emit(Said::Close)))
        .into_any_element()
}
