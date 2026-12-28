//! The picture of a story or of a post: it fills its box, and it isn't asked for until it is
//! on screen, as a browser does with the ones further down.

use std::sync::Arc;

use gpui::{
    AnyElement, App, Bounds, Corners, Div, Entity, ObjectFit, ParentElement as _, Pixels,
    RenderImage, Styled as _, Window, canvas, div, px, size,
};

use crate::theme::{self, tint};
use crate::ui::images::{Images, Picture};

/// Smaller than this on either side it isn't a picture: it is there to count visits.
const LEAST: i32 = 40;
/// How far from being seen it is already asked for.
const AHEAD: f32 = 300.;
/// Pictures are asked for in steps of this many pixels: resizing the window isn't another copy
/// each time.
const STEP: f32 = 160.;

/// `behind`: what is there while it comes, and if it never does.
pub fn cover(
    images: &Entity<Images>,
    url: Option<&str>,
    behind: Option<AnyElement>,
    round: f32,
    cx: &App,
) -> Div {
    let here = url.and_then(|url| images.read(cx).peek(url));
    let here = here.is_some_and(|picture| is_picture(&picture));
    let picture = url.map(|url| {
        let (images, url) = (images.clone(), url.to_owned());
        canvas(
            move |bounds, window, cx| look(&images, &url, bounds, window, cx),
            move |bounds, picture, window, _| {
                let Some(picture) = picture else { return };
                let whole = ObjectFit::Cover.get_bounds(bounds, picture.size(0));
                // It fails only without a graphics card, and then nothing is drawn.
                let _ =
                    window.paint_image(bounds, whole, Corners::all(px(round)), picture, 0, false);
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full()
    });
    div()
        .relative()
        .flex_none()
        .w_full()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(round))
        .bg(tint(theme::PRIMARY, 0.1))
        .children(behind.filter(|_| !here))
        .children(picture)
}

fn look(
    images: &Entity<Images>,
    url: &str,
    bounds: Bounds<Pixels>,
    window: &mut Window,
    cx: &mut App,
) -> Option<Arc<RenderImage>> {
    let seen = window.content_mask().bounds;
    let ahead = px(AHEAD);
    if bounds.top() > seen.bottom() + ahead || bounds.bottom() < seen.top() - ahead {
        return None;
    }
    // Copies are made to fit inside of what is asked for, and this one has to fill it.
    let scale = window.scale_factor() * 1.5;
    let side = |side: Pixels| ((f32::from(side) * scale / STEP).ceil() * STEP) as u32;
    let max = size(side(bounds.size.width), side(bounds.size.height));
    match images.update(cx, |images, cx| images.get(url, Some(url), max, cx)) {
        Picture::Ready(picture) => Some(picture).filter(|it| is_picture(it)),
        Picture::Loading | Picture::Failed => None,
    }
}

fn is_picture(picture: &RenderImage) -> bool {
    let size = picture.size(0);
    i32::from(size.width) >= LEAST && i32::from(size.height) >= LEAST
}
