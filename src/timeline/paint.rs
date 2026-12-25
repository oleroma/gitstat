//! Painting a strip's tree: its lanes, dots and fades.

use super::*;

/// What of a strip's tree is painted.
#[derive(Clone, Copy)]
pub(super) enum Ink {
    /// All of it.
    Whole,
    /// Its tag and stash marks alone: what the flip fades with the panel
    /// while it draws the tree itself.
    Marks,
    /// All but those marks: the flip's own copy of the tree.
    Tree,
}

impl Ink {
    fn tree(self) -> bool {
        match self {
            Ink::Whole | Ink::Tree => true,
            Ink::Marks => false,
        }
    }

    fn marks(self) -> bool {
        match self {
            Ink::Whole | Ink::Marks => true,
            Ink::Tree => false,
        }
    }
}

/// A strip's tree as it is painted: scrolled `scroll` px, its dots grown
/// under the mouse, the one whose id was just copied, with uncommitted
/// changes or not, what of it, and laid out in time how far.
pub(super) struct StripPose<'a> {
    pub scroll: f32,
    pub grow: Grow,
    pub copied: Option<usize>,
    pub dirty: bool,
    pub ink: Ink,
    pub time: Option<(&'a chrono::Scale, f32)>,
}

/// Paints the visible part of a strip; returns where each painted dot is
/// and what it is, for hit-testing.
pub(super) fn paint_strip(
    bounds: Bounds<Pixels>,
    g: &RepoGraph,
    pose: StripPose,
    colors: &Colors,
    window: &mut Window,
) -> Vec<(Point<Pixels>, Dot)> {
    let StripPose {
        scroll,
        grow,
        copied,
        dirty,
        ink,
        time,
    } = pose;
    let (tree, marks) = (ink.tree(), ink.marks());
    let rows = g.layout.nodes.len();
    let left = f32::from(bounds.left());
    let right = f32::from(bounds.right());
    let s = window.scale_factor();
    let geo = StripGeo::new(bounds, g, scroll, dirty, s);
    // Where each commit goes laid out by the ruler.
    let xs = time.map(|(sc, _)| sc.row_xs(right, g));
    let time = xs.as_deref().zip(time.map(|(_, t)| t));
    let x = |row: f32| row_x(&geo, time, row);
    let y = |lane: f32| geo.y(lane);
    let at = |pos: graph::Pos| point(px(x(pos.row)), px(y(pos.lane)));
    let folded = |lane: f32| lane.round() as usize >= LANES;

    // Rows whose dots are in view, one step of slack each side.
    let (lo, hi) = match time {
        None => geo.rows(rows),
        // Laid out in time, rows needn't keep to their order: every row
        // whose dot is in view, or whose noodle may cross it.
        Some(_) => {
            let shown: Vec<usize> = (0..rows)
                .filter(|&r| {
                    let x = x(r as f32);
                    x >= left - STEP && x <= right + STEP
                })
                .collect();
            match (shown.first(), shown.last()) {
                (Some(&lo), Some(&hi)) => (lo.saturating_sub(1), (hi + 2).min(rows)),
                _ => {
                    // None in view: the rows either side of the view, so
                    // a noodle across it still shows.
                    let older = (0..rows).find(|&r| x(r as f32) < left).unwrap_or(rows);
                    (older.saturating_sub(1), older.min(rows))
                }
            }
        }
    };
    if lo >= hi && rows > 0 && lo >= rows {
        return Vec::new();
    }

    // Under everything, a soft band along each other worktree's line.
    for b in g
        .bands
        .iter()
        .filter(|b| tree && b.top < hi && b.bottom + 1 >= lo)
    {
        let color = colors.band(g, b, b.lane >= LANES);
        let yb = y(b.lane as f32);
        let r = BAND / 2.0;
        let x0 = x(b.top as f32);
        let x1 = if b.open { left - r } else { x(b.bottom as f32) };
        let x1 = x1.max(left - r);
        ink::line(window, (x1, yb), (x0, yb), BAND, color, None);
        ink::circle(window, (x0, yb), r, Some(color), None);
        if !b.open {
            ink::circle(window, (x1, yb), r, Some(color), None);
        }
    }

    let mut dots = Vec::with_capacity(hi.saturating_sub(lo) + 1);
    for e in g.layout.visible_edges(lo, hi).filter(|_| tree) {
        let base = if e.first {
            colors.node(g, e.child.0)
        } else {
            match e.parent {
                Some((row, _)) => colors.node(g, row),
                None => colors.node(g, e.child.0),
            }
        };
        for seg in e.segments(rows) {
            let (a, b) = match seg {
                Seg::Straight(a, b) | Seg::Curve(a, b) => (a, b),
            };
            let alpha = if folded(a.lane) || folded(b.lane) {
                0.35
            } else {
                0.8
            };
            let color = ink::over(base.opacity(alpha), colors.bg);
            let (pa, pb) = (at(a), at(b));
            let (pa, pb) = (
                (f32::from(pa.x), f32::from(pa.y)),
                (f32::from(pb.x), f32::from(pb.y)),
            );
            match seg {
                Seg::Straight(..) => ink::line(window, pa, pb, STROKE, color, None),
                Seg::Curve(..) => {
                    let c = graph::noodle(pa, pb, (-1.0, 0.0));
                    ink::cubic(window, c, STROKE, color, None);
                }
            }
        }
    }

    if dirty {
        let r = grow.radius(Dot::Wip, DOT + 0.5, DOT_HOVER);
        let (c, noodle) = wip_at(&geo, g, time, r);
        dots.push((point(px(c.0), px(c.1)), Dot::Wip));
        if let Some([from, to]) = noodle.filter(|_| tree) {
            // Joined to HEAD by a short dashed noodle.
            let [a, c1, c2, b] = graph::noodle(to, from, (-1.0, 0.0));
            ink::cubic(
                window,
                [b, c2, c1, a],
                1.0,
                ink::over(colors.unpushed.opacity(0.8), colors.bg),
                Some(ink::Dash { on: 2.0, off: 2.0 }),
            );
        }
        if tree {
            ink::circle(
                window,
                c,
                r,
                Some(colors.bg),
                Some((1.0, colors.unpushed, true)),
            );
        }
    }

    for row in lo..hi {
        let node = &g.layout.nodes[row];
        if time.is_some() {
            let cx = x(row as f32);
            if cx < left - STEP || cx > right + STEP {
                continue;
            }
        }
        let center = point(px(x(row as f32)), px(y(node.lane as f32)));
        dots.push((center, Dot::Commit(row)));
        let color = colors.node(g, row);
        let color = if node.lane >= LANES {
            color.opacity(0.5)
        } else {
            color
        };
        let id = &g.commits[row].id;
        let head = g.ctx.refs.is_head(id);
        // A new commit's dot grows into its place.
        let born = grow.born(row);
        let r = grow.radius(Dot::Commit(row), DOT, DOT_HOVER) * born;
        let c = (f32::from(center.x), f32::from(center.y));
        if copied == Some(row) && tree {
            // Its id just went to the clipboard.
            let ring = r + 3.0;
            ink::circle(window, c, ring, None, Some((1.0, colors.head, false)));
        }
        if !tree || born <= 0.0 {
        } else if head {
            ink::circle(
                window,
                c,
                r + 3.0 * born,
                Some(colors.head.opacity(0.22)),
                None,
            );
            ink::circle(window, c, r, Some(colors.head), None);
        } else if node.class == Class::Unpulled || node.merge {
            // Merges and not-yet-pulled commits are rings; a merge's is smaller.
            // Filled with the background, so the noodles under it don't
            // show through the ring.
            let r = if node.merge { r - 0.5 } else { r };
            let ring = (1.5 * born, color, false);
            ink::circle(window, c, r, Some(colors.bg), Some(ring));
        } else {
            ink::circle(window, c, r, Some(color), None);
        }
        if !marks || born <= 0.0 {
            continue;
        }
        let shown = if head { colors.head } else { color };
        alive::glow(window, c, r, shown, grow.glow(row, id));
        if g.ctx.refs.at(id).iter().any(|r| matches!(r, Ref::Tag(_))) {
            diamond(
                point(center.x, center.y - px(r + 4.0)),
                2.5 * born,
                color,
                window,
            );
        }
        if g.stashes_at(row).next().is_some() {
            stash(
                center,
                r,
                ink::over(colors.stash.opacity(0.8), colors.bg),
                colors.stash,
                window,
            );
        }
    }
    dots
}

