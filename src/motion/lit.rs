//! The part of `motion` that draws: a frame's clock set, the wash that
//! lights under the mouse, and values that follow a setting.

use super::{FRAME, Glow, STRENGTH_EPS, SWITCH, Spring, Step, Washes};

use crate::scene::parts::lerp_color;
use gpui::{
    AnyElement, App, Bounds, Corners, DispatchPhase, Element, ElementId, GlobalElementId, Hitbox,
    HitboxBehavior, Hsla, InspectorElementId, IntoElement, LayoutId, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, Pixels, Position, ScrollDelta, ScrollWheelEvent, Style, Window,
    fill, point, px, size,
};
use std::cell::{Cell, RefCell};
use std::panic::Location;
use std::rc::Rc;
use std::time::Instant;

/// A window starts to draw a frame: everything in it moves by this moment,
/// until the frame is done.
pub fn begin_frame(cx: &mut App) {
    FRAME.set(Some(Instant::now()));
    // A window draws inside one update of the app, whose end this is.
    cx.defer(|_| FRAME.set(None));
}

/// Whether a turn of the wheel is a notch or a touchpad's small step,
/// which comes as a part of a line.
pub fn step_of(e: &ScrollWheelEvent) -> Step {
    match e.delta {
        ScrollDelta::Lines(d) if d.x.fract() == 0.0 && d.y.fract() == 0.0 => Step::Notch,
        ScrollDelta::Lines(_) | ScrollDelta::Pixels(_) => Step::Touch,
    }
}

thread_local! {
    /// The big window has painted a wash in the frame it is drawing, with
    /// a flip on its way.
    static WASHED: Cell<bool> = const { Cell::new(false) };
}

/// The big window painted a wash that is to be gone before a flip.
pub fn note_wash() {
    WASHED.set(true);
}

/// Whether the big window's frame, now painted, had such a wash.
pub fn take_washed() -> bool {
    WASHED.take()
}

/// How a wash looks: its colour under the mouse, and pressed.
#[derive(Clone, Copy)]
pub struct LitLook {
    pub hover: Hsla,
    pub press: Hsla,
    pub radii: Corners<Pixels>,
}

impl LitLook {
    /// The same, `by` as strong.
    pub fn faint(self, by: f32) -> Self {
        Self {
            hover: self.hover.opacity(by),
            press: self.press.opacity(by),
            ..self
        }
    }
}

/// The wash of the hit area this is the first child of, which needs an id
/// of its own: it eases in under the mouse and out again, deepens and
/// draws in by a px while pressed. Not `live`, the mouse does nothing.
pub fn lit(look: LitLook, live: bool) -> Lit {
    Lit {
        look,
        live,
        line: false,
    }
}

/// The same for a grip: a line down its middle lights, not all of it.
pub fn lit_line(look: LitLook) -> Lit {
    Lit {
        look,
        live: true,
        line: true,
    }
}

/// How wide a grip's line is, logical px.
const LINE: f32 = 2.0;

pub struct Lit {
    look: LitLook,
    live: bool,
    line: bool,
}

impl IntoElement for Lit {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

impl Element for Lit {
    type RequestLayoutState = ();
    type PrepaintState = Hitbox;

    fn id(&self) -> Option<ElementId> {
        Some("lit".into())
    }

    fn source_location(&self) -> Option<&'static Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let mut style = Style {
            position: Position::Absolute,
            ..Default::default()
        };
        style.inset.left = px(0.0).into();
        style.inset.right = px(0.0).into();
        style.inset.top = px(0.0).into();
        style.inset.bottom = px(0.0).into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        _: &mut App,
    ) -> Hitbox {
        window.insert_hitbox(bounds, HitboxBehavior::Normal)
    }

    fn paint(
        &mut self,
        id: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        hitbox: &mut Hitbox,
        window: &mut Window,
        cx: &mut App,
    ) {
        let Some(id) = id else { return };
        let glow = window.with_element_state(id, |glow: Option<Rc<RefCell<Glow>>>, _| {
            let glow = glow.unwrap_or_default();
            (glow.clone(), glow)
        });
        let now = super::now();
        let washes = crate::flip::washes(window, cx);
        // Only here is the hit test this frame's own: GPUI redoes it
        // between laying out and painting.
        let over = self.live && is_over(hitbox, window);
        let (hover, press, moving) = glow.borrow_mut().drawn(over, washes, now);
        if hover > 0.0 {
            if washes == Washes::Released {
                note_wash();
            }
            let color = lerp_color(self.look.hover, self.look.press, press);
            // Whole device px: its edges stay sharp.
            let s = window.scale_factor();
            let whole = |v: Pixels| px((f32::from(v) * s).round() / s);
            let wash = match self.line {
                true => Bounds::new(
                    point(whole(bounds.center().x - px(LINE / 2.0)), bounds.top()),
                    size(whole(px(LINE)), bounds.size.height),
                ),
                false => bounds.inset(px(press.round() / s)),
            };
            window.paint_quad(
                fill(wash, color.opacity(hover))
                    .corner_radii(self.look.radii.clamp_radii_for_quad_size(wash.size)),
            );
        }
        if moving {
            window.request_animation_frame();
        }
        if self.live && washes == Washes::Live {
            react(hitbox, over, &glow, window);
        }
    }
}

