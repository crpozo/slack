//! The window's own title bar and edges. Windows and KDE draw them; GNOME leaves them to each
//! app.

#[cfg(windows)]
use gpui::{Bounds, Pixels, Window};

/// Where the app's page is in its window: all of it, but for what is drawn here.
#[cfg(windows)]
pub fn page(window: &Window) -> Bounds<Pixels> {
    Bounds::new(
        gpui::point(gpui::px(0.), gpui::px(0.)),
        window.viewport_size(),
    )
}

#[cfg(windows)]
pub fn framed(
    content: gpui::AnyElement,
    _: impl Fn(&mut Window, &mut gpui::App) + 'static,
    _: &mut Window,
    _: &gpui::App,
) -> gpui::AnyElement {
    content
}

#[cfg(target_os = "linux")]
pub use drawn::{framed, page};

#[cfg(target_os = "linux")]
mod drawn {
    use std::rc::Rc;

    use gpui::{
        AnyElement, App, Bounds, BoxShadow, CursorStyle, Decorations, InteractiveElement as _,
        IntoElement, MouseButton, ParentElement as _, Pixels, ResizeEdge,
        StatefulInteractiveElement as _, Styled as _, Tiling, Window, WindowButton,
        WindowButtonLayout, div, hsla, point, prelude::FluentBuilder as _, px,
    };

    use crate::assets::{Icon, icon};
    use crate::theme::{self, color};

    type Close = Rc<dyn Fn(&mut Window, &mut App)>;

    /// Around the window, for its shadow and to take it by the edge.
    const EDGE: Pixels = px(10.);
    const ROUND: Pixels = px(12.);
    const HEIGHT: Pixels = px(36.);

    pub fn page(window: &Window) -> Bounds<Pixels> {
        let all = window.viewport_size();
        let Decorations::Client { tiling } = window.window_decorations() else {
            return Bounds::new(point(px(0.), px(0.)), all);
        };
        let edge = |against: bool| if against { px(0.) } else { EDGE };
        Bounds::from_corners(
            point(edge(tiling.left), edge(tiling.top) + HEIGHT),
            point(
                all.width - edge(tiling.right),
                all.height - edge(tiling.bottom),
            ),
        )
    }

    /// `close`: what the cross does.
    pub fn framed(
        content: AnyElement,
        close: impl Fn(&mut Window, &mut App) + 'static,
        window: &mut Window,
        cx: &App,
    ) -> AnyElement {
        let Decorations::Client { tiling } = window.window_decorations() else {
            window.set_client_inset(px(0.));
            return content;
        };
        window.set_client_inset(EDGE);
        let active = window.is_window_active();
        div()
            .size_full()
            .relative()
            .when(!tiling.top, |it| it.pt(EDGE))
            .when(!tiling.bottom, |it| it.pb(EDGE))
            .when(!tiling.left, |it| it.pl(EDGE))
            .when(!tiling.right, |it| it.pr(EDGE))
            .child(
                div()
                    .size_full()
                    .flex()
                    .flex_col()
                    .when(!tiling.is_tiled(), |it| {
                        it.rounded_t(ROUND).shadow(vec![
                            BoxShadow::new(px(0.), px(1.), hsla(0., 0., 0., 0.45))
                                .blur_radius(EDGE * 0.8),
                        ])
                    })
                    .child(title_bar(tiling, active, Rc::new(close), window, cx))
                    .child(div().flex_1().min_h_0().child(content)),
            )
            .children(edges(tiling))
            .into_any_element()
    }

