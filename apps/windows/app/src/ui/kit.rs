//! What the apps are made of: buttons, fields, lists to choose from, dates, people and
//! pop-ups. One look for all of them, the web's.

use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    Anchor, AnyElement, App, AppContext as _, Bounds, BoxShadow, ClickEvent, Context,
    DispatchPhase, Div, DragMoveEvent, ElementId, Empty, Entity, EventEmitter, FontWeight, Global,
    InteractiveElement as _, IntoElement, KeyDownEvent, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, ParentElement as _, Pixels, Point, Render, ScrollHandle, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, anchored, canvas, deferred,
    div, point, px, relative,
};
use gpui_base::Scrollbar;
use gpui_base::input::{Input, InputEvent, InputState, TextareaState};
use slack_core::api::normalize_for_search;
use slack_core::dates;
use slack_core::store::Person;
use time::Date;

use super::frame;
use super::modal::{self, Modal};
use super::{Cover, avatar, tip};
use crate::assets::{Icon, icon};
use crate::chat::Chat;
use crate::theme::{self, Token, color, tint};

pub use super::modal::{grey, muted};

// --- Text --------------------------------------------------------------------------------

/// Small and grey.
pub fn small(text: impl Into<SharedString>) -> Div {
    muted(text).text_size(px(12.)).line_height(px(17.))
}

pub fn strong(text: impl Into<SharedString>) -> Div {
    div().font_weight(FontWeight::SEMIBOLD).child(text.into())
}

/// The title of a part of a page.
pub fn title(text: impl Into<SharedString>) -> Div {
    strong(text).text_size(px(15.))
}

