//! A picture over the whole window, and the others of the conversation at its sides.

use gpui::{
    App, Context, Entity, EventEmitter, FocusHandle, FontWeight, InteractiveElement as _,
    IntoElement, KeyBinding, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    ParentElement as _, Pixels, Point, Render, ScrollDelta, ScrollEvent,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, actions, div, img, px,
    rgba, size,
};
use slack_core::model::Attachment;

use super::images::{Images, Picture};
use crate::theme::{self, color};

actions!(lightbox, [Previous, Next, Close, ZoomIn, ZoomOut, Fit]);

const CONTEXT: &str = "Lightbox";
const BAR: f32 = 48.;
const MAX_ZOOM: f32 = 8.;
/// Per line of the wheel; a notch is three.
const ZOOM_STEP: f32 = 1.1;
/// Less than this is a click, not a drag.
const DRAG_FROM: f32 = 4.;
/// As large as [`Images`] keeps them, which has its own limit.
const ORIGINAL: u32 = 8192;

pub fn init(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("left", Previous, Some(CONTEXT)),
        KeyBinding::new("right", Next, Some(CONTEXT)),
        KeyBinding::new("escape", Close, Some(CONTEXT)),
        KeyBinding::new("+", ZoomIn, Some(CONTEXT)),
        KeyBinding::new("=", ZoomIn, Some(CONTEXT)),
        KeyBinding::new("-", ZoomOut, Some(CONTEXT)),
        KeyBinding::new("0", Fit, Some(CONTEXT)),
    ]);
}

pub enum LightboxEvent {
    Close,
    Save(Attachment),
}

struct Drag {
    from: Point<Pixels>,
    pan: (f32, f32),
    moved: bool,
}

/// To be drawn from the window's top left corner, over everything.
pub struct Lightbox {
    images: Entity<Images>,
    files: Vec<Attachment>,
    index: usize,
    focus: FocusHandle,
    zoom: f32,
    /// How far the picture's middle is from the middle of its room.
    pan: (f32, f32),
    /// As last drawn, in logical pixels: the room, and the picture at 1x in it.
    room: (f32, f32),
    /// Where the app begins in its window.
    corner: Point<Pixels>,
    fitted: (f32, f32),
    drag: Option<Drag>,
    _subscriptions: [Subscription; 2],
}

impl EventEmitter<LightboxEvent> for Lightbox {}

impl Lightbox {
    pub fn new(
        images: Entity<Images>,
        files: Vec<Attachment>,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let _subscriptions = [
            cx.observe(&images, |_, _, cx| cx.notify()),
            // The originals are large, and the conversation shows their thumbnails.
            cx.on_release(|this, cx| {
                let files = std::mem::take(&mut this.files);
                this.images.update(cx, |images, cx| {
                    for file in files.iter().filter(|file| file.thumb_key.is_some()) {
                        images.forget(&file.key, cx);
                    }
                });
            }),
        ];
        Self {
            images,
            index: index.min(files.len().saturating_sub(1)),
            files,
            focus,
            zoom: 1.,
            pan: (0., 0.),
            room: (1., 1.),
            corner: Point::default(),
            fitted: (0., 0.),
            drag: None,
            _subscriptions,
        }
    }

    fn go(&mut self, to: Option<usize>, cx: &mut Context<Self>) {
        if let Some(to) = to.filter(|to| *to < self.files.len()) {
            self.index = to;
            self.zoom = 1.;
            self.pan = (0., 0.);
            self.drag = None;
            cx.notify();
        }
    }

    fn previous(&mut self, cx: &mut Context<Self>) {
        self.go(self.index.checked_sub(1), cx);
    }

    fn next(&mut self, cx: &mut Context<Self>) {
        self.go(self.index.checked_add(1), cx);
    }

    /// From the middle, a few of the wheel's steps at once.
    fn zoom_by(&mut self, steps: f32, cx: &mut Context<Self>) {
        let zoom = (self.zoom * ZOOM_STEP.powf(steps)).clamp(1., MAX_ZOOM);
        let grown = zoom / self.zoom;
        self.zoom = zoom;
        self.pan_to((self.pan.0 * grown, self.pan.1 * grown));
        cx.notify();
    }

