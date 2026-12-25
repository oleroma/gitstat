//! Painting a column: its body, ends, rows, and the mouse and wheel on it.

use super::*;
use crate::motion::Washes;
use crate::timeline::alive;

/// A column that is wholly its health: still read again when its repo
/// changes, for the health's branches and activity.
pub(super) fn column_health_body(
    index: usize,
    shown: Entity<Timelines>,
    shown_path: PathBuf,
    health_view: Option<impl IntoElement>,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(("column-body", index))
        .relative()
        .size_full()
        .overflow_hidden()
        .child(
            canvas(
                move |_, _, cx| shown.update(cx, |t, cx| t.shown(&shown_path, cx)),
                |_, _, _, _| {},
            )
            .absolute()
            .inset_0(),
        )
        .children(health_view)
}

/// What a column says while its history is not read: being read, or
/// unreadable.
pub(super) fn reading(unreadable: bool, p: &Palette) -> gpui::Div {
    div()
        .p_4()
        .text_sm()
        .text_color(p.muted)
        .child(if unreadable {
            "History unreadable"
        } else {
            "Reading history…"
        })
}

/// Where each row of `g` in view ends, for the lines between them: in
/// time, the rows in `in_view`; in rows, from `top` down to `tall_px`.
pub(super) fn row_bottoms(
    geo: &Geometry,
    g: &RepoGraph,
    in_view: &std::ops::Range<usize>,
    top: f32,
    tall_px: f32,
) -> Vec<f32> {
    if geo.time.is_some() {
        let last = geo.pos(g.commits.len().saturating_sub(1)) as usize;
        let from = (geo.pos(in_view.start.min(g.commits.len().saturating_sub(1))) as usize)
            .saturating_sub(1);
        let to =
            (geo.pos(in_view.end.min(g.commits.len()).saturating_sub(1)) as usize + 1).min(last);
        return (from..=to).map(|pos| geo.bottom(pos)).collect();
    }
    let mut bottoms = Vec::new();
    let mut pos = top.floor().max(0.0) as usize;
    loop {
        let y = geo.bottom(pos);
        if y > tall_px {
            return bottoms;
        }
        bottoms.push(y);
        pos += 1;
    }
}

/// Over the rows and their words, a fade at each end the column runs on
/// past: none at an end it shows whole. `span`: how far down its last row
/// ends, and whether that is the oldest commit; `first_top`, where its
/// first row starts.
pub(super) fn column_ends(span: Option<(f32, bool)>, first_top: f32, surface: Hsla) -> AnyElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let Some((bottom, end)) = span else {
                return;
            };
            // What shows of the body: laid out in time, it is lifted
            // behind the column's header, which cuts it off.
            let seen = bounds.intersect(&window.content_mask().bounds);
            if seen.is_empty() {
                return;
            }
            let top = f32::from(seen.top() - bounds.top());
            let h = f32::from(seen.bottom() - bounds.top());
            let above = ((top - first_top) / super::super::FADE).clamp(0.0, 1.0);
            let below = if end {
                ((bottom - h) / super::super::FADE).clamp(0.0, 1.0)
            } else {
                1.0
            };
            super::super::fade_ends(seen, surface, (above, below), true, window);
        },
    )
    .absolute()
    .inset_0()
    .into_any_element()
}

/// The wheel on a column's body. Sideways and Shift+wheel move the table;
/// up and down the column. In time every column goes through time
/// together; Ctrl+wheel zooms about the mouse.
pub(super) fn column_wheel(
    entity: Entity<Timelines>,
    path: PathBuf,
) -> impl Fn(&ScrollWheelEvent, &mut Window, &mut App) + 'static {
    move |e: &ScrollWheelEvent, _: &mut Window, cx: &mut App| {
        let d = e.delta.pixel_delta(px(ROW));
        let (x, y) = (f32::from(d.x), f32::from(d.y));
        if e.modifiers.shift || x.abs() > y.abs() {
            return;
        }
        cx.stop_propagation();
        let step = crate::motion::step_of(e);
        entity.update(cx, |t, cx| {
            if !t.table_on() {
                t.scroll_column_px(&path, -y, ScrollBy::Wheel(step), cx)
            } else if e.modifiers.control && t.layout(Axis::Table).is_some() {
                t.flip_stack(&path, e.position.y, y, cx)
            } else if e.modifiers.control {
                t.table_zoom(y / ROW, e.position.y, cx)
            } else {
                t.table_scroll(-y, cx)
            }
        });
    }
}