/// A coloured word: a state, a priority.
pub fn chip(text: impl Into<SharedString>, tone: Token) -> Div {
    div()
        .flex_none()
        .px(px(7.))
        .h(px(20.))
        .flex()
        .items_center()
        .rounded_full()
        .text_size(px(11.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(color(tone))
        .bg(tint(tone, 0.14))
        .child(text.into())
}

// --- Buttons -----------------------------------------------------------------------------

/// Tab gets to it and Enter presses it. A click also takes the keyboard to it, so that the
/// field that had it knows it was left.
pub fn reachable(element: Stateful<Div>) -> Stateful<Div> {
    element.tab_index(0).focus_visible(|s| {
        s.shadow(vec![BoxShadow {
            color: color(theme::ACCENT).into(),
            offset: point(px(0.), px(0.)),
            blur_radius: px(0.),
            spread_radius: px(2.),
            inset: true,
        }])
    })
}

fn pressable(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Stateful<Div> {
    reachable(div().id(id))
        .flex_none()
        .px_3()
        .h(px(32.))
        .flex()
        .items_center()
        .gap(px(6.))
        .rounded_md()
        .cursor_pointer()
        .font_weight(FontWeight::SEMIBOLD)
        .child(label.into())
}

/// The main one of a page or a pop-up.
pub fn primary(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Stateful<Div> {
    pressable(id, label)
        .bg(color(theme::PRIMARY))
        .text_color(color(theme::ON_ACCENT))
}

/// With an edge and no fill. It has a hover: don't give it another.
pub fn quiet(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Stateful<Div> {
    pressable(id, label)
        .border_1()
        .border_color(color(theme::BORDER))
        .hover(|s| s.bg(color(theme::HOVER)))
}

/// For what can't be undone.
pub fn danger(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Stateful<Div> {
    pressable(id, label)
        .bg(color(theme::DANGER))
        .text_color(color(theme::ON_COLOR))
}

/// Text that does something.
pub fn link(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Stateful<Div> {
    reachable(div().id(id))
        .flex_none()
        .cursor_pointer()
        .text_color(color(theme::ACCENT))
        .child(label.into())
}

/// Only an icon, with what it does as its tooltip. It has a hover: don't give it another.
pub fn tool(id: impl Into<ElementId>, glyph: Icon, says: impl Into<SharedString>) -> Stateful<Div> {
    reachable(div().id(id))
        .flex_none()
        .size(px(30.))
        .flex()
        .items_center()
        .justify_center()
        .rounded_md()
        .cursor_pointer()
        .hover(|s| s.bg(color(theme::HOVER)))
        .tooltip(tip(says.into()))
        .child(icon(glyph, 16.))
}

/// Greyed while it can't be used, or is being done. The caller still ignores its clicks.
pub fn off_if<E: gpui::Styled>(off: bool, element: E) -> E {
    element.opacity(if off { 0.5 } else { 1. })
}

/// One of a menu's.
pub fn entry(
    id: impl Into<ElementId>,
    glyph: Icon,
    label: impl Into<SharedString>,
) -> Stateful<Div> {
    div()
        .id(id)
        .h(px(32.))
        .px_2()
        .flex()
        .items_center()
        .gap_2()
        .rounded_md()
        .cursor_pointer()
        .hover(|s| s.bg(color(theme::HOVER)))
        .child(icon(glyph, 15.))
        .child(label.into())
}

/// Some of which one is chosen, side by side. `pick` is given its place.
pub fn tabs(
    id: &'static str,
    names: &[SharedString],
    current: usize,
    pick: impl Fn(usize, &mut Window, &mut App) + 'static,
) -> Div {
    let pick = Rc::new(pick);
    let tab = |(ix, name): (usize, &SharedString)| {
        let pick = pick.clone();
        let tab = reachable(div().id((id, ix)))
            .flex_none()
            .px_3()
            .h(px(30.))
            .flex()
            .items_center()
            .rounded_md()
            .cursor_pointer()
            .child(name.clone())
            .on_click(move |_, window, cx| pick(ix, window, cx));
        match ix == current {
            true => tab
                .font_weight(FontWeight::SEMIBOLD)
                .bg(tint(theme::PRIMARY, 0.2)),
            false => tab
                .text_color(color(theme::MUTED))
                .hover(|s| s.bg(color(theme::HOVER))),
        }
    };
    div()
        .flex()
        .flex_wrap()
        .gap_1()
        .children(names.iter().enumerate().map(tab))
}

/// On or off, with its name beside it.
pub fn check(id: impl Into<ElementId>, on: bool, label: impl Into<SharedString>) -> Stateful<Div> {
    let mark = div()
        .flex_none()
        .size(px(18.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(4.))
        .border_1();
    let mark = match on {
        true => mark
            .bg(color(theme::PRIMARY))
            .border_color(color(theme::PRIMARY))
            .child(icon(Icon::Check, 13.).text_color(color(theme::ON_ACCENT))),
        false => mark.border_color(color(theme::MUTED)),
    };
    reachable(div().id(id))
        .flex()
        .items_center()
        .gap_2()
        .cursor_pointer()
        .child(mark)
        .child(label.into())
}

// --- Boxes -------------------------------------------------------------------------------

/// An app's: its bar above and the rest under it.
pub fn page(header: Div, body: impl IntoElement) -> Div {
    div()
        .size_full()
        .flex()
        .flex_col()
        .bg(color(theme::BACKGROUND))
        .child(header)
        .child(div().flex_1().min_h_0().child(body))
}

/// The bar of an app. What is added goes at its right.
pub fn header(glyph: Icon, name: impl Into<SharedString>) -> Div {
    div()
        .flex_none()
        .h(px(56.))
        .px_4()
        .flex()
        .items_center()
        .gap_2()
        .border_b_1()
        .border_color(color(theme::BORDER))
        .child(icon(glyph, 18.).text_color(color(theme::ACCENT)))
        .child(
            strong(name)
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(px(16.)),
        )
}

/// A body that scrolls, with its bar. Its parent has a height.
pub fn scrolls(id: impl Into<ElementId>, scroll: &ScrollHandle, content: impl IntoElement) -> Div {
    div()
        .relative()
        .size_full()
        .child(
            div()
                .id(id)
                .size_full()
                .overflow_y_scroll()
                .track_scroll(scroll)
                .child(content),
        )
        .child(Scrollbar::vertical(scroll))
}

pub fn card() -> Div {
    div()
        .rounded_lg()
        .border_1()
        .border_color(color(theme::BORDER))
        .bg(color(theme::RAISED))
}

/// What a text field goes in.
pub fn boxed() -> Div {
    div()
        .px_3()
        .py(px(7.))
        .rounded_md()
        .border_1()
        .border_color(color(theme::BORDER))
        .bg(color(theme::BACKGROUND))
}

/// A field with its name above.
pub fn field(label: impl Into<SharedString>, input: impl IntoElement) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(5.))
        .child(
            div()
                .text_size(px(12.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(color(theme::MUTED))
                .child(label.into()),
        )
        .child(input)
}

/// Something to say in a box: an error in red, or that it went well.
pub fn told(text: impl Into<SharedString>, good: bool) -> Div {
    let tone = if good { theme::ONLINE } else { theme::DANGER };
    div()
        .px_3()
        .py_2()
        .rounded_lg()
        .border_1()
        .border_color(tint(tone, 0.4))
        .bg(tint(tone, 0.1))
        .child(text.into())
}

/// In the middle of a page with nothing in it, or not yet.
pub fn empty(glyph: Icon, says: impl Into<SharedString>, more: impl Into<SharedString>) -> Div {
    div()
        .size_full()
        .p_6()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap_2()
        .child(icon(glyph, 30.))
        .child(title(says))
        .child(muted(more).max_w(px(420.)).text_center())
}

pub fn loading() -> Div {
    div()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .child(muted("Loading…"))
}

/// How much of something, from 0 to 1.
pub fn progress(part: f32, tone: Token) -> Div {
    div()
        .w_full()
        .h(px(6.))
        .rounded_full()
        .overflow_hidden()
        .bg(color(theme::BORDER))
        .child(
            div()
                .h_full()
                .w(relative(part.clamp(0., 1.)))
                .rounded_full()
                .bg(color(tone)),
        )
}

/// While something is held, the pointer counts wherever it is: `moved` is told where, and
/// whether it was let go. Drawn only meanwhile.
pub fn follow_pointer(
    moved: impl Fn(Point<Pixels>, bool, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let moved = Rc::new(moved);
    canvas(
        |_, _, _| {},
        move |_, (), window, _| {
            let moves = moved.clone();
            window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                if phase == DispatchPhase::Capture {
                    moves(event.position, false, window, cx);
                }
            });
            window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
                if phase == DispatchPhase::Capture {
                    moved(event.position, true, window, cx);
                }
            });
        },
    )
    .absolute()
    .size(px(0.))
}

/// The slider that is being dragged.
struct Sliding(ElementId);

/// The same as [`slider`], but it follows the pointer: `change` is told all the way.
pub fn live_slider(
    id: impl Into<ElementId>,
    part: f32,
    change: impl Fn(f32, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let id = id.into();
    let change = Rc::new(change);
    let moves = change.clone();
    let mine = id.clone();
    slider(id.clone(), part, true, move |part, window, cx| {
        change(part, window, cx)
    })
    .on_drag(Sliding(id), |_, _, _, cx| cx.new(|_| Empty))
    .on_drag_move(move |event: &DragMoveEvent<Sliding>, window, cx| {
        // Of all of them, only the one that is held.
        if event.drag(cx).0 != mine {
            return;
        }
        let from = f32::from(event.event.position.x - event.bounds.left());
        let wide = f32::from(event.bounds.size.width).max(1.);
        moves((from / wide).clamp(0., 1.), window, cx);
    })
}

/// Something between nothing and all, chosen with the pointer: `change` is given how much, from
/// 0 to 1, where it is let go. `on`: it can be changed.
pub fn slider(
    id: impl Into<ElementId>,
    part: f32,
    on: bool,
    change: impl Fn(f32, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let bounds = Rc::new(Cell::new(Bounds::<Pixels>::default()));
    let measured = bounds.clone();
    let part = part.clamp(0., 1.);
    let knob = div()
        .absolute()
        .left(relative(part))
        .ml(px(-6.))
        .size(px(12.))
        .rounded_full()
        .bg(color(theme::PRIMARY));
    let line = div()
        .id(id)
        .relative()
        .flex_1()
        .h(px(18.))
        .flex()
        .items_center()
        .child(
            canvas(move |at, _, _| measured.set(at), |_, _, _, _| {})
                .absolute()
                .size_full(),
        )
        .child(progress(part, theme::PRIMARY).h(px(4.)))
        .children(on.then_some(knob));
    match on {
        false => line.opacity(0.6),
        true => line.cursor_pointer().on_click(move |event, window, cx| {
            let at = bounds.get();
            let from = f32::from(event.position().x - at.left());
            change(
                (from / f32::from(at.size.width).max(1.)).clamp(0., 1.),
                window,
                cx,
            )
        }),
    }
}

// --- What opens over the rest ------------------------------------------------------------

/// Over the whole window, whoever draws it: for pop-ups (`dialog`, or a sheet's view).
pub fn over(content: impl IntoElement, window: &Window) -> AnyElement {
    let page = frame::page(window);
    deferred(
        anchored().position(page.origin).child(
            div()
                .w(page.size.width)
                .h(page.size.height)
                .occlude()
                .child(content)
                .child(Cover::as_drawn()),
        ),
    )
    .with_priority(3)
    .into_any_element()
}

/// A pop-up: `buttons` from left to right, the main one last. Goes inside [`over`].
pub fn dialog(
    name: impl Into<String>,
    width: f32,
    scroll: &ScrollHandle,
    body: impl IntoElement,
    buttons: Vec<AnyElement>,
    close: impl Fn(&mut Window, &mut App) + Clone + 'static,
) -> Stateful<Div> {
    modal::render(
        Modal {
            title: name.into(),
            width,
            scroll: scroll.clone(),
            tabs: None,
            body: body.into_any_element(),
            height: None,
            buttons,
        },
        close,
    )
}

/// Asks before something that can't be undone. Goes inside [`over`].
pub fn confirm(
    name: impl Into<String>,
    text: impl Into<SharedString>,
    yes: impl Into<SharedString>,
    does: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    close: impl Fn(&mut Window, &mut App) + Clone + 'static,
) -> Stateful<Div> {
    let no = close.clone();
    let buttons = vec![
        quiet("confirm-no", "Cancel")
            .on_click(move |_, window, cx| no(window, cx))
            .into_any_element(),
        danger("confirm-yes", yes).on_click(does).into_any_element(),
    ];
    let text = div().child(text.into());
    dialog(name, 440., &ScrollHandle::new(), text, buttons, close)
}

/// A menu beside what opened it. `out`: a click elsewhere.
pub fn menu(
    at: Point<Pixels>,
    content: impl IntoElement,
    out: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    deferred(
        anchored()
            .position(at)
            .anchor(Anchor::TopLeft)
            .snap_to_window_with_margin(px(8.))
            .child(
                div()
                    .occlude()
                    .on_mouse_down_out(out)
                    .min_w(px(180.))
                    .p_1()
                    .rounded_lg()
                    .border_1()
                    .border_color(color(theme::BORDER))
                    .bg(color(theme::RAISED))
                    .shadow_lg()
                    .child(content)
                    .child(Cover::as_drawn()),
            ),
    )
    // Over a pop-up too: some are opened from one.
    .with_priority(4)
    .into_any_element()
}

// --- Writing -----------------------------------------------------------------------------

/// The state of a field of one line. Drawn with `boxed().child(Input::new(&it))`.
pub fn input<V: 'static>(
    placeholder: &'static str,
    value: &str,
    window: &mut Window,
    cx: &mut Context<V>,
) -> Entity<InputState> {
    let value = value.to_owned();
    cx.new(|cx| {
        let mut input = InputState::new(window, cx).placeholder(placeholder);
        input.set_value(value, window, cx);
        input
    })
}

/// The state of a field of several lines, as tall as its text between `rows`. Drawn with
/// `boxed().child(Textarea::new(&it))`.
pub fn area<V: 'static>(
    placeholder: &'static str,
    value: &str,
    rows: (usize, usize),
    window: &mut Window,
    cx: &mut Context<V>,
) -> Entity<TextareaState> {
    let value = value.to_owned();
    cx.new(|cx| {
        let mut input = TextareaState::new(window, cx).auto_grow(rows.0, rows.1);
        input.set_placeholder(placeholder, window, cx);
        input.set_value(value, window, cx);
        input
    })
}

/// A field to look for something, with its icon.
pub fn search(input: &Entity<InputState>) -> Div {
    boxed()
        .flex()
        .items_center()
        .gap_2()
        .child(icon(Icon::Search, 14.))
        .child(div().flex_1().min_w_0().child(Input::new(input)))
}

// --- Choosing one ------------------------------------------------------------------------

/// Where something that opens a list is, and whether the click outside that has just closed
/// it was on it.
#[derive(Clone, Default)]
struct Opener {
    at: Rc<Cell<Bounds<Pixels>>>,
    closed: Rc<Cell<Option<Instant>>>,
}

impl Opener {
    fn measure(&self) -> impl IntoElement + use<> {
        let at = self.at.clone();
        canvas(move |bounds, _, _| at.set(bounds), |_, _, _, _| {})
            .absolute()
            .size_full()
    }

    fn closed_now(&self) {
        self.closed.set(Some(Instant::now()));
    }

    /// Whether a click on it opens the list.
    fn opens(&self) -> bool {
        let closed = self.closed.take();
        !closed.is_some_and(|at| at.elapsed() < Duration::from_millis(300))
    }

    fn below(&self) -> Point<Pixels> {
        self.at.get().bottom_left() + point(px(0.), px(4.))
    }
}

/// What closes the list, or the month, that is open. Escape closes it before anything under it.
#[derive(Default)]
struct OpenList(Option<Rc<dyn Fn(&mut App) -> bool>>);

impl Global for OpenList {}

fn opened_list(cx: &mut App, close: impl Fn(&mut App) -> bool + 'static) {
    cx.set_global(OpenList(Some(Rc::new(close))));
}

/// False: none was open.
pub fn close_list(cx: &mut App) -> bool {
    let close = cx.default_global::<OpenList>().0.take();
    close.is_some_and(|close| close(cx))
}

pub struct Picked(pub String);

/// A list to choose one thing from. It is a view: keep the entity, draw it as a child, and
/// subscribe to [`Picked`], which brings the value.
pub struct Select {
    /// What it is worth and what is read.
    options: Vec<(String, SharedString)>,
    value: String,
    open: bool,
    /// The one the arrows are on.
    at: usize,
    opener: Opener,
    scroll: ScrollHandle,
}

impl EventEmitter<Picked> for Select {}

impl Select {
    pub fn new(options: Vec<(String, SharedString)>, value: impl Into<String>) -> Self {
        Self {
            options,
            value: value.into(),
            open: false,
            at: 0,
            opener: Opener::default(),
            scroll: ScrollHandle::new(),
        }
    }

    pub fn value(&self) -> &str {
        &self.value
    }

    /// Without saying so to who listens.
    pub fn set(&mut self, value: impl Into<String>, cx: &mut Context<Self>) {
        self.value = value.into();
        cx.notify();
    }

    pub fn set_options(&mut self, options: Vec<(String, SharedString)>, cx: &mut Context<Self>) {
        self.options = options;
        cx.notify();
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        self.open = false;
        cx.notify();
    }

    fn show(&mut self, cx: &mut Context<Self>) {
        self.open = true;
        let now = self.options.iter().position(|(id, _)| *id == self.value);
        self.at = now.unwrap_or(0);
        self.scroll.scroll_to_item(self.at);
        let view = cx.weak_entity();
        opened_list(cx, move |cx| {
            view.update(cx, |this, cx| {
                let open = this.open;
                this.close(cx);
                open
            })
            .unwrap_or(false)
        });
        cx.notify();
    }

    fn choose(&mut self, value: String, cx: &mut Context<Self>) {
        self.value.clone_from(&value);
        self.close(cx);
        cx.emit(Picked(value));
    }

    /// The arrows go through the list, Enter chooses, and a letter goes to the next one that
    /// begins with it.
    fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = &event.keystroke;
        if key.modifiers.modified() || self.options.is_empty() {
            return;
        }
        let last = self.options.len() - 1;
        let to = match key.key.as_str() {
            "down" | "up" if !self.open => return self.show(cx),
            "down" => (self.at + 1).min(last),
            "up" => self.at.saturating_sub(1),
            "home" => 0,
            "end" => last,
            "enter" if self.open => {
                // Letting go of the key is a click too: it would open it again.
                self.opener.closed_now();
                window.prevent_default();
                cx.stop_propagation();
                let chosen = self.options.get(self.at).map(|(value, _)| value.clone());
                return self.choose(chosen.unwrap_or_default(), cx);
            }
            letter if self.open && letter.chars().count() == 1 => {
                let begins = |ix: &usize| {
                    let label = normalize_for_search(&self.options[*ix].1);
                    label.starts_with(&normalize_for_search(letter))
                };
                let found = (self.at + 1..=last).chain(0..=self.at).find(begins);
                let Some(found) = found else { return };
                found
            }
            _ => return,
        };
        if self.open {
            self.at = to;
            self.scroll.scroll_to_item(to);
            cx.stop_propagation();
            cx.notify();
        }
    }

    fn list(&self, cx: &Context<Self>) -> AnyElement {
        let rows = self.options.iter().enumerate().map(|(ix, (value, label))| {
            let current = *value == self.value;
            let value = value.clone();
            let row = div()
                .id(("option", ix))
                .px_2()
                .min_h(px(30.))
                .flex()
                .items_center()
                .gap_2()
                .rounded_md()
                .cursor_pointer()
                .hover(|s| s.bg(color(theme::HOVER)))
                .child(div().flex_1().min_w_0().truncate().child(label.clone()))
                .children(current.then(|| icon(Icon::Check, 14.).text_color(color(theme::ACCENT))))
                .on_click(cx.listener(move |this, _, _, cx| this.choose(value.clone(), cx)));
            match ix == self.at {
                true => row.bg(tint(theme::PRIMARY, 0.15)),
                false => row,
            }
        });
        let content = div()
            .id("options")
            .w((self.opener.at.get().size.width - px(10.)).max(px(150.)))
            .max_h(px(280.))
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .children(rows);
        let out = cx.listener(|this, _: &MouseDownEvent, _, cx| {
            this.opener.closed_now();
            this.close(cx);
        });
        menu(self.opener.below(), content, out)
    }
}

impl Render for Select {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let shown = self.options.iter().find(|(value, _)| *value == self.value);
        let shown = shown.map_or_else(|| "—".into(), |(_, label)| label.clone());
        let edge = if self.open {
            theme::ACCENT
        } else {
            theme::BORDER
        };
        reachable(div().id("select"))
            .on_key_down(cx.listener(Self::on_key))
            .relative()
            .w_full()
            .h(px(34.))
            .px_3()
            .flex()
            .items_center()
            .gap_2()
            .rounded_md()
            .border_1()
            .border_color(color(edge))
            .bg(color(theme::BACKGROUND))
            .cursor_pointer()
            .child(self.opener.measure())
            .child(div().flex_1().min_w_0().truncate().child(shown))
            .child(icon(Icon::ChevronDown, 14.))
            .on_click(cx.listener(|this, _, _, cx| {
                if this.opener.opens() {
                    this.show(cx);
                }
            }))
            .children(self.open.then(|| self.list(cx)))
    }
}

// --- A date ------------------------------------------------------------------------------

pub struct DatePicked(pub Option<Date>);

/// A date, or none yet, with its month to choose it from, and a field to write it. A view, like
/// [`Select`].
pub struct DateField {
    value: Option<Date>,
    /// The first and the last that can be chosen.
    limits: (Option<Date>, Option<Date>),
    /// While it is open.
    written: Option<(Entity<InputState>, Subscription)>,
    /// The month on screen: its first day.
    month: Date,
    /// It may be left without a date.
    clears: bool,
    open: bool,
    opener: Opener,
}

impl EventEmitter<DatePicked> for DateField {}

impl DateField {
    pub fn new(value: Option<Date>, clears: bool) -> Self {
        Self {
            value,
            limits: (None, None),
            written: None,
            month: first_of(value.unwrap_or_else(today)),
            clears,
            open: false,
            opener: Opener::default(),
        }
    }

    /// Only from `first` to `last`, if they are given.
    pub fn between(mut self, first: Option<Date>, last: Option<Date>) -> Self {
        self.limits = (first, last);
        self
    }

    pub fn limit(&mut self, first: Option<Date>, last: Option<Date>, cx: &mut Context<Self>) {
        self.limits = (first, last);
        cx.notify();
    }

    fn fits(&self, date: Date) -> bool {
        let (first, last) = self.limits;
        first.is_none_or(|first| date >= first) && last.is_none_or(|last| date <= last)
    }

    pub fn value(&self) -> Option<Date> {
        self.value
    }

    fn show(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open = true;
        self.month = first_of(self.value.unwrap_or_else(today));
        let input = input("28/12/2026", "", window, cx);
        input.update(cx, |input, cx| input.focus(window, cx));
        let typing = cx.subscribe(&input, |this, input, event, cx| {
            let date = read_date(&input.read(cx).value(), today());
            match event {
                InputEvent::Change => {
                    if let Some(date) = date {
                        this.month = first_of(date);
                    }
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => {
                    if let Some(date) = date.filter(|date| this.fits(*date)) {
                        this.pick(Some(date), cx);
                    }
                }
                _ => {}
            }
        });
        self.written = Some((input, typing));
        let view = cx.weak_entity();
        opened_list(cx, move |cx| {
            view.update(cx, |this, cx| {
                let open = this.open;
                this.close(cx);
                open
            })
            .unwrap_or(false)
        });
        cx.notify();
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        self.open = false;
        self.written = None;
        cx.notify();
    }

    /// Without saying so to who listens.
    pub fn set(&mut self, value: Option<Date>, cx: &mut Context<Self>) {
        self.value = value;
        self.month = first_of(value.unwrap_or_else(today));
        cx.notify();
    }

    fn pick(&mut self, value: Option<Date>, cx: &mut Context<Self>) {
        self.close(cx);
        self.set(value, cx);
        cx.emit(DatePicked(value));
    }

    fn turn(&mut self, months: i32, cx: &mut Context<Self>) {
        self.month = month_after(self.month, months);
        cx.notify();
    }

    fn calendar(&self, cx: &Context<Self>) -> AnyElement {
        let today = today();
        let written = self.written.as_ref().map(|(input, _)| input);
        let typed = written.and_then(|input| read_date(&input.read(cx).value(), today));
        let day = |date: Date| {
            if !self.fits(date) {
                return div()
                    .id(("day", date.to_julian_day() as usize))
                    .size(px(32.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(tint(theme::MUTED, 0.3))
                    .child(date.day().to_string());
            }
            let day = div()
                .id(("day", date.to_julian_day() as usize))
                .size(px(32.))
                .flex()
                .items_center()
                .justify_center()
                .rounded_md()
                .cursor_pointer()
                .child(date.day().to_string())
                .on_click(cx.listener(move |this, _, _, cx| this.pick(Some(date), cx)));
            match () {
                () if Some(date) == self.value => day
                    .bg(color(theme::PRIMARY))
                    .text_color(color(theme::ON_ACCENT)),
                () if Some(date) == typed => day.bg(tint(theme::PRIMARY, 0.3)),
                () if date.month() != self.month.month() => day
                    .text_color(tint(theme::MUTED, 0.6))
                    .hover(|s| s.bg(color(theme::HOVER))),
                () if date == today => day
                    .text_color(color(theme::ACCENT))
                    .font_weight(FontWeight::SEMIBOLD)
                    .hover(|s| s.bg(color(theme::HOVER))),
                () => day.hover(|s| s.bg(color(theme::HOVER))),
            }
        };
        let weeks = weeks_of(self.month).map(|week| div().flex().children(week.map(day)));
        let names = ["M", "T", "W", "T", "F", "S", "S"];
        let content = div()
            .p_1()
            .children(written.map(|input| boxed().mb_1().py(px(4.)).child(Input::new(input))))
            .child(
                div()
                    .flex()
                    .items_center()
                    .child(
                        link("year-before", "«")
                            .px_2()
                            .tooltip(tip("Previous year".into()))
                            .on_click(cx.listener(|this, _, _, cx| this.turn(-12, cx))),
                    )
                    .child(
                        tool("before", Icon::ChevronLeft, "Previous month")
                            .on_click(cx.listener(|this, _, _, cx| this.turn(-1, cx))),
                    )
                    .child(
                        strong(format!("{} {}", self.month.month(), self.month.year()))
                            .flex_1()
                            .text_center(),
                    )
                    .child(
                        tool("after", Icon::ChevronRight, "Next month")
                            .on_click(cx.listener(|this, _, _, cx| this.turn(1, cx))),
                    )
                    .child(
                        link("year-after", "»")
                            .px_2()
                            .tooltip(tip("Next year".into()))
                            .on_click(cx.listener(|this, _, _, cx| this.turn(12, cx))),
                    ),
            )
            .child(
                div()
                    .flex()
                    .children(names.map(|name| small(name).w(px(32.)).text_center())),
            )
            .children(weeks)
            .child(
                div()
                    .pt_1()
                    .px_2()
                    .flex()
                    .justify_between()
                    .children(self.fits(today).then(|| {
                        link("today", "Today")
                            .on_click(cx.listener(move |this, _, _, cx| this.pick(Some(today), cx)))
                    }))
                    .children(self.clears.then(|| {
                        link("no-date", "Clear")
                            .on_click(cx.listener(|this, _, _, cx| this.pick(None, cx)))
                    })),
            );
        let out = cx.listener(|this, _: &MouseDownEvent, _, cx| {
            this.opener.closed_now();
            this.close(cx);
        });
        menu(self.opener.below(), content, out)
    }
}

impl Render for DateField {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let shown = match self.value {
            Some(date) => div().child(date_label(date)),
            None => muted("No date"),
        };
        let edge = if self.open {
            theme::ACCENT
        } else {
            theme::BORDER
        };
        reachable(div().id("date"))
            .relative()
            .w_full()
            .h(px(34.))
            .px_3()
            .flex()
            .items_center()
            .gap_2()
            .rounded_md()
            .border_1()
            .border_color(color(edge))
            .bg(color(theme::BACKGROUND))
            .cursor_pointer()
            .child(self.opener.measure())
            .child(shown.flex_1().min_w_0().truncate())
            .child(icon(Icon::Calendar, 14.))
            .on_click(cx.listener(|this, _, window, cx| {
                if this.opener.opens() {
                    this.show(window, cx);
                }
            }))
            .children(self.open.then(|| self.calendar(cx)))
    }
}

/// A date as it is written: `28/12/2026`, `28/12` (of the year of `near`) or `2026-12-28`. The day
/// goes first, unless only the other order makes a date.
fn read_date(text: &str, near: Date) -> Option<Date> {
    let parts: Vec<&str> = text
        .split(|c: char| !c.is_ascii_digit())
        .filter(|part| !part.is_empty())
        .collect();
    let number = |part: &str| part.parse::<i32>().ok();
    let (year, month, day) = match parts.as_slice() {
        [year, month, day] if year.len() == 4 => (number(year)?, number(month)?, number(day)?),
        [day, month, year] if matches!(year.len(), 2 | 4) => {
            let year = number(year)?;
            let year = if year < 100 { 2000 + year } else { year };
            (year, number(month)?, number(day)?)
        }
        [day, month] => (near.year(), number(month)?, number(day)?),
        _ => return None,
    };
    let (month, day) = match month > 12 && day <= 12 {
        true => (day, month),
        false => (month, day),
    };
    let month = time::Month::try_from(u8::try_from(month).ok()?).ok()?;
    Date::from_calendar_date(year, month, u8::try_from(day).ok()?).ok()
}

/// Today in the company.
pub fn today() -> Date {
    dates::company_date(dates::now_ms())
}

/// `Mon, Dec 28, 2026`
pub fn date_label(date: Date) -> String {
    let weekday: String = date.weekday().to_string().chars().take(3).collect();
    let month = dates::short_month(date.month());
    format!("{weekday}, {month} {}, {}", date.day(), date.year())
}

pub fn first_of(date: Date) -> Date {
    date.replace_day(1).unwrap_or(date)
}

/// The first day of the month this many after (or before) `date`'s.
pub fn month_after(date: Date, months: i32) -> Date {
    let count = date.year() * 12 + i32::from(u8::from(date.month())) - 1 + months;
    let month = u8::try_from(count.rem_euclid(12) + 1).unwrap_or(1);
    let month = time::Month::try_from(month).unwrap_or(date.month());
    Date::from_calendar_date(count.div_euclid(12), month, 1).unwrap_or(date)
}

/// The six weeks a month is drawn in, from Monday to Sunday.
pub fn weeks_of(month: Date) -> [[Date; 7]; 6] {
    let first = first_of(month);
    let start = dates::add_days(first, -i64::from(first.weekday().number_days_from_monday()));
    std::array::from_fn(|week| {
        std::array::from_fn(|day| dates::add_days(start, (week * 7 + day) as i64))
    })
}

// --- People ------------------------------------------------------------------------------

pub struct PeopleChanged;

/// People to choose, with a field to find them. A view, like [`Select`]; it says
/// [`PeopleChanged`] each time.
pub struct PeoplePicker {
    chat: Entity<Chat>,
    chosen: Vec<String>,
    /// Who isn't offered: usually whoever is already in.
    without: Vec<String>,
    /// Only one at a time.
    one: bool,
    query: Entity<InputState>,
    scroll: ScrollHandle,
    _typing: Subscription,
}

impl EventEmitter<PeopleChanged> for PeoplePicker {}

impl PeoplePicker {
    pub fn new(
        chat: Entity<Chat>,
        chosen: Vec<String>,
        without: Vec<String>,
        one: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let query = input("Find someone", "", window, cx);
        let _typing = cx.subscribe(&query, |_, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        });
        Self {
            chat,
            chosen,
            without,
            one,
            query,
            scroll: ScrollHandle::new(),
            _typing,
        }
    }

    pub fn chosen(&self) -> &[String] {
        &self.chosen
    }

    fn toggle(&mut self, user_id: &str, cx: &mut Context<Self>) {
        match self.chosen.iter().position(|id| id == user_id) {
            Some(at) => drop(self.chosen.remove(at)),
            None => {
                if self.one {
                    self.chosen.clear();
                }
                self.chosen.push(user_id.to_owned());
            }
        }
        cx.emit(PeopleChanged);
        cx.notify();
    }
}

impl Render for PeoplePicker {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let store = &self.chat.read(cx).store;
        let me = store.me().user_id.clone();
        let asked = normalize_for_search(self.query.read(cx).value().trim());
        let mut people = store.people();
        // Oneself too, if the caller doesn't leave them out.
        if !people.iter().any(|person| person.user_id == me) {
            people.insert(
                0,
                Person {
                    name: store.name_of(&me),
                    user_id: me.clone(),
                    ..Person::default()
                },
            );
        }
        people.retain(|person| {
            let says = format!("{} {}", person.name, person.email);
            !self.without.contains(&person.user_id)
                && (asked.is_empty() || normalize_for_search(&says).contains(&asked))
        });
        let none = people.is_empty();
        let rows = people.into_iter().enumerate().map(|(ix, person)| {
            let on = self.chosen.contains(&person.user_id);
            let mine = person.user_id == me;
            let name = match mine {
                true => format!("{} (you)", person.name),
                false => person.name.clone(),
            };
            div()
                .id(("who", ix))
                .px_2()
                .h(px(36.))
                .flex()
                .items_center()
                .gap_2()
                .rounded_md()
                .cursor_pointer()
                .hover(|s| s.bg(color(theme::HOVER)))
                .child(avatar(&person.name, mine, 24.))
                .child(
                    div()
                        .flex_none()
                        .max_w(relative(0.6))
                        .truncate()
                        .child(name),
                )
                .child(small(person.email.clone()).flex_1().min_w_0().truncate())
                .children(on.then(|| icon(Icon::Check, 15.).text_color(color(theme::ACCENT))))
                .on_click(cx.listener(move |this, _, _, cx| this.toggle(&person.user_id, cx)))
        });
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(search(&self.query))
            .child(
                div()
                    .id("people")
                    .max_h(px(220.))
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .children(rows)
                    .children(none.then(|| small("Nobody else.").px_2().py_1())),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_date_is_read_as_it_is_written_here() {
        let near = dates::parse("2026-12-28").unwrap();
        let read = |text: &str| read_date(text, near).map(dates::iso);
        for (text, date) in [
            ("5/3/2027", "2027-03-05"),
            ("05-03-27", "2027-03-05"),
            ("2027-03-05", "2027-03-05"),
            ("5/3", "2026-03-05"),
            // There is no month 28.
            ("12/28/2026", "2026-12-28"),
        ] {
            assert_eq!(read(text).as_deref(), Some(date), "{text}");
        }
        for text in ["", "5", "31/2/2027", "40/40/2027", "1/2/3", "mañana"] {
            assert_eq!(read(text), None, "{text}");
        }
    }

    #[test]
    fn a_month_is_six_weeks_from_monday() {
        let day = |text: &str| dates::parse(text).unwrap();
        let weeks = weeks_of(day("2026-12-28"));
        assert_eq!(weeks[0][0], day("2026-11-30"));
        assert_eq!(weeks[5][6], day("2027-01-10"));
        // A month that starts on Monday starts at the corner.
        assert_eq!(weeks_of(day("2026-06-15"))[0][0], day("2026-06-01"));
        assert_eq!(month_after(day("2026-12-28"), 1), day("2027-01-01"));
        assert_eq!(month_after(day("2026-01-31"), -1), day("2025-12-01"));
        assert_eq!(date_label(day("2026-12-28")), "Mon, Dec 28, 2026");
    }
}