/// How far back a strip `width` px wide scrolls: until its oldest
/// commit is at its left end, once its whole history is read; until then
/// on, for more to load. Uncommitted changes (`dirty`) take a step of
/// their own.
pub(super) fn scroll_max(g: &RepoGraph, width: f32, dirty: bool) -> f32 {
    let wip = if dirty { STEP } else { 0.0 };
    let full = ((g.commits.len() as f32 - 1.0) * STEP + wip).max(0.0);
    if g.end {
        (full - (width - 2.0 * PAD).max(0.0)).max(0.0)
    } else {
        full
    }
}

/// Where row `row`'s dot goes along a strip whose right end is at
/// `right`: its even step, or `t` of the way from there to its commit's
/// time on the ruler `time` gives. Rows past the loaded ones (an open
/// noodle's end) lie past the oldest, a step apart.
pub(super) fn row_x(geo: &StripGeo, time: Option<(&[f32], f32)>, row: f32) -> f32 {
    let even = geo.x(row);
    let Some((xs, t)) = time.filter(|(_, t)| *t > 0.0) else {
        return even;
    };
    let n = xs.len();
    let r = row.max(0.0) as usize;
    let at = if r < n {
        xs[r]
    } else if let Some(last) = xs.last() {
        last - STEP * (r + 1 - n) as f32
    } else {
        even
    };
    ink::pos(geo.s, even + (at - even) * t, STROKE)
}