    fn title_bar(
        tiling: Tiling,
        active: bool,
        close: Close,
        window: &Window,
        cx: &App,
    ) -> impl IntoElement + use<> {
        let layout = cx
            .button_layout()
            .unwrap_or_else(WindowButtonLayout::linux_default);
        let maximized = window.is_maximized();
        let side = |buttons: [Option<WindowButton>; 3]| {
            let buttons = buttons.into_iter().flatten();
            div()
                .flex()
                .gap_2()
                .w(px(110.))
                .children(buttons.map(|button| control(button, maximized, close.clone())))
        };
        div()
            .id("title-bar")
            .flex_none()
            .h(HEIGHT)
            .px_2()
            .flex()
            .items_center()
            .justify_between()
            .when(!tiling.is_tiled(), |it| it.rounded_t(ROUND))
            .bg(color(theme::SIDEBAR))
            .border_b_1()
            .border_color(color(theme::BORDER))
            .on_mouse_down(MouseButton::Left, |event, window, _| {
                match event.click_count {
                    2 => window.zoom_window(),
                    _ => window.start_window_move(),
                }
            })
            .on_mouse_down(MouseButton::Right, |event, window, _| {
                window.show_window_menu(event.position)
            })
            .child(side(layout.left))
            .child(
                div()
                    .text_size(px(13.))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(color(if active { theme::TEXT } else { theme::MUTED }))
                    .child("MindfulTech Slack"),
            )
            .child(side(layout.right).justify_end())
    }

    fn control(button: WindowButton, maximized: bool, close: Close) -> impl IntoElement {
        let glyph = match button {
            WindowButton::Minimize => Icon::Minus,
            // Smaller when it goes back to its size.
            WindowButton::Maximize => Icon::Square,
            WindowButton::Close => Icon::Close,
        };
        let small = button == WindowButton::Maximize && maximized;
        div()
            .id(button.id())
            .flex_none()
            .size(px(24.))
            .flex()
            .items_center()
            .justify_center()
            .rounded_full()
            .bg(color(theme::HOVER))
            .hover(|it| it.bg(color(theme::BORDER)))
            // The bar doesn't move the window from here.
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(move |_, window, cx| match button {
                WindowButton::Minimize => window.minimize_window(),
                WindowButton::Maximize => window.zoom_window(),
                WindowButton::Close => close(window, cx),
            })
            .child(icon(glyph, if small { 10. } else { 14. }).text_color(color(theme::TEXT)))
    }

    /// Strips to take the window by, where it isn't against the side of the screen. The corners
    /// last: they go over the sides.
    fn edges(tiling: Tiling) -> Vec<AnyElement> {
        use ResizeEdge::*;

        let (top, bottom) = (!tiling.top, !tiling.bottom);
        let (left, right) = (!tiling.left, !tiling.right);
        let strips = [
            (top, Top, CursorStyle::ResizeUpDown),
            (bottom, Bottom, CursorStyle::ResizeUpDown),
            (left, Left, CursorStyle::ResizeLeftRight),
            (right, Right, CursorStyle::ResizeLeftRight),
            (top && left, TopLeft, CursorStyle::ResizeUpLeftDownRight),
            (top && right, TopRight, CursorStyle::ResizeUpRightDownLeft),
            (
                bottom && left,
                BottomLeft,
                CursorStyle::ResizeUpRightDownLeft,
            ),
            (
                bottom && right,
                BottomRight,
                CursorStyle::ResizeUpLeftDownRight,
            ),
        ];
        let strips = strips.into_iter().filter(|(there, ..)| *there);
        let strips = strips.map(|(_, edge, cursor)| {
            let strip = div().absolute().cursor(cursor);
            let corner = EDGE * 1.6;
            let strip = match edge {
                Top => strip.top_0().left_0().right_0().h(EDGE),
                Bottom => strip.bottom_0().left_0().right_0().h(EDGE),
                Left => strip.left_0().top_0().bottom_0().w(EDGE),
                Right => strip.right_0().top_0().bottom_0().w(EDGE),
                TopLeft => strip.top_0().left_0().size(corner),
                TopRight => strip.top_0().right_0().size(corner),
                BottomLeft => strip.bottom_0().left_0().size(corner),
                BottomRight => strip.bottom_0().right_0().size(corner),
            };
            strip
                .occlude()
                .on_mouse_down(MouseButton::Left, move |_, window, _| {
                    window.start_window_resize(edge)
                })
                .into_any_element()
        });
        strips.collect()
    }
}