    /// Never past the picture's edge, nor off the middle when it fits.
    fn pan_to(&mut self, pan: (f32, f32)) {
        let limit = |pan: f32, side: f32, room: f32| {
            let spare = ((side * self.zoom - room) / 2.).max(0.);
            pan.clamp(-spare, spare)
        };
        self.pan = (
            limit(pan.0, self.fitted.0, self.room.0),
            limit(pan.1, self.fitted.1, self.room.1),
        );
    }

    /// Where a point of the window is, from the middle of the picture's room.
    fn from_middle(&self, at: Point<Pixels>) -> (f32, f32) {
        (
            f32::from(at.x - self.corner.x) - self.room.0 / 2.,
            f32::from(at.y - self.corner.y) - BAR - self.room.1 / 2.,
        )
    }

    /// What is under the pointer stays there.
    fn on_wheel(&mut self, event: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        let lines = match event.delta {
            ScrollDelta::Lines(lines) => lines.y,
            ScrollDelta::Pixels(pixels) => f32::from(pixels.y) / 20.,
        };
        let zoom = (self.zoom * ZOOM_STEP.powf(lines)).clamp(1., MAX_ZOOM);
        if zoom == self.zoom {
            return;
        }
        let grown = zoom / self.zoom;
        let (x, y) = self.from_middle(event.position);
        self.zoom = zoom;
        self.pan_to((x - (x - self.pan.0) * grown, y - (y - self.pan.1) * grown));
        cx.notify();
    }

    fn on_press(&mut self, event: &MouseDownEvent, _: &mut Window, _: &mut Context<Self>) {
        self.drag = Some(Drag {
            from: event.position,
            pan: self.pan,
            moved: false,
        });
    }

    fn on_move(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if !event.dragging() {
            self.drag = None;
        }
        let Some(drag) = &mut self.drag else { return };
        let x = f32::from(event.position.x - drag.from.x);
        let y = f32::from(event.position.y - drag.from.y);
        drag.moved |= x.abs().max(y.abs()) > DRAG_FROM;
        if drag.moved {
            let (pan, before) = ((drag.pan.0 + x, drag.pan.1 + y), self.pan);
            self.pan_to(pan);
            if self.pan != before {
                cx.notify();
            }
        }
    }

    fn on_let_go(&mut self, event: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(drag) = self.drag.take() else { return };
        let (x, y) = self.from_middle(event.position);
        let outside = |at: f32, side: f32| at.abs() > side * self.zoom / 2.;
        if !drag.moved
            && (outside(x - self.pan.0, self.fitted.0) || outside(y - self.pan.1, self.fitted.1))
        {
            cx.emit(LightboxEvent::Close);
        }
    }

    fn bar(&self, file: &Attachment, cx: &Context<Self>) -> impl IntoElement + use<> {
        let button = |id: &'static str, label: &'static str| {
            div()
                .id(id)
                .flex_none()
                .px_3()
                .py_1()
                .rounded_md()
                .cursor_pointer()
                .hover(|s| s.bg(color(theme::HOVER)))
                .child(label)
        };
        let several = self.files.len() > 1;
        let place = format!("{} / {}", self.index + 1, self.files.len());
        let saved = file.clone();
        div()
            .h(px(BAR))
            .flex_none()
            .px_3()
            .flex()
            .items_center()
            .gap_2()
            .text_color(color(theme::STRONG))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(file.name.clone()),
            )
            .children(several.then(|| {
                button("previous", "‹").on_click(cx.listener(|this, _, _, cx| this.previous(cx)))
            }))
            .children(several.then(|| {
                div()
                    .flex_none()
                    .text_sm()
                    .text_color(color(theme::MUTED))
                    .child(place)
            }))
            .children(
                several.then(|| {
                    button("next", "›").on_click(cx.listener(|this, _, _, cx| this.next(cx)))
                }),
            )
            .child(
                button("zoom-out", "−")
                    .on_click(cx.listener(|this, _, _, cx| this.zoom_by(-3., cx))),
            )
            .child(
                button("zoom-in", "+").on_click(cx.listener(|this, _, _, cx| this.zoom_by(3., cx))),
            )
            .child(
                button("save", "Save").on_click(cx.listener(move |_, _, _, cx| {
                    cx.emit(LightboxEvent::Save(saved.clone()));
                })),
            )
            .child(
                button("close", "Close")
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(LightboxEvent::Close))),
            )
    }
}

