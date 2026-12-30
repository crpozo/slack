//! The frame of what opens over the window: a title, a body that scrolls and some buttons.

use gpui::{
    AnyElement, App, Div, FontWeight, InteractiveElement as _, MouseButton, MouseDownEvent,
    ParentElement as _, ScrollHandle, Stateful, StatefulInteractiveElement as _, Styled as _,
    Window, div, px, rgba,
};
use gpui_base::Scrollbar;

use super::icon_button;
use crate::assets::Icon;
use crate::theme::{self, color};

pub struct Modal {
    pub title: String,
    pub width: f32,
    pub scroll: ScrollHandle,
    /// Under the title, outside of what scrolls.
    pub tabs: Option<AnyElement>,
    pub body: AnyElement,
    /// As tall as this, all of it for the body, which then doesn't scroll.
    pub height: Option<f32>,
    pub buttons: Vec<AnyElement>,
}

/// `close`: the ✕ and a click outside.
pub fn render<F>(modal: Modal, close: F) -> Stateful<Div>
where
    F: Fn(&mut Window, &mut App) + Clone + 'static,
{
    let outside = close.clone();
    div()
        .id("modal")
        .absolute()
        .inset_0()
        .occlude()
        .flex()
        .justify_center()
        .items_center()
        .p_8()
        .bg(rgba(0x00000080))
        // Only what is outside of the frame: a list that opens from it may go beyond its edges.
        .on_mouse_down(MouseButton::Left, move |_: &MouseDownEvent, window, cx| {
            outside(window, cx)
        })
        .child(
            div()
                .occlude()
                .w(px(modal.width))
                .max_h_full()
                .flex()
                .flex_col()
                .overflow_hidden()
                .rounded(px(16.))
                .border_1()
                .border_color(color(theme::BORDER))
                .bg(color(theme::RAISED))
                .shadow_lg()
                .child(
                    div()
                        .flex_none()
                        .pl_5()
                        .pr_3()
                        .h(px(52.))
                        .flex()
                        .items_center()
                        .border_b_1()
                        .border_color(color(theme::BORDER))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(px(16.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(modal.title),
                        )
                        .child(
                            icon_button("close-modal", Icon::Close, 17.)
                                .on_click(move |_, window, cx| close(window, cx)),
                        ),
                )
                .children(modal.tabs)
                .child(match modal.height {
                    Some(height) => div().h(px(height)).min_h_0().child(modal.body),
                    None => div()
                        .relative()
                        .flex_1()
                        .min_h_0()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .id("modal-body")
                                .max_h_full()
                                .min_h_0()
                                .overflow_y_scroll()
                                .track_scroll(&modal.scroll)
                                .child(div().p_5().child(modal.body)),
                        )
                        .child(Scrollbar::vertical(&modal.scroll)),
                })
                .children((!modal.buttons.is_empty()).then(|| {
                    div()
                        .flex_none()
                        .px_5()
                        .py_3()
                        .flex()
                        .justify_end()
                        .gap_2()
                        .border_t_1()
                        .border_color(color(theme::BORDER))
                        .children(modal.buttons)
                })),
        )
}

/// A button with an edge and no fill, beside the main one.
pub fn quiet_button(id: &'static str, label: &'static str) -> Stateful<Div> {
    super::kit::reachable(div().id(id))
        .px_4()
        .py_2()
        .rounded_md()
        .border_1()
        .border_color(color(theme::BORDER))
        .cursor_pointer()
        .font_weight(FontWeight::SEMIBOLD)
        .hover(|s| s.bg(color(theme::HOVER)))
        .child(label)
}

pub fn heading(text: &'static str) -> Div {
    div()
        .text_size(px(12.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(color(theme::MUTED))
        .child(text)
}

/// What is copied goes in one of these: grey, and small.
pub fn grey(content: impl gpui::IntoElement) -> Div {
    div().text_color(color(theme::MUTED)).child(content)
}

pub fn muted(text: impl Into<gpui::SharedString>) -> Div {
    div().text_color(color(theme::MUTED)).child(text.into())
}