/// The work-in-progress dot and its noodle, as `StripGeo::wip` places
/// them, moved with HEAD when the strip is laid out in time.
pub(super) fn wip_at(geo: &StripGeo, g: &RepoGraph, time: Option<(&[f32], f32)>, r: f32) -> Wip {
    let (c, noodle) = geo.wip(g, r);
    if time.is_none() {
        return (c, noodle);
    }
    let head = g
        .head_row
        .filter(|&row| row < g.layout.nodes.len())
        .unwrap_or(0) as f32;
    let dx = row_x(geo, time, head) - geo.x(head);
    (
        (c.0 + dx, c.1),
        noodle.map(|[a, b]| [(a.0 + dx, a.1), (b.0 + dx, b.1)]),
    )
}

/// A hollow square for the stashes made on the commit at `base`, newer than
/// it so to its right, joined to it by a dotted noodle.
/// `line` is `color` laid over the background, for the dotted noodle.
pub(super) fn stash(base: Point<Pixels>, r: f32, line: Hsla, color: Hsla, window: &mut Window) {
    let s = 2.5;
    let at = point(base.x + px(STEP * 0.6), base.y + px(r + 5.0));
    let c = graph::noodle(
        (f32::from(at.x) - s, f32::from(at.y)),
        (f32::from(base.x), f32::from(base.y) + r),
        (-1.0, 0.0),
    );
    ink::cubic(window, c, 1.0, line, Some(ink::Dash { on: 1.0, off: 1.5 }));
    window.paint_quad(outline(
        Bounds::new(
            point(at.x - px(s), at.y - px(s)),
            size(px(2.0 * s), px(2.0 * s)),
        ),
        color,
        BorderStyle::Solid,
    ));
}

pub(super) fn diamond(c: Point<Pixels>, r: f32, color: Hsla, window: &mut Window) {
    let mut path = PathBuilder::fill();
    path.move_to(point(c.x, c.y - px(r)));
    path.line_to(point(c.x + px(r), c.y));
    path.line_to(point(c.x, c.y + px(r)));
    path.line_to(point(c.x - px(r), c.y));
    path.close();
    if let Ok(path) = path.build() {
        window.paint_path(path, color);
    }
}

