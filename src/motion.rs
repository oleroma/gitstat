//! How gitstat moves when it answers the mouse: one clock for everything
//! in a frame, one curve that goes on from wherever it is, the washes that
//! light under the mouse, and the wheel.
//!
//! The curve is a critically damped spring: interrupted, it goes on from
//! its present place *and speed*. The animations with a name (the flip,
//! the chronology's morph, a row opening) keep curves of their own.

use std::cell::Cell;
use std::time::{Duration, Instant};

/// How long each thing takes to be 99 % there.
pub const PRESS_IN: Duration = Duration::from_millis(40);
pub const PRESS_OUT: Duration = Duration::from_millis(160);
pub const HOVER_IN: Duration = Duration::from_millis(60);
pub const HOVER_OUT: Duration = Duration::from_millis(140);
pub const SWITCH: Duration = Duration::from_millis(140);
/// A wheel's whole notch; a touchpad's many small steps, which are a glide
/// already; and a drag let go, coming to rest.
pub const NOTCH: Duration = Duration::from_millis(170);
const TOUCH: Duration = Duration::from_millis(50);
const FLING: Duration = Duration::from_millis(700);
/// Rows on their way to other places, the panel to another height, the
/// health bar to other shares.
pub const SHIFT: Duration = Duration::from_millis(170);
/// The keyboard's mark, from row to row.
pub const CURSOR: Duration = Duration::from_millis(120);

/// A spring this many of its time constants old is 99 % there.
const SETTLED: f32 = 6.6;
/// A spring set off from rest starts this long ago, so that the first
/// frame after what set it off already shows it.
const HEAD_START: Duration = Duration::from_millis(16);
/// Nearer to its place than this, a strength (0 to 1) is at it: less than
/// a step of an 8-bit colour.
pub const STRENGTH_EPS: f32 = 1.0 / 255.0;
/// The same for a place in logical px: a quarter px.
pub const PLACE_EPS: f32 = 0.25;

/// A drag let go slower than this, logical px a second, stays where it is.
const FLING_MIN: f32 = 120.0;
/// How far back a drag's speed is measured as it is let go.
const FLING_OVER: Duration = Duration::from_millis(80);

thread_local! {
    static FRAME: Cell<Option<Instant>> = const { Cell::new(None) };
}

/// The time every part of the frame being drawn moves by; outside one, now.
pub fn now() -> Instant {
    FRAME.get().unwrap_or_else(Instant::now)
}

/// Glides to `to`, from wherever and however fast it was going.
#[derive(Clone, Copy, Debug)]
pub struct Spring {
    to: f32,
    /// How far from `to` it was, and how fast it went (a second), at
    /// `start`.
    off: f32,
    speed: f32,
    start: Instant,
    /// One over its time constant.
    omega: f32,
    coasting: bool,
}

impl Spring {
    pub fn at_rest(to: f32) -> Self {
        Self {
            to,
            off: 0.0,
            speed: 0.0,
            start: now(),
            omega: SETTLED / HOVER_IN.as_secs_f32(),
            coasting: false,
        }
    }

    /// Where it is at `now` and how fast it goes.
    fn at(&self, now: Instant) -> (f32, f32) {
        let t = now.saturating_duration_since(self.start).as_secs_f32();
        let b = self.speed + self.omega * self.off;
        let e = (-self.omega * t).exp();
        let off = self.off + b * t;
        (self.to + off * e, (b - self.omega * off) * e)
    }

    /// Where it shows at `now`, and whether it is still on its way: `to`
    /// itself once it is within `eps` of it and all but still.
    pub fn shown(&self, now: Instant, eps: f32) -> (f32, bool) {
        let (value, speed) = self.at(now);
        if (value - self.to).abs() < eps && (speed / self.omega).abs() < eps {
            (self.to, false)
        } else {
            (value, true)
        }
    }

    /// Sets off to `to`, taking its present place and speed along. Going
    /// there already, it goes on as it was.
    pub fn go(&mut self, to: f32, settle: Duration, eps: f32, now: Instant) {
        if to == self.to {
            return;
        }
        self.set_off(0.0, to, settle, eps, now);
    }

    /// What it moves was put `by` further off: it goes back to its place
    /// from there, at the speed it has.
    pub fn push(&mut self, by: f32, settle: Duration, eps: f32, now: Instant) {
        self.set_off(by, self.to, settle, eps, now);
    }

