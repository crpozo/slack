//! What the catalog, a skill's drawer and the pop-ups share: the badges and a few buttons.

use gpui::{
    AnyElement, App, Context, Div, ElementId, EventEmitter, FontWeight, InteractiveElement as _,
    IntoElement, ParentElement as _, SharedString, Stateful, StatefulInteractiveElement as _,
    Styled as _, Window, div, px,
};
use slack_core::apps::skills::{About, repo_label};

use super::SheetEvent;
use crate::assets::{Icon, icon};
use crate::theme::{self, color, tint};
use crate::ui::{kit, open_link, tip};

/// The one of code: a command, a path, a `SKILL.md`.
pub const MONO: &str = "Consolas";

fn badge() -> Div {
    div()
        .max_w_full()
        .min_w_0()
        .h(px(20.))
        .px(px(6.))
        .flex()
        .items_center()
        .gap_1()
        .rounded_md()
        .text_size(px(11.))
}

/// `/security-audit`: how it is called in Claude Code.
pub fn invocation(slug: &str) -> Div {
    badge()
        .border_1()
        .border_color(tint(theme::PRIMARY, 0.3))
        .bg(tint(theme::PRIMARY, 0.1))
        .font_family(MONO)
        .text_color(color(theme::ACCENT))
        .child(div().min_w_0().truncate().child(format!("/{slug}")))
}

pub fn category(about: &About) -> Div {
    badge()
        .bg(color(theme::HOVER))
        .text_color(color(theme::MUTED))
        .child(about.category.label())
}

/// Where it comes from: its repository, or whoever of the team added it.
pub fn source(about: &About) -> AnyElement {
    let Some(repo) = about.repo() else {
        let says = format!("MindfulTech · {}", about.author_name);
        return badge()
            .id("source")
            .bg(tint(theme::PRIMARY, 0.12))
            .tooltip(tip(says.into()))
            .child(
                kit::strong("MindfulTech")
                    .flex_none()
                    .text_color(color(theme::ACCENT)),
            )
            .child(
                kit::muted(format!("· {}", about.author_name))
                    .min_w_0()
                    .truncate(),
            )
            .into_any_element();
    };
    let label = repo_label(repo).to_owned();
    let repo = repo.to_owned();
    badge()
        .id("source")
        .bg(color(theme::HOVER))
        .text_color(color(theme::MUTED))
        .cursor_pointer()
        .hover(|s| s.text_color(color(theme::TEXT)))
        .tooltip(tip(format!("GitHub: {label}").into()))
        .child(icon(Icon::Github, 13.))
        .child(div().min_w_0().truncate().child(label))
        .on_click(move |_, _, cx| open_link(&repo, cx))
        .into_any_element()
}

/// A button with its icon and an edge; `lit`, in green. It has a hover: don't give it another.
pub fn action(
    id: impl Into<ElementId>,
    glyph: Icon,
    label: impl Into<SharedString>,
    lit: bool,
) -> Stateful<Div> {
    let (edge, text) = match lit {
        true => (tint(theme::PRIMARY, 0.5), theme::ACCENT),
        false => (color(theme::BORDER), theme::TEXT),
    };
    div()
        .id(id)
        .flex_none()
        .h(px(32.))
        .px(px(10.))
        .flex()
        .items_center()
        .gap(px(6.))
        .rounded_md()
        .border_1()
        .border_color(edge)
        .cursor_pointer()
        .text_size(px(13.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(color(text))
        .hover(|s| s.bg(color(theme::HOVER)))
        .child(icon(glyph, 14.).text_color(color(text)))
        .child(label.into())
}

/// The part of a pop-up or of the drawer that stands out.
pub fn highlighted() -> Div {
    div()
        .p_4()
        .flex()
        .flex_col()
        .gap_2()
        .rounded_lg()
        .border_1()
        .border_color(tint(theme::PRIMARY, 0.35))
        .bg(tint(theme::PRIMARY, 0.07))
}

/// Closes the pop-up this belongs to.
pub fn closes<V: EventEmitter<SheetEvent> + 'static>(
    cx: &Context<V>,
) -> impl Fn(&mut Window, &mut App) + Clone + 'static + use<V> {
    let view = cx.weak_entity();
    move |_, cx| {
        let _ = view.update(cx, |_, cx| cx.emit(SheetEvent::Close));
    }
}

pub fn cancel<V: EventEmitter<SheetEvent> + 'static>(cx: &Context<V>) -> AnyElement {
    kit::quiet("cancel", "Cancelar")
        .on_click(cx.listener(|_, _, _, cx| cx.emit(SheetEvent::Close)))
        .into_any_element()
}