impl Render for Lightbox {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let screen = div()
            .id("lightbox")
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .flex_col()
            .bg(rgba(0x0b0c0ef5))
            .track_focus(&self.focus)
            .key_context(CONTEXT)
            .on_action(cx.listener(|this, _: &Previous, _, cx| this.previous(cx)))
            .on_action(cx.listener(|this, _: &Next, _, cx| this.next(cx)))
            .on_action(cx.listener(|this, _: &ZoomIn, _, cx| this.zoom_by(3., cx)))
            .on_action(cx.listener(|this, _: &ZoomOut, _, cx| this.zoom_by(-3., cx)))
            .on_action(cx.listener(|this, _: &Fit, _, cx| this.zoom_by(f32::MIN, cx)))
            .on_action(cx.listener(|_, _: &Close, _, cx| cx.emit(LightboxEvent::Close)));
        let Some(file) = self.files.get(self.index).cloned() else {
            return screen;
        };

        let page = super::frame::page(window);
        self.corner = page.origin;
        let window_size = page.size;
        self.room = (
            f32::from(window_size.width).max(1.),
            (f32::from(window_size.height) - BAR).max(1.),
        );
        let (found, thumb) = self.images.update(cx, |images, cx| {
            let max = size(ORIGINAL, ORIGINAL);
            let found = images.get(&file.key, file.url.as_deref(), max, cx);
            (
                found,
                file.thumb_key.as_ref().and_then(|key| images.peek(key)),
            )
        });
        let failed = matches!(found, Picture::Failed);
        // Until the original comes, its thumbnail at the size the original will have.
        let (picture, stand_in) = match found {
            Picture::Ready(picture) => (Some(picture), false),
            _ => (thumb, true),
        };
        if let Some(picture) = &picture {
            let pixels = picture.size(0);
            let scale = window.scale_factor();
            let natural = (
                (pixels.width.0 as f32 / scale).max(1.),
                (pixels.height.0 as f32 / scale).max(1.),
            );
            let fit = (self.room.0 / natural.0).min(self.room.1 / natural.1);
            let fit = if stand_in { fit } else { fit.min(1.) };
            self.fitted = (natural.0 * fit, natural.1 * fit);
        } else {
            self.fitted = (0., 0.);
        }
        // The window may have another size, or the picture another shape.
        self.pan_to(self.pan);

        let (width, height) = (self.fitted.0 * self.zoom, self.fitted.1 * self.zoom);
        let left = (self.room.0 - width) / 2. + self.pan.0;
        let top = (self.room.1 - height) / 2. + self.pan.1;
        let note = match (&picture, failed) {
            (None, true) => Some("Couldn't load this picture."),
            (None, false) => Some("Loading…"),
            _ => None,
        };
        screen.child(self.bar(&file, cx)).child(
            div()
                .id("room")
                .relative()
                .flex_1()
                .min_h_0()
                .w_full()
                .overflow_hidden()
                .on_scroll(cx.listener(Self::on_wheel))
                .on_mouse_down(MouseButton::Left, cx.listener(Self::on_press))
                .on_mouse_move(cx.listener(Self::on_move))
                .on_mouse_up(MouseButton::Left, cx.listener(Self::on_let_go))
                .children(picture.map(|picture| {
                    img(picture)
                        .absolute()
                        .left(px(left))
                        .top(px(top))
                        .w(px(width))
                        .h(px(height))
                }))
                .children(note.map(|note| {
                    div()
                        .size_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_color(color(theme::MUTED))
                        .child(note)
                })),
        )
    }
}
