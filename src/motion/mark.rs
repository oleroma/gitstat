//! What marks the picked one of several places, gliding to the next one
//! picked.

use super::{PLACE_EPS, SWITCH, Spring};
use gpui::{Bounds, ElementId, IntoElement, Pixels, Styled, Window, canvas, point, px, size};
use std::cell::Cell;
use std::rc::Rc;

/// The picked place, as this frame lays it out.
#[derive(Clone, Default)]
pub struct Mark(Rc<Cell<Option<Bounds<Pixels>>>>);

impl Mark {
    /// Put in the picked place, as big as it.
    pub fn here(&self) -> impl IntoElement + use<> {
        let place = self.0.clone();
        canvas(move |bounds, _, _| place.set(Some(bounds)), |_, _, _, _| {})
            .absolute()
            .inset_0()
    }

    /// The mark, painted by `paint` where it is by now: the first child of
    /// what holds the places. It is there at once when first drawn.
    pub fn glide(
        self,
        id: impl Into<ElementId>,
        paint: impl FnOnce(Bounds<Pixels>, &mut Window) + 'static,
    ) -> impl IntoElement {
        let id = id.into();
        canvas(
            |_, _, _| {},
            move |all, _, window, _| {
                let Some(to) = self.0.get() else { return };
                let now = super::now();
                // From the corner of what holds them: it may scroll.
                let to = [
                    to.origin.x - all.origin.x,
                    to.origin.y - all.origin.y,
                    to.size.width,
                    to.size.height,
                ]
                .map(f32::from);
                let at = window.with_global_id(id, |id, window| {
                    window.with_element_state(id, |springs: Option<[Spring; 4]>, _| {
                        let mut springs = springs.unwrap_or(to.map(Spring::at_rest));
                        for (spring, to) in springs.iter_mut().zip(to) {
                            spring.go(to, SWITCH, PLACE_EPS, now);
                        }
                        (springs.map(|s| s.shown(now, PLACE_EPS)), springs)
                    })
                });
                if at.iter().any(|(_, moving)| *moving) {
                    window.request_animation_frame();
                }
                let [x, y, w, h] = at.map(|(v, _)| px(v));
                paint(
                    Bounds::new(point(all.origin.x + x, all.origin.y + y), size(w, h)),
                    window,
                );
            },
        )
        .absolute()
        .inset_0()
    }
}