/// The dot nearest the mouse of those whose rows it is on: a column's rows
/// are hit across their whole width and height, text too, and in time
/// rows run into one another.
pub(super) fn row_at(dots: &[RowHit], pos: Point<Pixels>) -> Option<(Point<Pixels>, Dot)> {
    let y = f32::from(pos.y);
    dots.iter()
        .filter(|&&(_, _, top, bottom)| y >= top && y < bottom)
        .min_by(|a, b| {
            let d = |h: &&RowHit| (f32::from(h.0.y) - y).abs();
            d(a).total_cmp(&d(b))
        })
        .map(|&(at, dot, _, _)| (at, dot))
}

/// The commit row under the mouse, if any.
pub(super) fn commit_at(dots: &[RowHit], pos: Point<Pixels>) -> Option<usize> {
    match row_at(dots, pos) {
        Some((_, Dot::Commit(row))) => Some(row),
        _ => None,
    }
}

/// What a column's canvas paints, and what its mouse handlers need.
pub(super) struct ColumnPaint {
    pub(super) graph: Option<Arc<RepoGraph>>,
    pub(super) moving: bool,
    pub(super) tree: TreeBy,
    pub(super) guides: Arc<Vec<(f32, f32)>>,
    pub(super) time_e: f32,
    pub(super) colors: Colors,
    /// The rows lit under the mouse, by position, and how strongly.
    pub(super) lit: Vec<(f32, f32)>,
    pub(super) lit_color: Hsla,
    pub(super) geo: Geometry,
    pub(super) grow: Grow,
    pub(super) copied: Option<usize>,
    pub(super) entity: Entity<Timelines>,
    pub(super) path: PathBuf,
    /// Rows whose card shows: the mouse brings up no card over them.
    pub(super) quiet: Vec<usize>,
    pub(super) dirty: bool,
}

impl ColumnPaint {
    /// The canvas that paints it; while it shows, its rows' stats load
    /// (side by side, only those on the stacks' tops, `faces`).
    pub(super) fn into_canvas(
        self,
        shown: Entity<Timelines>,
        faces: Option<Arc<Vec<usize>>>,
    ) -> AnyElement {
        let paint_geo = self.geo.clone();
        let shown_path = self.path.clone();
        canvas(
            move |bounds, window, cx| {
                if window.content_mask().bounds.intersects(&bounds) {
                    let rows = paint_geo.rows_in(bounds.size.height);
                    shown.update(cx, |t, cx| {
                        t.shown(&shown_path, cx);
                        // Side by side only what shows on the stacks' tops
                        // is read, not all they hold.
                        let rows: Vec<usize> = match &faces {
                            Some(f) => f.iter().copied().filter(|r| rows.contains(r)).collect(),
                            None => rows.collect(),
                        };
                        match &faces {
                            // Their cards show their messages too.
                            Some(_) => t.want_cards(&shown_path, &rows, cx),
                            None => t.want_stats(&shown_path, &rows, cx),
                        }
                    });
                }
                window.insert_hitbox(bounds, HitboxBehavior::Normal)
            },
            move |bounds, hitbox, window, cx| self.paint(bounds, hitbox, window, cx),
        )
        .absolute()
        .inset_0()
        .into_any_element()
    }