    /// `by` on from its present place it goes to `to`, at its present speed.
    fn set_off(&mut self, by: f32, to: f32, settle: Duration, eps: f32, now: Instant) {
        let (value, moving) = self.shown(now, eps);
        let speed = if moving { self.at(now).1 } else { 0.0 };
        *self = Self {
            to,
            off: value + by - to,
            speed,
            start: if moving {
                now
            } else {
                now.checked_sub(HEAD_START).unwrap_or(now)
            },
            omega: SETTLED / settle.as_secs_f32().max(0.001),
            coasting: false,
        };
    }

    /// When it is at rest, to the ms: `now` or later.
    pub fn rests_at(&self, eps: f32, now: Instant) -> Instant {
        /// Longer than any spring here takes.
        const LONGEST_MS: u64 = 5000;
        (0..LONGEST_MS)
            .map(|ms| now + Duration::from_millis(ms))
            .find(|&t| !self.shown(t, eps).1)
            .unwrap_or(now)
    }

    /// Goes on from `from` at `speed` (a second), slowing down evenly to
    /// rest at `to`, which lies that way: the nearer, the sooner. It never
    /// passes it.
    pub fn coast(from: f32, to: f32, speed: f32, now: Instant) -> Self {
        // What friction alone needs to stop just there.
        let omega = (speed / (to - from)).max(SETTLED / FLING.as_secs_f32());
        Self {
            to,
            off: from - to,
            speed: omega * (to - from),
            start: now,
            omega,
            coasting: true,
        }
    }

    /// A drag let go sent it: a press stops it.
    pub fn coasting(&self) -> bool {
        self.coasting
    }
}

/// How far a drag let go at `speed` px a second carries on; none when it
/// was too slow to.
pub fn coast_distance(speed: f32) -> Option<f32> {
    (speed.abs() >= FLING_MIN).then(|| speed * FLING.as_secs_f32() / SETTLED)
}

/// How a flip under way has the washes under the mouse drawn: nothing may
/// change from when it has planned its frames until it is over.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Washes {
    /// No flip: they follow the mouse.
    Live,
    /// The panel, turning: as they were, fading with what they lie in.
    Held,
    /// The big window: gone before the flip out of it starts, and not yet
    /// there as the one into it ends.
    Released,
}

/// How lit a thing is: under the mouse, and pressed.
#[derive(Clone, Copy, Debug)]
pub struct Glow {
    hover: Spring,
    press: Spring,
    pressed: bool,
}

impl Default for Glow {
    fn default() -> Self {
        Self {
            hover: Spring::at_rest(0.0),
            press: Spring::at_rest(0.0),
            pressed: false,
        }
    }
}

impl Glow {
    /// The button went down on it, or up again: true when that is news.
    pub fn press(&mut self, down: bool) -> bool {
        std::mem::replace(&mut self.pressed, down) != down
    }

    /// How strongly it is lit and pressed at `now`, the mouse `over` it or
    /// not, and whether that is still changing.
    pub fn drawn(&mut self, over: bool, washes: Washes, now: Instant) -> (f32, f32, bool) {
        let eps = STRENGTH_EPS;
        let to = |on: bool| if on { 1.0 } else { 0.0 };
        match washes {
            Washes::Live => {
                let settle = if over { HOVER_IN } else { HOVER_OUT };
                self.hover.go(to(over), settle, eps, now);
                let down = over && self.pressed;
                let settle = if down { PRESS_IN } else { PRESS_OUT };
                self.press.go(to(down), settle, eps, now);
            }
            // Its present strength is its target.
            Washes::Held => {
                self.hover = Spring::at_rest(self.hover.shown(now, eps).0);
                self.press = Spring::at_rest(self.press.shown(now, eps).0);
                self.pressed = false;
            }
            // At the pace things light at: the flip waits for it.
            Washes::Released => {
                self.hover.go(0.0, HOVER_IN, eps, now);
                self.press.go(0.0, HOVER_IN, eps, now);
                self.pressed = false;
            }
        }
        let (hover, a) = self.hover.shown(now, eps);
        let (press, b) = self.press.shown(now, eps);
        // A thing that isn't lit has no pressed look to change.
        (hover, press, a || b && hover > 0.0)
    }
}

/// Which way of scrolling a step of the wheel came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// A wheel's whole notch.
    Notch,
    /// One of a touchpad's many small ones.
    Touch,
}

impl Step {
    pub fn settle(self) -> Duration {
        match self {
            Step::Notch => NOTCH,
            Step::Touch => TOUCH,
        }
    }
}

/// A scroll on its way: the wheel's notches add to where it goes, a drag
/// let go carries on. At rest it holds nothing: the place itself is kept
/// where it is scrolled.
#[derive(Clone, Copy, Debug, Default)]
pub struct Wheel(Option<Spring>);