/// The mouse is on `hitbox`, and in the window at all: GPUI keeps the mouse
/// where it last was when it leaves.
fn is_over(hitbox: &Hitbox, window: &Window) -> bool {
    window.is_window_hovered() && hitbox.is_hovered(window)
}

/// Draws the window again as the mouse comes onto `hitbox`, leaves it
/// (`over`: as drawn now), presses it or lets it go.
pub fn react(hitbox: &Hitbox, over: bool, glow: &Rc<RefCell<Glow>>, window: &mut Window) {
    let (at, held) = (hitbox.clone(), glow.clone());
    window.on_mouse_event(move |e: &MouseMoveEvent, phase, window, _| {
        if phase != DispatchPhase::Capture {
            return;
        }
        // Let go where this window didn't hear of it.
        let dropped = e.pressed_button.is_none() && held.borrow_mut().press(false);
        if dropped || at.is_hovered(window) != over {
            window.refresh();
        }
    });
    let (at, held) = (hitbox.clone(), glow.clone());
    window.on_mouse_event(move |e: &MouseDownEvent, phase, window, _| {
        if phase == DispatchPhase::Capture
            && e.button == MouseButton::Left
            && at.is_hovered(window)
            && held.borrow_mut().press(true)
        {
            window.refresh();
        }
    });
    let held = glow.clone();
    window.on_mouse_event(move |e: &MouseUpEvent, phase, window, _| {
        if phase == DispatchPhase::Capture
            && e.button == MouseButton::Left
            && held.borrow_mut().press(false)
        {
            window.refresh();
        }
    });
}

/// What `build` makes of how far something is on, 0 to 1, on its way to
/// `on`: a switch's knob, a marked choice. It is there at once when first
/// drawn.
pub fn follow(
    id: impl Into<ElementId>,
    on: bool,
    build: impl FnOnce(f32) -> AnyElement + 'static,
) -> Follow {
    Follow {
        id: id.into(),
        to: if on { 1.0 } else { 0.0 },
        build: Some(Box::new(build)),
    }
}

pub struct Follow {
    id: ElementId,
    to: f32,
    build: Option<Box<dyn FnOnce(f32) -> AnyElement>>,
}

impl IntoElement for Follow {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

impl Element for Follow {
    type RequestLayoutState = Option<AnyElement>;
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        Some(self.id.clone())
    }

    fn source_location(&self) -> Option<&'static Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        id: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Option<AnyElement>) {
        let now = super::now();
        let to = self.to;
        let (at, moving) = match id {
            Some(id) => window.with_element_state(id, |spring: Option<Spring>, _| {
                let mut spring = spring.unwrap_or_else(|| Spring::at_rest(to));
                spring.go(to, SWITCH, STRENGTH_EPS, now);
                (spring.shown(now, STRENGTH_EPS), spring)
            }),
            None => (to, false),
        };
        if moving {
            window.request_animation_frame();
        }
        let mut child = self.build.take().map(|build| build(at));
        let inner = child.as_mut().map(|c| c.request_layout(window, cx));
        let layout = inner.unwrap_or_else(|| window.request_layout(Style::default(), [], cx));
        (layout, child)
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        child: &mut Option<AnyElement>,
        window: &mut Window,
        cx: &mut App,
    ) {
        if let Some(child) = child {
            child.prepaint(window, cx);
        }
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        child: &mut Option<AnyElement>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        if let Some(child) = child {
            child.paint(window, cx);
        }
    }
}