/// A strip's tree at rest, for the flip: exactly as the panel draws it
/// with its newest commits home and nothing hovered, without the fade at
/// its tail and the tag and stash marks, which are the panel's own.
/// `bounds` are the strip's graph box, logical px.
pub(super) fn paint_strip_tree(
    bounds: Bounds<Pixels>,
    g: &RepoGraph,
    dirty: bool,
    colors: &Colors,
    window: &mut Window,
) {
    let mask = Bounds::new(
        point(bounds.left(), bounds.top() - px(BLEED)),
        size(bounds.size.width, bounds.size.height + px(2.0 * BLEED)),
    );
    window.with_content_mask(Some(ContentMask { bounds: mask }), |window| {
        let pose = StripPose {
            scroll: 0.0,
            grow: Grow::default(),
            copied: None,
            dirty,
            ink: Ink::Tree,
            time: None,
        };
        paint_strip(bounds, g, pose, colors, window);
    });
}

/// How much of a strip lies past each end, 0 to 1 (1 a fade's width or
/// more): older commits past its left end, newer ones past its right. An
/// end the tree has room to show whole gets no fade.
pub(super) fn strip_hidden(
    bounds: Bounds<Pixels>,
    g: &RepoGraph,
    scroll: f32,
    dirty: bool,
    time: Option<(&chrono::Scale, f32)>,
    window: &Window,
) -> (f32, f32) {
    let rows = g.layout.nodes.len();
    if rows == 0 {
        return (0.0, 0.0);
    }
    let geo = StripGeo::new(bounds, g, scroll, dirty, window.scale_factor());
    let (left, right) = (f32::from(bounds.left()), f32::from(bounds.right()));
    // Where each commit goes laid out by the ruler.
    let xs = time.map(|(sc, _)| sc.row_xs(right, g));
    let time = xs.as_deref().zip(time.map(|(_, t)| t));
    let x = |row: f32| row_x(&geo, time, row);
    // Laid out in time, the oldest and newest needn't be the last and
    // first rows.
    let (oldest, newest) = match time {
        None => (x((rows - 1) as f32), x(0.0)),
        Some(_) => (0..rows)
            .map(|r| x(r as f32))
            .fold((f32::INFINITY, f32::NEG_INFINITY), |(lo, hi), x| {
                (lo.min(x), hi.max(x))
            }),
    };
    // Shown whole, the oldest dot sits PAD in from the left end; older
    // history still to load is past it.
    let older = if g.end {
        ((left + PAD - oldest) / FADE).clamp(0.0, 1.0)
    } else {
        1.0
    };
    let newest = if dirty {
        wip_at(&geo, g, time, DOT).0.0.max(newest)
    } else {
        newest
    };
    let newer = ((newest - (right - PAD)) / FADE).clamp(0.0, 1.0);
    (older, newer)
}

/// Fades the tree into the background at each end it runs on past, as
/// strongly as `(start, end)` say: its left and right ends, or `down` its
/// top and bottom.
pub(super) fn fade(bounds: Bounds<Pixels>, bg: Hsla, ends: (f32, f32), window: &mut Window) {
    fade_ends(bounds, bg, ends, false, window);
}

pub(super) fn fade_ends(
    bounds: Bounds<Pixels>,
    bg: Hsla,
    (start, end): (f32, f32),
    down: bool,
    window: &mut Window,
) {
    let long = if down {
        bounds.size.height
    } else {
        bounds.size.width
    };
    let w = px(FADE.min(f32::from(long) / 2.0));
    // Along the tree: from its start towards its end.
    let (angle, band, far) = if down {
        (
            180.,
            size(bounds.size.width, w),
            point(bounds.left(), bounds.bottom() - w),
        )
    } else {
        (
            90.,
            size(w, bounds.size.height),
            point(bounds.right() - w, bounds.top()),
        )
    };
    if start > 0.0 {
        window.paint_quad(fill(
            Bounds::new(bounds.origin, band),
            linear_gradient(
                angle,
                linear_color_stop(bg.opacity(start), 0.),
                linear_color_stop(bg.opacity(0.), 1.),
            ),
        ));
    }
    if end > 0.0 {
        window.paint_quad(fill(
            Bounds::new(far, band),
            linear_gradient(
                angle,
                linear_color_stop(bg.opacity(0.), 0.),
                linear_color_stop(bg.opacity(end), 1.),
            ),
        ));
    }
}
