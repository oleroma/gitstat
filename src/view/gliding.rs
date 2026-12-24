//! The list of what is in flight as it moves: its rows glide to other places,
//! one passing the others over them, and new ones show once their room is
//! there. With the mouse over the list its rows keep their order, so that
//! none goes from under a click.

use super::{Mode, StatusView, settles};
use crate::motion::{self, Order, Shifts, held};
use gpui::{
    AnyElement, App, Bounds, Context, Element, ElementId, FlexDirection, GlobalElementId, Hsla,
    InspectorElementId, IntoElement, LayoutId, Pixels, Style, Window, fill, point, px, relative,
};
use std::cell::RefCell;
use std::collections::HashSet;
use std::hash::{DefaultHasher, Hash, Hasher};

/// A line of the list.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) enum Line {
    Heading,
    Row(String),
    /// What folds the rest.
    Rest,
    Problem,
    /// Where the list ends.
    End,
}

#[derive(Default)]
struct Moving {
    order: Order<String>,
    /// What was typed as it showed that order.
    filter: String,
    shifts: Shifts<Line>,
    /// Where the list was last painted, as far as it shows.
    at: Option<Bounds<Pixels>>,
    /// The views open that show it.
    views: usize,
}

impl Moving {
    fn forget(&mut self) {
        *self = Self {
            views: self.views,
            ..Self::default()
        };
    }
}

thread_local! {
    /// Of the panel's list, and the big window's: a flip draws either in the
    /// other's window, as it is.
    static LISTS: [RefCell<Moving>; 2] = Default::default();
}

fn with<T>(mode: Mode, f: impl FnOnce(&mut Moving) -> T) -> T {
    LISTS.with(|lists| f(&mut lists[mode as usize].borrow_mut()))
}

/// A view opened. Once it is closed, and no flip draws it any more, its list
/// is forgotten: the next one is there at once, in its own order.
pub(super) fn opened(mode: Mode, cx: &mut Context<StatusView>) {
    with(mode, |m| m.views += 1);
    cx.on_release(move |_, cx| {
        with(mode, |m| m.views = m.views.saturating_sub(1));
        crate::flip::when_still(cx, move |_| {
            with(mode, |m| {
                if m.views == 0 {
                    m.forget();
                }
            });
        });
    })
    .detach();
}

/// The lists take their own order again, also under the mouse.
pub(super) fn let_go() {
    for mode in [Mode::Panel, Mode::Window] {
        with(mode, |m| m.order = Order::default());
    }
}

/// The order to show the rows in that `is` theirs now, `aside` those set
/// aside and `filter` what is typed. Not `live`, a flip draws them as they
/// were.
pub(super) fn order(
    mode: Mode,
    is: Order<String>,
    aside: &HashSet<&str>,
    filter: &str,
    live: bool,
    window: &Window,
) -> Order<String> {
    with(mode, |m| {
        let mouse = window.mouse_position();
        let over = window.is_window_hovered() && m.at.is_some_and(|at| at.contains(&mouse));
        let order = match over && m.filter == filter || !live {
            true => held(&m.order, &is, |id| aside.contains(id.as_str())),
            false => is,
        };
        if live {
            m.order.clone_from(&order);
            filter.clone_into(&mut m.filter);
        }
        order
    })
}

/// The list of `lines`, one under another on `ground`.
pub(super) fn list(
    mode: Mode,
    lines: Vec<(Line, AnyElement)>,
    live: bool,
    ground: Hsla,
) -> Gliding {
    if live && lines.is_empty() {
        with(mode, Moving::forget);
    }
    Gliding {
        mode,
        lines,
        live,
        ground,
    }
}

pub(super) struct Gliding {
    mode: Mode,
    lines: Vec<(Line, AnyElement)>,
    live: bool,
    ground: Hsla,
}

/// A line where it shows now.
pub(super) struct Placed {
    index: usize,
    bounds: Bounds<Pixels>,
    strength: f32,
    /// It passes over the others, on a ground of its own.
    lifted: bool,
}

impl IntoElement for Gliding {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

impl Element for Gliding {
    type RequestLayoutState = Vec<LayoutId>;
    /// The lines in sight, in the order they are painted.
    type PrepaintState = Vec<Placed>;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Vec<LayoutId>) {
        let ids: Vec<LayoutId> = self
            .lines
            .iter_mut()
            .map(|(_, el)| el.request_layout(window, cx))
            .collect();
        let mut style = Style {
            display: gpui::Display::Flex,
            flex_direction: FlexDirection::Column,
            flex_shrink: 0.0,
            ..Default::default()
        };
        style.size.width = relative(1.0).into();
        (window.request_layout(style, ids.iter().copied(), cx), ids)
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        ids: &mut Vec<LayoutId>,
        window: &mut Window,
        cx: &mut App,
    ) -> Vec<Placed> {
        let s = window.scale_factor();
        let now = motion::now();
        let laid: Vec<Bounds<Pixels>> = ids.iter().map(|&id| window.layout_bounds(id)).collect();
        let down = |y: Pixels| (f32::from(y - bounds.top()) * s).round();
        let tops = laid.iter().map(|b| down(b.top()));
        let keys = self.lines.iter().map(|(line, _)| line.clone());
        let places: Vec<motion::Place<Line>> = keys
            .zip(tops)
            .chain([(Line::End, down(bounds.bottom()))])
            .map(|(key, at)| motion::Place {
                fixed: !matches!(key, Line::Row(_)),
                key,
                at,
                jump: 0.0,
            })
            .collect();
        let mut order = DefaultHasher::new();
        places.iter().for_each(|p| p.key.hash(&mut order));
        let sight = window.content_mask().bounds;
        let mut placed: Vec<(usize, Placed)> = with(self.mode, |m| {
            if self.live {
                m.shifts.settle(order.finish(), places, now);
            }
            let lines = self.lines.iter().zip(laid).enumerate();
            lines
                .map(|(index, ((line, _), mut bounds))| {
                    bounds.origin.y += px(m.shifts.of(line, now) as f32 / s);
                    // From 1: how far up it lies over the others.
                    let over = m.shifts.crossing().iter().position(|k| k == line);
                    let placed = Placed {
                        index,
                        bounds,
                        strength: m.shifts.strength(line),
                        lifted: over.is_some(),
                    };
                    (over.map_or(0, |i| i + 1), placed)
                })
                .filter(|(_, p)| p.strength > 0.0 && p.bounds.intersects(&sight))
                .collect()
        });
        placed.sort_by_key(|(over, _)| *over);
        for (_, p) in &placed {
            let by = p.bounds.origin.y - window.layout_bounds(ids[p.index]).origin.y;
            window.with_element_offset(point(px(0.0), by), |window| {
                self.lines[p.index].1.prepaint(window, cx);
            });
        }
        placed.into_iter().map(|(_, p)| p).collect()
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut Vec<LayoutId>,
        placed: &mut Vec<Placed>,
        window: &mut Window,
        cx: &mut App,
    ) {
        for p in placed {
            if p.lifted {
                window.paint_quad(fill(p.bounds, self.ground));
            }
            self.lines[p.index].1.paint(window, cx);
            if p.strength < 1.0 {
                let ground = self.ground.opacity(1.0 - p.strength);
                window.paint_quad(fill(p.bounds, ground));
            }
        }
        if !self.live {
            return;
        }
        let sight = bounds.intersect(&window.content_mask().bounds);
        let moving = with(self.mode, |m| {
            m.at = Some(sight);
            m.shifts.moving()
        });
        if moving {
            settles(self.mode);
            window.request_animation_frame();
        }
    }
}