impl Wheel {
    /// The wheel turned by `d`, with the scroll at `at` (0 to `max`):
    /// true when that takes it anywhere.
    pub fn by(&mut self, d: f32, at: f32, max: f32, step: Step, now: Instant) -> bool {
        let max = max.max(0.0);
        let mut spring = self.0.unwrap_or_else(|| Spring::at_rest(at));
        let to = (spring.to + d).clamp(0.0, max);
        if to == spring.to {
            return false;
        }
        spring.go(to, step.settle(), PLACE_EPS, now);
        self.0 = Some(spring);
        true
    }

    /// A drag was let go at `at`, going `speed` px a second: true when it
    /// carries on.
    pub fn fling(&mut self, speed: f32, at: f32, max: f32, now: Instant) -> bool {
        let to = coast_distance(speed).map(|d| (at + d).clamp(0.0, max.max(0.0)));
        self.0 = to
            .filter(|to| (to - at).abs() >= 1.0)
            .map(|to| Spring::coast(at, to, speed, now));
        self.0.is_some()
    }

    /// Sends the scroll at `at` to `to`: true when it isn't on its way
    /// there.
    pub fn go(&mut self, to: f32, at: f32, max: f32, now: Instant) -> bool {
        let bound_for = self.0.map_or(at, |s| s.to);
        self.by(to - bound_for, at, max, Step::Notch, now)
    }

    /// Where it is at `now`, kept within `max`, and whether it moves on;
    /// none at rest, which it comes to with the place it was going to.
    pub fn step(&mut self, max: f32, now: Instant) -> Option<(f32, bool)> {
        let (at, moving) = self.0?.shown(now, PLACE_EPS);
        if !moving {
            self.0 = None;
        }
        Some((at.clamp(0.0, max.max(0.0)), moving))
    }

    /// The mouse went down: what a drag let go stays where it is.
    pub fn pressed(&mut self) {
        if self.0.is_some_and(|s| s.coasting()) {
            self.0 = None;
        }
    }

    pub fn moving(&self) -> bool {
        self.0.is_some()
    }
}

/// How fast a drag goes: the moves of the last moment.
#[derive(Clone, Debug, Default)]
pub struct DragSpeed(Vec<(Instant, f32)>);

impl DragSpeed {
    pub fn moved(&mut self, d: f32, now: Instant) {
        self.0.retain(|(t, _)| now.duration_since(*t) < FLING_OVER);
        self.0.push((now, d));
    }

    /// Px a second as it is let go at `now`; none for one held still.
    pub fn speed(&self, now: Instant) -> f32 {
        let recent: Vec<_> = self
            .0
            .iter()
            .filter(|(t, _)| now.duration_since(*t) < FLING_OVER)
            .collect();
        // One move has no time to it.
        if recent.len() < 2 {
            return 0.0;
        }
        // The first covers the time before the ones that count.
        let covered: f32 = recent[1..].iter().map(|(_, d)| d).sum();
        let over = now.duration_since(recent[0].0).as_secs_f32();
        covered / over.max(0.001)
    }
}

/// Whether one of the refreshes, which come every `period` with one at
/// `vblank` (any of them, past or to come), fell after `from` and not after
/// `to`: ticks of the same counter.
pub fn refreshed_between(from: i64, to: i64, vblank: i64, period: i64) -> bool {
    period > 0 && (from - vblank).div_euclid(period) != (to - vblank).div_euclid(period)
}

/// Where several things that scroll together go on from, as the wheel turns
/// over one of them at `at` of the `max` it goes: from where they are
/// `together`, unless that one was moved on its own since; then the rest
/// line up with it.
pub fn scrolled_from(together: f32, (at, max): (f32, f32), eps: f32) -> f32 {
    match (together.min(max) - at).abs() < eps {
        true => together,
        false => at,
    }
}

mod fades;
mod landing;
mod shifts;
mod turn;
pub use fades::Fades;
pub use landing::{Landing, Size, Sought, landed, seek};
pub use shifts::{Order, Place, Pulse, Shares, Shifts, held};
pub use turn::Turn;

#[cfg(windows)]
mod lit;
#[cfg(windows)]
mod mark;
#[cfg(windows)]
mod rolling;
#[cfg(windows)]
pub use lit::{
    LitLook, begin_frame, follow, lit, lit_line, note_wash, react, step_of, take_washed,
};
#[cfg(windows)]
pub use mark::Mark;
#[cfg(windows)]
pub use rolling::Rolling;

#[cfg(test)]
mod tests {
    use super::*;

