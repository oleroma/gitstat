//! A scroll of a view's own that the wheel and a drag let go keep moving:
//! its place in a `ScrollHandle`, for all that draws by it, and what
//! carries it on.

use super::{Step, Wheel, step_of};
use gpui::{Axis, Pixels, ScrollHandle, ScrollWheelEvent, Window, point, px};
use std::cell::Cell;
use std::rc::Rc;

#[derive(Clone)]
pub struct Rolling {
    pub scroll: ScrollHandle,
    axis: Axis,
    wheel: Rc<Cell<Wheel>>,
    /// How far it goes, logical px, as last told.
    max: Rc<Cell<f32>>,
}

impl Rolling {
    pub fn new(axis: Axis) -> Self {
        Self {
            scroll: ScrollHandle::new(),
            axis,
            wheel: Rc::default(),
            max: Rc::default(),
        }
    }

    /// How far it is scrolled, logical px.
    fn at(&self) -> f32 {
        let offset = self.scroll.offset();
        -f32::from(match self.axis {
            Axis::Vertical => offset.y,
            Axis::Horizontal => offset.x,
        })
    }

    fn set(&self, at: f32) {
        self.scroll.set_offset(match self.axis {
            Axis::Vertical => point(px(0.0), px(-at)),
            Axis::Horizontal => point(px(-at), px(0.0)),
        });
    }

    /// Moves on to where it is this frame, and asks for the next while it
    /// moves: as a view starts to render, before anything reads the place.
    pub fn step(&self, window: &Window) {
        let mut wheel = self.wheel.get();
        let Some((at, moving)) = wheel.step(self.max.get(), super::now()) else {
            return;
        };
        self.wheel.set(wheel);
        self.set(at);
        if moving {
            window.request_animation_frame();
        }
    }

    /// The wheel turned `d` px over it, which goes as far as `max`: true
    /// when that takes it anywhere.
    pub fn turned(
        &self,
        d: Pixels,
        max: Pixels,
        e: &ScrollWheelEvent,
        window: &mut Window,
    ) -> bool {
        self.max.set(f32::from(max));
        let mut wheel = self.wheel.get();
        let moves = wheel.by(
            -f32::from(d),
            self.at(),
            f32::from(max),
            step_of(e),
            super::now(),
        );
        if moves {
            self.wheel.set(wheel);
            window.refresh();
        }
        moves
    }

    /// Glides to `to` of the `max` logical px it goes.
    pub fn go(&self, to: f32, max: f32, window: &mut Window) {
        self.max.set(max);
        let mut wheel = self.wheel.get();
        if wheel.go(to, self.at(), max, super::now()) {
            self.wheel.set(wheel);
            window.refresh();
        }
    }

    /// The wheel over a list GPUI lays out, scrolled by this.
    pub fn turned_list(&self, e: &ScrollWheelEvent, window: &mut Window) {
        let d = e.delta.pixel_delta(window.line_height());
        self.turned(d.y, self.scroll.max_offset().height, e, window);
    }

    /// The mouse dragged it by `d` px: it is there at once.
    pub fn dragged(&self, d: Pixels, max: Pixels, window: &mut Window) {
        self.stop();
        let was = self.at();
        let at = (was - f32::from(d)).clamp(0.0, f32::from(max).max(0.0));
        if at != was {
            self.set(at);
            window.refresh();
        }
    }

    /// The mouse let it go, moving `speed` px a second.
    pub fn let_go(&self, speed: f32, max: Pixels, window: &mut Window) {
        self.max.set(f32::from(max));
        let mut wheel = Wheel::default();
        if wheel.fling(-speed, self.at(), f32::from(max), super::now()) {
            self.wheel.set(wheel);
            window.refresh();
        }
    }

    /// Glides to `to`, of `max`: as a view lays itself out, which knows
    /// where its parts are.
    pub fn glide_to(&self, to: f32, max: f32, window: &Window) {
        self.max.set(max);
        let mut wheel = Wheel::default();
        if wheel.by(to - self.at(), self.at(), max, Step::Notch, super::now()) {
            self.wheel.set(wheel);
            window.request_animation_frame();
        }
    }

    /// The mouse went down: what a drag let go stays where it is.
    pub fn pressed(&self) {
        let mut wheel = self.wheel.get();
        wheel.pressed();
        self.wheel.set(wheel);
    }

    /// Stays where it is: true when it was moving.
    pub fn stop(&self) -> bool {
        self.wheel.take().moving()
    }
}