    pub(super) fn paint(
        self,
        bounds: Bounds<Pixels>,
        hitbox: Hitbox,
        window: &mut Window,
        cx: &App,
    ) {
        let Some(g) = self.graph else { return };
        if self.moving {
            window.request_animation_frame();
        }
        if self.tree == TreeBy::Flip {
            // The flip draws the tree: here only what glows on it.
            window.with_content_mask(Some(ContentMask { bounds }), |window| {
                paint_halos(bounds, &g, &self.geo, &self.grow, &self.colors, window);
            });
            return;
        }
        // Gone before a flip out of the window starts.
        if self.lit.iter().any(|(_, k)| *k > 0.0)
            && crate::flip::washes(window, cx) == Washes::Released
        {
            crate::motion::note_wash();
        }
        let dots = window.with_content_mask(Some(ContentMask { bounds }), |window| {
            // From line to line, which lie at a px's start.
            let s = window.scale_factor();
            let line = |y: f32| bounds.top() + px((y * s).floor() / s);
            for &(pos, k) in &self.lit {
                let top = self.geo.row_top(pos);
                let (top, bottom) = (line(top), line(top + self.geo.height(pos as usize)));
                let band =
                    Bounds::from_corners(point(bounds.left(), top), point(bounds.right(), bottom));
                window.paint_quad(gpui::fill(band, self.lit_color.opacity(k)));
            }
            table_ruler::paint_guides(bounds, &self.guides, self.time_e, &self.colors, window);
            paint_column(
                bounds,
                &g,
                &self.geo,
                self.grow,
                self.copied,
                &self.colors,
                window,
            )
        });
        let pointer = Rc::new(ColumnPointer {
            entity: self.entity,
            path: self.path,
            dots,
            hitbox,
            geo: self.geo,
            quiet: self.quiet,
            dirty: self.dirty,
        });
        let on_right = pointer.clone();
        window.on_mouse_event(move |e: &MouseDownEvent, phase, window, cx| {
            if phase == DispatchPhase::Bubble && e.button == MouseButton::Right {
                on_right.right_down(e, window, cx);
            }
        });
        let on_move = pointer.clone();
        window.on_mouse_event(move |e: &MouseMoveEvent, phase, window, cx| {
            if phase == DispatchPhase::Bubble {
                on_move.moved(e, window, cx);
            }
        });
        window.on_mouse_event(move |e: &MouseDownEvent, phase, window, cx| {
            if phase == DispatchPhase::Bubble && e.button == MouseButton::Left {
                pointer.left_down(e, window, cx);
            }
        });
    }
}

/// A painted column's mouse handlers.
pub(super) struct ColumnPointer {
    pub(super) entity: Entity<Timelines>,
    pub(super) path: PathBuf,
    pub(super) dots: Vec<RowHit>,
    pub(super) hitbox: Hitbox,
    pub(super) geo: Geometry,
    pub(super) quiet: Vec<usize>,
    pub(super) dirty: bool,
}

impl ColumnPointer {
    /// A right click opens a stack's top commit whole over the column (in
    /// rows or in time, the commit under the mouse), or closes the one
    /// open.
    pub(super) fn right_down(&self, e: &MouseDownEvent, window: &mut Window, cx: &mut App) {
        if !self.hitbox.is_hovered(window) {
            return;
        }
        let row = commit_at(&self.dots, e.position);
        let y = f32::from(e.position.y);
        let path = &self.path;
        self.entity.update(cx, |t, cx| {
            let ids = if t.layout(Axis::Table).is_some() {
                t.stack_ids(path, y)
            } else {
                row.and_then(|r| t.commit_id(path, r)).map(|id| vec![id])
            };
            if let Some(ids) = ids {
                t.toggle_maxed(path, ids, cx);
            }
        });
    }

    /// Hovers the dot whose row is under the mouse. Rows open to show all
    /// a card would: no card here.
    pub(super) fn moved(&self, e: &MouseMoveEvent, window: &mut Window, cx: &mut App) {
        let found = self
            .hitbox
            .is_hovered(window)
            .then(|| row_at(&self.dots, e.position))
            .flatten()
            // An open cell shows all its card would.
            .filter(|&(_, dot)| match dot {
                Dot::Commit(row) => !self.quiet.contains(&(self.geo.pos(row) as usize)),
                Dot::Wip => true,
            })
            .map(|(at, dot)| Hover {
                repo: self.path.clone(),
                dot,
                at,
                above: at.y > window.viewport_size().height / 2.0,
                dirty: self.dirty,
                window: crate::win::hwnd(window),
                card: false,
            });
        self.entity
            .update(cx, |t, cx| t.hover_at(&self.path, e.position, found, cx));
    }