    const FRAME_MS: Duration = Duration::from_millis(7);

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    #[test]
    fn a_spring_shows_at_once_and_comes_to_rest_exactly() {
        let t0 = Instant::now();
        let mut s = Spring::at_rest(0.0);
        assert_eq!(s.shown(t0, STRENGTH_EPS), (0.0, false));
        s.go(1.0, HOVER_IN, STRENGTH_EPS, t0);
        let (first, moving) = s.shown(t0, STRENGTH_EPS);
        assert!(first > 0.4 && first < 0.7 && moving, "{first}");
        assert_eq!(s.shown(t0 + ms(100), STRENGTH_EPS), (1.0, false));
    }

    #[test]
    fn a_spring_from_rest_never_passes_its_place() {
        let t0 = Instant::now();
        let mut s = Spring::at_rest(0.0);
        s.go(100.0, NOTCH, PLACE_EPS, t0);
        let mut last = 0.0;
        for i in 0..100 {
            let (v, _) = s.shown(t0 + FRAME_MS * i, PLACE_EPS);
            assert!(v >= last && v <= 100.0);
            last = v;
        }
    }

    #[test]
    fn interrupted_it_goes_on_from_its_place_and_speed() {
        let t0 = Instant::now();
        let mut s = Spring::at_rest(0.0);
        s.go(100.0, NOTCH, PLACE_EPS, t0);
        for (after, to) in [(40, 200.0), (55, 0.0), (60, 300.0)] {
            let t = t0 + ms(after);
            let before = s.at(t);
            s.go(to, NOTCH, PLACE_EPS, t);
            let after = s.at(t);
            assert!((before.0 - after.0).abs() < 0.01);
            assert!((before.1 - after.1).abs() < 0.5, "{before:?} {after:?}");
        }
    }

    #[test]
    fn pushed_it_comes_back_from_there() {
        let t0 = Instant::now();
        let mut s = Spring::at_rest(0.0);
        s.push(40.0, SHIFT, PLACE_EPS, t0);
        assert!((30.0..40.0).contains(&s.shown(t0, PLACE_EPS).0));
        // Pushed again on its way: from there, at its speed.
        let t = t0 + ms(50);
        let before = s.at(t);
        s.push(40.0, SHIFT, PLACE_EPS, t);
        let after = s.at(t);
        assert!((after.0 - before.0 - 40.0).abs() < 0.01);
        assert!((after.1 - before.1).abs() < 0.5);
        let rest = s.rests_at(PLACE_EPS, t);
        assert_eq!(s.shown(rest, PLACE_EPS), (0.0, false));
        assert!(s.shown(rest - ms(2), PLACE_EPS).1);
        assert!(rest - t < ms(400));
    }

    #[test]
    fn going_where_it_goes_already_changes_nothing() {
        let t0 = Instant::now();
        let mut s = Spring::at_rest(0.0);
        s.go(1.0, HOVER_IN, STRENGTH_EPS, t0);
        let was = s.at(t0 + ms(20));
        s.go(1.0, HOVER_IN, STRENGTH_EPS, t0 + ms(10));
        assert_eq!(s.at(t0 + ms(20)), was);
    }

    #[test]
    fn a_wash_follows_the_mouse_and_its_button() {
        let t0 = Instant::now();
        let mut g = Glow::default();
        assert_eq!(g.drawn(false, Washes::Live, t0), (0.0, 0.0, false));
        assert!(g.drawn(true, Washes::Live, t0).0 > 0.0);
        assert!(g.press(true) && !g.press(true));
        g.drawn(true, Washes::Live, t0 + ms(200));
        let t1 = t0 + ms(400);
        assert_eq!(g.drawn(true, Washes::Live, t1), (1.0, 1.0, false));
        // Off it, still held: it lets go of its look, not of the press.
        g.drawn(false, Washes::Live, t1);
        let t2 = t1 + ms(400);
        assert_eq!(g.drawn(false, Washes::Live, t2), (0.0, 0.0, false));
        g.drawn(true, Washes::Live, t2);
        assert_eq!(g.drawn(true, Washes::Live, t2 + ms(400)), (1.0, 1.0, false));
    }

    #[test]
    fn nothing_lit_changes_in_a_flip() {
        let t0 = Instant::now();
        let mut g = Glow::default();
        g.drawn(true, Washes::Live, t0);
        let t1 = t0 + ms(10);
        let (held, _, moving) = g.drawn(true, Washes::Held, t1);
        assert!(held > 0.0 && held < 1.0 && !moving);
        let later = g.drawn(false, Washes::Held, t1 + ms(500));
        assert_eq!(later, (held, 0.0, false));
        // The big window's goes out, and stays out under the mouse.
        assert!(g.drawn(true, Washes::Released, t1).2);
        let t2 = t1 + ms(100);
        assert_eq!(g.drawn(true, Washes::Released, t2), (0.0, 0.0, false));
    }

