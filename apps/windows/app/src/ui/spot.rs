//! The hole left in what the app draws for a window that goes over it: a video in its message,
//! a PDF, the camera. The hole says where it ended up each time the view is drawn.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{App, Bounds, IntoElement, Pixels, Styled as _, canvas, px};

use crate::platform::webcall::Place;

#[derive(Clone, Default)]
pub struct Spot {
    /// Where the hole is and how much of it is seen, until it is told.
    drawn: Rc<Cell<Option<(Bounds<Pixels>, Bounds<Pixels>)>>>,
    last: Rc<Cell<Option<Bounds<Pixels>>>>,
}

impl Spot {
    /// Another thing goes in the hole: where it was no longer counts.
    pub fn forget(&self) {
        self.last.set(None);
    }

    /// Where the hole was the last time the view was drawn, if it was.
    pub fn last(&self) -> Option<Bounds<Pixels>> {
        self.last.get()
    }

    /// Fills its parent.
    pub fn hole(&self) -> impl IntoElement + use<> {
        let spot = self.drawn.clone();
        canvas(
            move |bounds, window, _| spot.set(Some((bounds, window.content_mask().bounds))),
            |_, (), _, _| {},
        )
        .size_full()
    }

    /// Goes after everything else of the view: by then the hole was drawn, or it isn't on
    /// screen. `covered`: something of the app is over it, and a window would hide that.
    pub fn settle<F>(&self, covered: bool, tell: F) -> impl IntoElement + use<F>
    where
        F: Fn(Option<Place>, &mut App) + 'static,
    {
        let Self { drawn, last } = self.clone();
        canvas(
            |_, _, _| {},
            move |_, (), window, cx| {
                let found = drawn.take();
                last.set(found.map(|(at, _)| at));
                let found = found.filter(|_| !covered);
                let scale = window.scale_factor();
                tell(found.and_then(|(at, seen)| place(at, seen, scale)), cx);
            },
        )
        .absolute()
        .size(px(0.))
    }
}

fn place(at: Bounds<Pixels>, mask: Bounds<Pixels>, scale: f32) -> Option<Place> {
    let pixels = |side: Pixels| (f32::from(side) * scale).round() as i32;
    let (left, top) = (pixels(at.left()), pixels(at.top()));
    let size = (pixels(at.right()) - left, pixels(at.bottom()) - top);
    let seen = (
        (pixels(mask.left()) - left).clamp(0, size.0),
        (pixels(mask.top()) - top).clamp(0, size.1),
        (pixels(mask.right()) - left).clamp(0, size.0),
        (pixels(mask.bottom()) - top).clamp(0, size.1),
    );
    (seen.2 > seen.0 && seen.3 > seen.1).then_some(Place {
        at: (left, top),
        size,
        seen,
    })
}

#[cfg(test)]
mod tests {
    use gpui::{Bounds, point, px, size};

    use super::place;

    #[test]
    fn what_scrolls_out_is_cut_and_then_it_is_nowhere() {
        let at = |y: f32| Bounds::new(point(px(10.), px(y)), size(px(100.), px(50.)));
        let list = Bounds::new(point(px(0.), px(20.)), size(px(200.), px(100.)));
        let whole = place(at(40.), list, 1.25).unwrap();
        assert_eq!((whole.at, whole.size), ((13, 50), (125, 63)));
        assert_eq!(whole.seen, (0, 0, 125, 63));
        assert_eq!(place(at(0.), list, 1.).unwrap().seen, (0, 20, 100, 50));
        assert!(place(at(-60.), list, 1.).is_none());
    }
}