    /// A click opens or closes the row (with Ctrl, the one commit, whole)
    /// as the button goes up where it went down; a press that moves grabs
    /// the table. Each click of a double click is a click of its own.
    pub(super) fn left_down(&self, e: &MouseDownEvent, window: &mut Window, cx: &mut App) {
        if !self.hitbox.is_hovered(window) {
            return;
        }
        let row = commit_at(&self.dots, e.position);
        self.entity.update(cx, |t, _| t.press(&self.path, row, e));
    }
}

/// A painted dot: its centre, and the top and bottom of its row, window px.
pub(super) type RowHit = (Point<Pixels>, Dot, f32, f32);

/// Paints the visible part of a column; returns each painted dot's centre
/// and its row's span.
pub(super) fn paint_column(
    bounds: Bounds<Pixels>,
    g: &RepoGraph,
    geo: &Geometry,
    grow: Grow,
    copied: Option<usize>,
    colors: &Colors,
    window: &mut Window,
) -> Vec<RowHit> {
    let rows = g.layout.nodes.len();
    let s = window.scale_factor();
    let (ox, oy) = (f32::from(bounds.left()), f32::from(bounds.top()));
    let at = |row: f32, lane: f32| {
        let (x, y) = geo.at(s, (ox, oy), rows, row, lane);
        point(px(x), px(y))
    };
    let folded = |lane: f32| lane.round() as usize >= LANES;
    let span = geo.rows_in(bounds.size.height);
    let (lo, hi) = (span.start.saturating_sub(1), (span.end + 1).min(rows));

    // Under everything, a soft band along each other worktree's line.
    let bottom = oy + f32::from(bounds.size.height);
    for b in g.bands.iter().filter(|b| b.top < hi && b.bottom + 1 >= lo) {
        let color = colors.band(g, b, b.lane >= LANES);
        let r = BAND / 2.0;
        let top = at(b.top as f32, b.lane as f32);
        let (xb, y0) = (f32::from(top.x), f32::from(top.y));
        let y1 = if b.open {
            bottom + r
        } else {
            f32::from(at(b.bottom as f32, b.lane as f32).y)
        };
        let y1 = y1.min(bottom + r);
        ink::line(window, (xb, y0), (xb, y1), BAND, color, None);
        ink::circle(window, (xb, y0), r, Some(color), None);
        if !b.open {
            ink::circle(window, (xb, y1), r, Some(color), None);
        }
    }

    let mut dots = Vec::new();
    for e in g.layout.visible_edges(lo, hi) {
        let base = if e.first {
            colors.node(g, e.child.0)
        } else {
            match e.parent {
                Some((row, _)) => colors.node(g, row),
                None => colors.node(g, e.child.0),
            }
        };
        for seg in e.segments(rows) {
            let (a, b, curve) = match seg {
                Seg::Straight(a, b) => (a, b, false),
                Seg::Curve(a, b) => (a, b, true),
            };
            let alpha = if folded(a.lane) || folded(b.lane) {
                0.35
            } else {
                0.85
            };
            let color = ink::over(base.opacity(alpha), colors.bg);
            let (pa, pb) = (at(a.row, a.lane), at(b.row, b.lane));
            let (pa, pb) = (
                (f32::from(pa.x), f32::from(pa.y)),
                (f32::from(pb.x), f32::from(pb.y)),
            );
            if curve {
                let start = bend_start(s, pa, pb);
                if start != pa {
                    ink::line(window, pa, start, STROKE, color, None);
                }
                let c = graph::noodle(start, pb, (0.0, 1.0));
                ink::cubic(window, c, STROKE, color, None);
            } else {
                ink::line(window, pa, pb, STROKE, color, None);
            }
        }
    }

    if geo.dirty {
        let center = point(
            px(ink::pos(s, ox + geo.x(geo.wip_lane), STROKE)),
            px(ink::pos(s, oy + geo.y(geo.wip_pos), STROKE)),
        );
        let top = oy + geo.row_top(geo.wip_pos);
        dots.push((
            center,
            Dot::Wip,
            top,
            top + geo.height(geo.wip_pos as usize),
        ));
        let r = grow.radius(Dot::Wip, DOT, DOT_HOVER);
        if let Some(h) = geo.head {
            let to = at(h as f32, g.layout.nodes[h].lane as f32);
            let from = (f32::from(center.x), f32::from(center.y) + r);
            let to = (f32::from(to.x), f32::from(to.y) - DOT);
            ink::cubic(
                window,
                graph::noodle(from, to, (0.0, 1.0)),
                1.0,
                ink::over(colors.unpushed.opacity(0.8), colors.bg),
                Some(ink::Dash { on: 2.0, off: 2.0 }),
            );
        }
        let c = (f32::from(center.x), f32::from(center.y));
        ink::circle(
            window,
            c,
            r,
            Some(colors.bg),
            Some((1.0, colors.unpushed, true)),
        );
    }

    for row in lo..hi {
        let node = &g.layout.nodes[row];
        let center = at(row as f32, node.lane as f32);
        let pos = geo.pos(row);
        let top = oy + geo.row_top(pos);
        dots.push((
            center,
            Dot::Commit(row),
            top,
            top + geo.height(pos as usize),
        ));
        let color = colors.node(g, row);
        let color = if node.lane >= LANES {
            color.opacity(0.5)
        } else {
            color
        };
        let head = g.ctx.refs.is_head(&g.commits[row].id);
        // A new commit's dot grows into its place.
        let born = grow.born(row);
        let r = grow.radius(Dot::Commit(row), DOT, DOT_HOVER) * born;
        let c = (f32::from(center.x), f32::from(center.y));
        if copied == Some(row) {
            let ring = r + 3.0;
            ink::circle(window, c, ring, None, Some((1.0, colors.head, false)));
        }
        if born <= 0.0 {
            continue;
        }
        if head {
            ink::circle(
                window,
                c,
                r + 3.5 * born,
                Some(colors.head.opacity(0.22)),
                None,
            );
            ink::circle(window, c, r, Some(colors.head), None);
        } else if node.class == Class::Unpulled || node.merge {
            let r = if node.merge { r - 0.5 } else { r };
            let ring = (1.75 * born, color, false);
            ink::circle(window, c, r, Some(colors.bg), Some(ring));
        } else {
            ink::circle(window, c, r, Some(color), None);
        }
        let shown = if head { colors.head } else { color };
        let glow = grow.glow(row, &g.commits[row].id);
        alive::glow(window, c, r, shown, glow);
    }
    dots
}

/// The halos alone, where [`paint_column`] puts them.
fn paint_halos(
    bounds: Bounds<Pixels>,
    g: &RepoGraph,
    geo: &Geometry,
    grow: &Grow,
    colors: &Colors,
    window: &mut Window,
) {
    let rows = g.layout.nodes.len();
    let s = window.scale_factor();
    let o = (f32::from(bounds.left()), f32::from(bounds.top()));
    let span = geo.rows_in(bounds.size.height);
    for row in span.start.saturating_sub(1)..(span.end + 1).min(rows) {
        let id = &g.commits[row].id;
        let glow = grow.glow(row, id);
        if glow.0 <= 0.0 {
            continue;
        }
        let lane = g.layout.nodes[row].lane;
        let color = match (g.ctx.refs.is_head(id), lane >= LANES) {
            (true, _) => colors.head,
            (false, true) => colors.node(g, row).opacity(0.5),
            (false, false) => colors.node(g, row),
        };
        let c = geo.at(s, o, rows, row as f32, lane as f32);
        alive::glow(window, c, DOT, color, glow);
    }
}