    #[test]
    fn notches_add_up_and_stop_at_the_ends() {
        let t0 = Instant::now();
        let mut w = Wheel::default();
        assert!(w.by(60.0, 0.0, 100.0, Step::Notch, t0));
        assert!(w.by(60.0, 0.0, 100.0, Step::Notch, t0 + ms(30)));
        assert!(!w.by(60.0, 0.0, 100.0, Step::Notch, t0 + ms(40)));
        for i in 0..100 {
            if let Some((y, _)) = w.step(100.0, t0 + ms(40) + FRAME_MS * i) {
                assert!((0.0..=100.0).contains(&y));
            }
        }
        // At rest it holds nothing, having said where it came to.
        assert!(!w.moving());
        assert_eq!(w.step(100.0, t0 + ms(2000)), None);
    }

    #[test]
    fn the_last_step_is_the_place_itself() {
        let t0 = Instant::now();
        let mut w = Wheel::default();
        w.by(60.0, 5.0, 100.0, Step::Touch, t0);
        assert_eq!(w.step(100.0, t0 + ms(1000)), Some((65.0, false)));
    }

    #[test]
    fn a_scroll_is_sent_somewhere_whatever_it_was_doing() {
        let t0 = Instant::now();
        let mut w = Wheel::default();
        w.by(60.0, 0.0, 100.0, Step::Notch, t0);
        assert!(w.go(20.0, 0.0, 100.0, t0 + ms(10)));
        assert!(!w.go(20.0, 0.0, 100.0, t0 + ms(20)));
        assert_eq!(w.step(100.0, t0 + ms(2000)), Some((20.0, false)));
    }

    #[test]
    fn scrolled_together_all_go_on_from_the_one_under_the_mouse() {
        // Together, one may be at its end short of where the others are.
        assert_eq!(scrolled_from(500.0, (500.0, 900.0), PLACE_EPS), 500.0);
        assert_eq!(scrolled_from(500.0, (300.0, 300.0), PLACE_EPS), 500.0);
        // Glided to a time of the day, all together at home before.
        assert_eq!(scrolled_from(0.0, (420.0, 900.0), PLACE_EPS), 420.0);
    }

    #[test]
    fn a_drag_let_go_carries_on_at_its_speed() {
        let t0 = Instant::now();
        let mut w = Wheel::default();
        assert!(w.fling(1000.0, 50.0, 10_000.0, t0));
        let (y, _) = w.step(10_000.0, t0 + ms(10)).unwrap();
        assert!((y - 60.0).abs() < 1.0, "{y}");
        // Near the end it slows down sooner, and never passes it.
        let mut end = Wheel::default();
        assert!(end.fling(1000.0, 50.0, 60.0, t0));
        let mut last = 50.0;
        for i in 0..100 {
            if let Some((y, _)) = end.step(1000.0, t0 + FRAME_MS * i) {
                assert!(y >= last && y <= 60.0);
                last = y;
            }
        }
        assert_eq!(last, 60.0);
        // Slowly let go, or already at the end: it stays.
        assert!(!w.fling(50.0, 50.0, 100.0, t0));
        assert!(!w.fling(1000.0, 100.0, 100.0, t0));
        assert!(!w.moving());
    }

    #[test]
    fn a_drags_speed_is_that_of_its_last_moment() {
        let t0 = Instant::now();
        let mut d = DragSpeed::default();
        assert_eq!(d.speed(t0), 0.0);
        for i in 0..20 {
            d.moved(5.0, t0 + ms(10) * i);
        }
        let let_go = t0 + ms(190);
        assert!((d.speed(let_go) - 500.0).abs() < 1.0);
        // Held still before it is let go: no speed.
        assert_eq!(d.speed(let_go + ms(100)), 0.0);
    }

    #[test]
    fn a_refresh_is_seen_whichever_one_is_known() {
        // Refreshes at 0, 100, 200…
        for vblank in [0, 300, -700] {
            assert!(refreshed_between(90, 110, vblank, 100));
            assert!(refreshed_between(90, 100, vblank, 100));
            assert!(!refreshed_between(110, 190, vblank, 100));
            assert!(refreshed_between(110, 350, vblank, 100));
        }
        assert!(!refreshed_between(0, 100, 0, 0));
    }

    #[test]
    fn a_frame_has_one_time() {
        let t = Instant::now() - ms(5);
        FRAME.set(Some(t));
        assert_eq!(now(), t);
        assert_eq!(now(), t);
        FRAME.set(None);
        assert!(now() > t);
    }
}
