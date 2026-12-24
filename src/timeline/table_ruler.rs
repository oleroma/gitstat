//! The big window's table laid out in time: the ruler at its left, down
//! which every column's commits sit where their times are, so commits
//! made together line up across the table. It is the panel's chronology
//! turned upright (newest at the top) and shares its ruler: the same
//! zoom, pan, timeline and side by side levels.

use super::chrono::{
    self, Axis, Scale, SlotRow, Slots, TABLE_HEAD, TABLE_RULER, offset_at, slot_words, table_y,
    tiers, unit,
};
use super::{Colors, Timelines, ink, progress};
use crate::scene::text::{self, Align, Look};
use crate::view::Palette;
use gpui::{
    AnyElement, App, Bounds, ContentMask, DispatchPhase, Entity, HitboxBehavior, Hsla,
    InteractiveElement, IntoElement, MouseMoveEvent, ParentElement, Pixels, ScrollWheelEvent,
    StatefulInteractiveElement, Styled, Window, canvas, div, fill, point, px, size,
};
use std::sync::Arc;
use std::time::Instant;

/// Px between the ruler's fine ticks, at least.
const TICK_GAP: f32 = 30.0;

/// The ruler's marks down the table, logical px from its top: the coarse
/// ones (each day, month or year, or where a slot's span changes side by
/// side) and the fine ones, each with its words, and how strongly each
/// layout shows as one gives way to the other.
pub(super) struct Marks {
    pub coarse: Vec<(f32, String, f32)>,
    pub fine: Vec<(f32, String, f32)>,
    pub weekends: Vec<(f32, f32, f32)>,
    /// Side by side, the rows of stacks: each one's words beside it.
    pub rows: Vec<RowMark>,
    /// Side by side, each open row's band over the rows it opened into.
    pub bands: Vec<BandMark>,
}

/// An open row of stacks on the ruler: it has no row of its own, its
/// rows lie in its stead between `top` and `bottom`, its name at their
/// head and a bar beside them, set in by how deep it is.
pub(super) struct BandMark {
    pub top: f32,
    pub bottom: f32,
    pub words: String,
    pub depth: u8,
    pub level: chrono::Level,
    pub key: (chrono::Level, i64),
}

/// A row of stacks' words on the ruler: where its middle is, how deep
/// in the stacks over it, whether it opens (and is open), and how
/// strongly it shows.
pub(super) struct RowMark {
    pub y: f32,
    pub words: String,
    /// Over the newest row of a day (or month, or year), and over the
    /// topmost in view, that span's words.
    pub span: Option<String>,
    pub depth: f32,
    pub open: Option<bool>,
    pub k: f32,
    /// Its scale, which shades it: the finer the darker.
    pub level: chrono::Level,
    /// Its level and start, for the mouse to light it.
    pub key: (chrono::Level, i64),
}

/// The marks of the ruler on `s`, `len` px long, for a table `height` px
/// tall (local time `offset_at` seconds ahead of UTC at a moment).
pub(super) fn marks(s: &Scale, len: f32, height: f32, offset_at: fn(f64) -> i64) -> Marks {
    let mut m = Marks {
        coarse: Vec::new(),
        fine: Vec::new(),
        weekends: Vec::new(),
        rows: Vec::new(),
        bands: Vec::new(),
    };
    if len <= 0.0 {
        return m;
    }
    let y_of = |time: f64| table_y(s, len, time);
    let slotted = s.slotted();
    // In time.
    let k = 1.0 - slotted;
    if k > 0.0 {
        let from = chrono::table_time(s, len, height + 40.0);
        let to = chrono::table_time(s, len, TABLE_HEAD - 40.0);
        let (from, to) = (from.min(to), from.max(to));
        let offset = offset_at((from + to) / 2.0);
        let (fine, coarse) = tiers(unit(s.spp, TICK_GAP), from, to, offset);
        m.fine
            .extend(fine.into_iter().map(|(t, w)| (y_of(t as f64), w, k)));
        m.coarse
            .extend(coarse.into_iter().map(|(t, w)| (y_of(t as f64), w, k)));
        // Weekends, while a day is tall enough to see.
        if s.spp * 20.0 < 86_400.0 {
            let first = (from.floor() as i64 + offset).div_euclid(86_400);
            let last = (to.ceil() as i64 + offset).div_euclid(86_400);
            for day in first..=last.min(first + 400) {
                if matches!(chrono::weekday(day), 0 | 6) {
                    let a = y_of(((day + 1) * 86_400 - offset) as f64);
                    let b = y_of((day * 86_400 - offset) as f64);
                    m.weekends.push((a.min(b), a.max(b), k));
                }
            }
        }
    }
    // Side by side: a tick at each slot, and where the day (or month, or
    // year) changes, a coarse mark.
    let slots = s
        .slots
        .clone()
        .or_else(|| s.was.as_ref().and_then(|w| w.slots.clone()));
    if let Some(slots) = slots.filter(|_| slotted > 0.0) {
        if slots.rows.is_empty() {
            return m;
        }
        rows(s, len, height, offset_at, &slots, slotted, &mut m);
    }
    // The oldest first, as in time: the next newer one is above each.
    m.coarse.sort_by(|a, b| b.0.total_cmp(&a.0));
    m
}

/// The rows of stacks side by side on `slots`, and those of the layout
/// it is changing from that it no longer has (going back into the row
/// that holds them): each one's words. At the top level, where the day
/// (or month, or year) changes, a coarse mark across, and the span's
/// words over its newest row, and over the topmost row in view.
fn rows(
    s: &Scale,
    len: f32,
    height: f32,
    offset_at: fn(f64) -> i64,
    slots: &Slots,
    slotted: f32,
    m: &mut Marks,
) {
    let reach = s.slot * 2.0;
    let seen = |y: f32| (TABLE_HEAD - reach..height + reach).contains(&y);
    // A stack opening or closing: the rows coming out of it or going back
    // in, and how far.
    let toggled = s
        .was
        .as_ref()
        .filter(|w| w.e < 1.0)
        .and_then(|w| Some((w.slots.as_ref()?, w.e)))
        .filter(|(was, _)| was.level == slots.level);
    let mut shown: Vec<(f32, &SlotRow, f32)> = Vec::new();
    let near = s.rows_near(
        slots,
        len,
        TABLE_HEAD + len - (height + reach),
        TABLE_HEAD + len - (TABLE_HEAD - reach),
    );
    for r in &slots.rows[near] {
        if r.open {
            continue;
        }
        let y = s.row_y(len, r);
        if !seen(y) {
            continue;
        }
        // A row's depth eases too, as it comes out of its stack.
        let depth = match toggled {
            Some((was, e)) if !was.place.contains_key(&(r.level, r.start.to_bits())) => {
                (r.depth as f32 - 1.0).max(0.0) + e
            }
            _ => r.depth as f32,
        };
        shown.push((y, r, depth));
    }
    let mut spans: Vec<Option<String>> = vec![None; shown.len()];
    let mut newer: Option<i64> = None;
    let mut topmost = true;
    for (i, &(y, r, _)) in shown.iter().enumerate() {
        // Where the day (or month, or year) of the top level changes.
        let (_, key, span) = {
            let start = slots.level.start_local(r.start, offset_at);
            slot_words(slots.level, start, offset_at(start))
        };
        let first = topmost && y >= TABLE_HEAD + s.slot / 2.0 - 1.0;
        if newer.is_some_and(|k| k != key) {
            m.coarse.push((y - s.slot / 2.0, String::new(), slotted));
        }
        if (newer != Some(key) || first) && !span.is_empty() {
            spans[i] = Some(span);
        }
        topmost &= !first;
        newer = Some(key);
    }
    for (&(y, r, depth), span) in shown.iter().zip(spans) {
        m.rows.push(RowMark {
            y,
            words: slot_words(r.level, r.start, offset_at(r.start)).0,
            span,
            depth,
            open: r.opens().then_some(r.open),
            k: slotted,
            level: r.level,
            key: (r.level, r.start as i64),
        });
    }
    let half = s.slot / 2.0;
    for &o in &slots.opened {
        let r = &slots.rows[o];
        let (Some(newest), Some(oldest)) =
            (slots.rows.get(o + 1), slots.rows.get(slots.last_under(o)))
        else {
            continue;
        };
        let (top, bottom) = (s.row_y(len, newest) - half, s.row_y(len, oldest) + half);
        if bottom < TABLE_HEAD - reach || top > height + reach {
            continue;
        }
        m.bands.push(BandMark {
            top,
            bottom,
            words: slot_words(r.level, r.start, offset_at(r.start)).0,
            depth: r.depth,
            level: r.level,
            key: (r.level, r.start as i64),
        });
    }
    m.bands.sort_by_key(|b| b.depth);
    if let Some((was, e)) = toggled {
        for r in &was.rows {
            if r.open || slots.place.contains_key(&(r.level, r.start.to_bits())) {
                continue;
            }
            let y = s.row_y(len, r);
            if seen(y) {
                m.rows.push(RowMark {
                    y,
                    words: slot_words(r.level, r.start, offset_at(r.start)).0,
                    span: None,
                    depth: (r.depth as f32 - e).max(0.0),
                    open: r.opens().then_some(r.open),
                    k: slotted,
                    level: r.level,
                    key: (r.level, r.start as i64),
                });
            }
        }
    }
    // The deepest first, so each row's words lie over those going into it.
    m.rows.sort_by(|a, b| b.depth.total_cmp(&a.depth));
}

impl Timelines {
    /// The ruler's coarse lines that run on across the columns of a table
    /// `height` px tall: each column asks, the first each frame reads them.
    pub(super) fn table_guides(&self, s: &Scale, len: f32, height: f32) -> Arc<Vec<(f32, f32)>> {
        if let Some((k, l, h, g)) = &*self.table_guides.borrow()
            && k == s
            && *l == len
            && *h == height
        {
            return g.clone();
        }
        let m = marks(s, len, height, offset_at);
        let g: Arc<Vec<(f32, f32)>> = Arc::new(
            m.coarse
                .into_iter()
                .filter(|c| c.0 > TABLE_HEAD && c.0 < height)
                .map(|c| (c.0, c.2))
                .collect(),
        );
        *self.table_guides.borrow_mut() = Some((s.clone(), len, height, g.clone()));
        g
    }

    /// When the table's commits were made, sorted, read again only when a
    /// history changes.
    fn table_times(&self) -> Arc<Vec<i64>> {
        let key: Vec<(usize, i64)> = self
            .slots
            .values()
            .filter_map(|s| s.graph.as_deref())
            .map(|g| (g.commits.len(), g.commits.first().map_or(0, |c| c.time)))
            .collect();
        if self.table_times.borrow().0 == key {
            return self.table_times.borrow().1.clone();
        }
        let mut times: Vec<i64> = self
            .slots
            .values()
            .filter_map(|s| s.graph.as_deref())
            .flat_map(|g| g.commits.iter().map(|c| c.time))
            .collect();
        times.sort_unstable();
        let times = Arc::new(times);
        *self.table_times.borrow_mut() = (key, times.clone());
        times
    }

    /// The table's time ruler, at the window's left beside the table,
    /// while the table is laid out in time: how wide it is now, logical
    /// px, and the element that draws it. The wheel on it zooms the time
    /// under the mouse in or out, and Shift+wheel scrolls it.
    pub fn table_ruler(
        this: &Entity<Timelines>,
        p: &Palette,
        cx: &App,
    ) -> (f32, Option<AnyElement>) {
        let t = this.read(cx);
        let now = Instant::now();
        let (e, turning) = t.table_shown(now);
        if e <= 0.0 {
            return (0.0, None);
        }
        let width = e * TABLE_RULER;
        let (scale, moving) = t.scale_on(Axis::Table, now);
        let pivot = t.table_pivot.and_then(|(time, at)| {
            let k = progress(at, now, chrono::PIVOT);
            (k < 1.0).then_some((time, 1.0 - k))
        });
        let moving = moving || turning || pivot.is_some();
        let times = t.table_times();
        let colors = Colors::new(p);
        let lit = t.table_lit;
        let hot = t.table_hot;
        let len = t.length(Axis::Table);
        let layout = t.layout(Axis::Table);
        let (surface, border) = (p.surface, p.border);

        // Its two controls, at its top beside the columns' headers, shaped
        // as buttons and lit under the mouse: in time or side by side, and
        // to either end of the timeline, the newest at its top.
        let modes = super::segmented(
            "table-mode",
            [
                ("timeline", layout.is_none()),
                ("side by side", layout.is_some()),
            ],
            p,
        )
        .map(|(b, _)| {
            let toggle = this.clone();
            b.flex_1().on_click(move |_, _, cx| {
                toggle.update(cx, |t, cx| t.toggle_side(Axis::Table, cx));
            })
        });
        let ends = super::segmented("table-end", [("▲ newest", false), ("▼ oldest", false)], p)
            .map(|(b, i)| {
                let seek = this.clone();
                b.flex_1().on_click(move |_, _, cx| {
                    seek.update(cx, |t, cx| t.seek_end(Axis::Table, i == 1, cx));
                })
            });
        let chips = div()
            .absolute()
            .top(px(8.0))
            .right(px(0.0))
            .w(px(TABLE_RULER))
            .px(px(6.0))
            .flex()
            .flex_col()
            .gap(px(chrono::CELL_GAP))
            .text_size(px(10.0))
            .child(div().w_full().flex().children(modes))
            .child(div().w_full().flex().children(ends));

        let (hover, wheel, placed, click) =
            (this.clone(), this.clone(), this.clone(), this.clone());
        let painter = canvas(
            move |bounds, window, cx| {
                // Where the table's time runs, for the wheel to zoom about
                // the mouse and the columns to load their history.
                placed.update(cx, |t, _| {
                    t.place_table(f32::from(bounds.top()), f32::from(bounds.size.height));
                    t.table_ruler_left = f32::from(bounds.right()) - TABLE_RULER;
                });
                window.insert_hitbox(bounds, HitboxBehavior::Normal)
            },
            move |bounds, hitbox, window, _cx| {
                if moving {
                    window.request_animation_frame();
                }
                window.paint_quad(fill(bounds, surface));
                paint_ruler(
                    bounds,
                    &Look::new(10.5, colors.ruler),
                    Ruled {
                        scale: &scale,
                        len,
                        times: &times,
                        pivot,
                        lit,
                        surface,
                        hot,
                    },
                    &colors,
                    window,
                );
                // Its edge beside the table.
                let s = window.scale_factor();
                let line = 1.0 / s;
                window.paint_quad(fill(
                    Bounds::new(
                        point(bounds.right() - px(line), bounds.top()),
                        size(px(line), bounds.size.height),
                    ),
                    border,
                ));
                window.on_mouse_event(move |_: &MouseMoveEvent, phase, window, cx| {
                    if phase != DispatchPhase::Bubble {
                        return;
                    }
                    let on = hitbox.is_hovered(window);
                    let at = window.mouse_position();
                    let (x, y) = (f32::from(at.x), f32::from(at.y));
                    hover.update(cx, |t, cx| {
                        if t.table_lit != on {
                            t.table_lit = on;
                            cx.notify();
                        }
                        // The dot under the mouse lights, inviting a double
                        // click.
                        let hot = on
                            .then(|| t.table_ruler_hit(x - t.table_ruler_left, y))
                            .flatten()
                            .map(|(r, _)| (r.level, r.start as i64));
                        if t.table_hot != hot {
                            t.table_hot = hot;
                            cx.notify();
                        }
                    });
                });
            },
        )
        .absolute()
        .inset_0();
        let bar = div()
            .id("table-ruler")
            .relative()
            .size_full()
            .overflow_hidden()
            .on_scroll_wheel(move |e: &ScrollWheelEvent, _, cx| {
                let d = e.delta.pixel_delta(px(super::column::ROW));
                let (x, y) = (f32::from(d.x), f32::from(d.y));
                cx.stop_propagation();
                wheel.update(cx, |t, cx| {
                    if e.modifiers.shift || x.abs() > y.abs() {
                        t.table_scroll(-(if x != 0.0 { x } else { y }), cx);
                    } else {
                        t.table_zoom(y / super::column::ROW, e.position.y, cx);
                    }
                });
            })
            .on_mouse_down(gpui::MouseButton::Left, move |e, _, cx| {
                // A pill is a button: a press folds it back into its dot. A
                // dot opens on a double click, as every level does.
                click.update(cx, |t, cx| {
                    let (x, y) = (f32::from(e.position.x), f32::from(e.position.y));
                    match t.table_ruler_hit(x - t.table_ruler_left, y) {
                        Some((r, true)) if e.click_count == 1 => {
                            t.toggle_stack(Axis::Table, r.level, r.start, cx);
                        }
                        Some((r, false)) if e.click_count >= 2 && r.opens() => {
                            t.toggle_stack(Axis::Table, r.level, r.start, cx);
                        }
                        // A row with nothing under it folds its open row
                        // back, on a press.
                        Some((r, false)) if e.click_count == 1 && !r.opens() => {
                            t.fold_parent(Axis::Table, r, cx);
                        }
                        _ => {}
                    }
                });
            })
            .child(painter)
            .child(chips)
            .into_any_element();
        (width, Some(bar))
    }
}

/// What the ruler shows: the scale, how long it is, when the commits
/// were made (sorted), the time a zoom kept put and how much of its mark
/// is left, and whether the mouse is on it.
struct Ruled<'a> {
    scale: &'a Scale,
    len: f32,
    times: &'a [i64],
    pivot: Option<(f64, f32)>,
    lit: bool,
    surface: Hsla,
    /// The row under the mouse that opens, lit.
    hot: Option<(chrono::Level, i64)>,
}

/// Paints the ruler in `bounds` (the table's height, its width as far as
/// it has come out), its words held at its right edge so that it slides
/// out from the window's side: under its buttons, weekends shaded, each
/// coarse mark a line with its words above it (held at the foot while
/// its span reaches past it), the fine ticks with their words, where the
/// commits fall, now, and the time the last zoom kept put.
fn paint_ruler(
    bounds: Bounds<Pixels>,
    small: &Look,
    r: Ruled,
    colors: &Colors,
    window: &mut Window,
) {
    let s = window.scale_factor();
    let top = f32::from(bounds.top());
    let right = f32::from(bounds.right());
    let left = right - TABLE_RULER;
    let height = f32::from(bounds.size.height);
    let t = if r.lit { 1.0 } else { 0.8 };
    if r.lit {
        window.paint_quad(fill(bounds, colors.ruler.opacity(0.06)));
    }
    let m = marks(r.scale, r.len, height, offset_at);
    let axis = Bounds::new(
        point(bounds.left(), px(top + TABLE_HEAD)),
        size(bounds.size.width, px((height - TABLE_HEAD).max(0.0))),
    );
    // A hair line under its buttons, where time starts.
    ink::line(
        window,
        (left, ink::pos(s, top + TABLE_HEAD - 0.5, 1.0)),
        (right, ink::pos(s, top + TABLE_HEAD - 0.5, 1.0)),
        1.0,
        colors.ruler.opacity(0.2 * t),
        None,
    );
    let pen = Pen {
        s,
        top,
        bottom: f32::from(bounds.bottom()),
        left,
        right,
        height,
        t,
        words_right: right - 16.0,
        r: &r,
        colors,
    };
    window.with_content_mask(Some(ContentMask { bounds: axis }), |window| {
        pen.weekends(&m, window);
        pen.density(window);
        pen.coarse_and_fine(&m, small, window);
        pen.bands(&m, window);
        pen.rows(&m, small, window);
        pen.now_and_pivot(window);
    });
}

/// Where the ruler is painted, and how lit.
#[derive(Clone, Copy)]
struct Pen<'a> {
    s: f32,
    top: f32,
    bottom: f32,
    left: f32,
    right: f32,
    height: f32,
    t: f32,
    /// Where the fine ticks' words end.
    words_right: f32,
    r: &'a Ruled<'a>,
    colors: &'a Colors,
}

impl Pen<'_> {
    /// Weekends, shaded.
    fn weekends(&self, m: &Marks, window: &mut Window) {
        let Pen {
            top,
            bottom,
            left,
            t,
            ..
        } = *self;
        let colors = self.colors;
        for &(a, b, k) in &m.weekends {
            let (a, b) = ((top + a).max(top + TABLE_HEAD), (top + b).min(bottom));
            if b > a {
                window.paint_quad(fill(
                    Bounds::new(point(px(left), px(a)), size(px(TABLE_RULER), px(b - a))),
                    colors.ruler.opacity(0.07 * t * k),
                ));
            }
        }
    }

    fn density(&self, window: &mut Window) {
        let Pen {
            top,
            right,
            height,
            t,
            ..
        } = *self;
        let (r, colors) = (self.r, self.colors);
        // Where the commits fall: how many in each few px, as bars in
        // from its right edge.
        let bin = 3.0;
        let n = (height / bin).ceil().max(1.0) as usize;
        let mut counts = vec![0u32; n];
        for &c in r.times {
            let y = table_y(r.scale, r.len, c as f64);
            if (TABLE_HEAD..height).contains(&y) {
                counts[((y / bin) as usize).min(n - 1)] += 1;
            }
        }
        let most = counts.iter().copied().max().unwrap_or(0).max(1) as f32;
        let band = 10.0;
        let bars = colors.ruler.opacity(0.45 * t);
        for (i, &c) in counts.iter().enumerate() {
            if c == 0 {
                continue;
            }
            let long = (2.0 + (band - 2.0) * ((c as f32).ln_1p() / most.ln_1p())).round();
            window.paint_quad(fill(
                Bounds::new(
                    point(px(right - 2.0 - long), px(top + i as f32 * bin)),
                    size(px(long), px(bin - 1.0)),
                ),
                bars,
            ));
        }
    }

    fn coarse_and_fine(&self, m: &Marks, small: &Look, window: &mut Window) {
        let Pen {
            s,
            top,
            bottom,
            left,
            right,
            t,
            words_right,
            ..
        } = *self;
        let dev = |v: f32| (v * s).round() as i32;
        let colors = self.colors;
        // The coarse marks: a line across, its words above it, held at the
        // foot while its span runs on below the view.
        let big = Look::new(11.0, colors.ruler.opacity(t)).bold();
        let ys: Vec<f32> = m.coarse.iter().map(|c| top + c.0).collect();
        let mut held: Vec<(f32, f32)> = Vec::new();
        for (i, (_, words, k)) in m.coarse.iter().enumerate() {
            let y = ink::pos(s, ys[i], 1.0);
            let line = colors.ruler.opacity(0.25 * t * k);
            if y >= top + TABLE_HEAD && y <= bottom {
                ink::line(window, (left, y), (right, y), 1.0, line, None);
            }
            // The next newer mark is above it.
            if words.is_empty() {
                continue;
            }
            let above = ys.get(i + 1).copied().unwrap_or(f32::NEG_INFINITY);
            let at = (y - 15.0).min(bottom - 15.0).max(above + 2.0);
            if at < top + TABLE_HEAD - 15.0 || at > bottom || above > bottom {
                continue;
            }
            held.push((at, at + 14.0));
            text::paint(
                window,
                &words.clone().into(),
                &Look {
                    color: big.color.opacity(*k),
                    ..big
                },
                (dev(left + 8.0), dev(at)),
                14.0,
                Some(dev(TABLE_RULER - 26.0)),
                Align::Left,
            );
        }
        // The fine ticks, their words right-aligned beside them, unless a
        // coarse mark's words are there.
        let tick = colors.ruler.opacity(0.5 * t);
        for (y, words, k) in &m.fine {
            let y = ink::pos(s, top + y, 1.0);
            if y < top + TABLE_HEAD - 8.0 || y > bottom + 8.0 {
                continue;
            }
            ink::line(
                window,
                (words_right + 2.0, y),
                (words_right + 6.0, y),
                1.0,
                tick.opacity(*k),
                None,
            );
            let (a, b) = (y - 7.0, y + 7.0);
            if held.iter().any(|&(h0, h1)| a < h1 && b > h0) {
                continue;
            }
            let look = Look {
                color: small.color.opacity(0.85 * t * k),
                ..*small
            };
            let w = text::width(words, &look, window);
            text::paint(
                window,
                &words.clone().into(),
                &look,
                (dev(words_right - w), dev(y - 6.5)),
                13.0,
                None,
                Align::Left,
            );
        }
    }

    /// Side by side, each row of stacks' words, set in by how deep it is
    /// in the stacks over it, on a plate of the ruler's ground so that a
    /// row going back into its stack slides under the one holding it.
    fn bands(&self, m: &Marks, window: &mut Window) {
        let Pen {
            s,
            top,
            bottom,
            t,
            words_right,
            ..
        } = *self;
        let dev = |v: f32| (v * s).round() as i32;
        let (r, colors) = (self.r, self.colors);
        // Each open row's pill down its level's lane, beside the
        // rows it opened into, its name at their head, held in view while
        // any of them is. A double click on either closes it.
        let band_look = Look::new(10.5, colors.ruler).bold();
        for b in &m.bands {
            let (a, z) = (
                ink::pos(s, top + b.top + 3.0, 1.0).max(top + TABLE_HEAD),
                ink::pos(s, top + b.bottom - 3.0, 1.0).min(bottom),
            );
            if z <= a {
                continue;
            }
            let x = ink::pos(s, self.lane(b.depth as f32), 1.0);
            // A button: lit under the mouse, a press folds it back.
            let tone = if r.hot == Some(b.key) {
                colors.trunk.opacity(0.75 * t)
            } else {
                colors
                    .ruler
                    .opacity((0.15 + 1.2 * chrono::pill_fill(b.level)) * t)
            };
            window.paint_quad(
                fill(
                    Bounds::new(point(px(x - 3.5), px(a)), size(px(7.0), px(z - a))),
                    tone,
                )
                .corner_radii(gpui::Corners::all(px(3.5))),
            );
            let name = chrono::band_name_y(top + b.top, b.depth)
                .max(top + TABLE_HEAD + 10.0 + b.depth as f32 * 15.0)
                .min(z - 8.0);
            let wx = x + 7.0;
            let w = text::width(&b.words, &band_look, window).min(words_right + 4.0 - wx);
            window.paint_quad(
                fill(
                    Bounds::new(
                        point(px(wx - 4.0), px(name - 6.5)),
                        size(px(w + 9.0), px(13.0)),
                    ),
                    ink::over(
                        colors.ruler.opacity(chrono::ink(b.level) * 0.35 * t),
                        r.surface,
                    ),
                )
                .corner_radii(gpui::Corners::all(px(6.5))),
            );
            let look = Look {
                color: colors.ruler.opacity(t),
                ..band_look
            };
            text::paint(
                window,
                &b.words.clone().into(),
                &look,
                (dev(wx), dev(name - 6.5)),
                13.0,
                Some(dev((words_right + 4.0 - wx).max(0.0))),
                Align::Left,
            );
        }
    }

    fn rows(&self, m: &Marks, small: &Look, window: &mut Window) {
        let Pen {
            s,
            top,
            bottom,
            t,
            words_right,
            ..
        } = *self;
        let dev = |v: f32| (v * s).round() as i32;
        let (r, colors) = (self.r, self.colors);
        // Each row: a dot on its level's lane when it opens, lit under
        // the mouse, and its words beside it.
        let span_look = Look::new(9.5, colors.ruler).bold();
        for row in &m.rows {
            let mid = ink::pos(s, top + row.y, 1.0);
            if mid < top + TABLE_HEAD - 16.0 || mid > bottom + 16.0 {
                continue;
            }
            let x = ink::pos(s, self.lane(row.depth), 1.0);
            let on = r.hot == Some(row.key);
            // A span's words over its newest row, the row's own under them.
            let y = if row.span.is_some() { mid + 3.0 } else { mid };
            if let Some(span) = &row.span {
                let look = Look {
                    color: colors.ruler.opacity(t * row.k),
                    ..span_look
                };
                text::paint(
                    window,
                    &span.clone().into(),
                    &look,
                    (dev(x + 7.0), dev(mid - 15.0)),
                    11.0,
                    Some(dev((words_right + 4.0 - x - 7.0).max(0.0))),
                    Align::Left,
                );
            }
            if row.open.is_some() {
                let base = colors.ruler.opacity(chrono::ink(row.level) * t * row.k);
                let rad = if on { 5.0 } else { 3.5 };
                ink::circle(
                    window,
                    (x, y),
                    rad + 1.5,
                    Some(r.surface),
                    Some((1.0, base, false)),
                );
                ink::circle(
                    window,
                    (x, y),
                    rad - 0.5,
                    Some(if on {
                        colors.trunk.opacity(t * row.k)
                    } else {
                        base
                    }),
                    None,
                );
            }
            let look = Look {
                color: small.color.opacity(0.9 * t * row.k),
                ..*small
            };
            let look = if on { look.bold() } else { look };
            let wx = x + 9.0;
            text::paint(
                window,
                &row.words.clone().into(),
                &look,
                (dev(wx), dev(y - 6.5)),
                13.0,
                Some(dev((words_right + 4.0 - wx).max(0.0))),
                Align::Left,
            );
        }
    }

    fn now_and_pivot(&self, window: &mut Window) {
        let Pen {
            s,
            top,
            bottom,
            left,
            right,
            t,
            ..
        } = *self;
        let (r, colors) = (self.r, self.colors);
        // Now, when it is in view.
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0.0, |d| d.as_secs_f64());
        let y = ink::pos(s, top + table_y(r.scale, r.len, now), 1.0);
        if y >= top + TABLE_HEAD && y <= bottom {
            ink::line(
                window,
                (left, y),
                (right, y),
                1.0,
                colors.unpulled.opacity(0.7 * t),
                None,
            );
        }
        // The time the last zoom kept put.
        if let Some((time, left_of)) = r.pivot {
            let y = ink::pos(s, top + table_y(r.scale, r.len, time), 1.0);
            let c: Hsla = colors.unpushed.opacity(left_of * t);
            ink::line(window, (left, y), (right, y), 1.0, c, None);
            let tri = 4.0;
            window.paint_quad(fill(
                Bounds::new(
                    point(px(right - 2.0 * tri), px(y - tri)),
                    size(px(2.0 * tri), px(2.0 * tri)),
                ),
                c,
            ));
        }
    }

    /// Where a row of stacks at `depth` has its lane.
    fn lane(&self, depth: f32) -> f32 {
        self.left + chrono::BAND_INDENT / 2.0 + depth * chrono::BAND_INDENT
    }
}

/// The coarse marks' lines run on across a column `bounds` laid out in
/// time `e` of the way, drawn in from its left as it turns, faintly.
pub(super) fn paint_guides(
    bounds: Bounds<Pixels>,
    guides: &[(f32, f32)],
    e: f32,
    colors: &Colors,
    window: &mut Window,
) {
    if e <= 0.0 {
        return;
    }
    let s = window.scale_factor();
    let left = f32::from(bounds.left());
    let reach = left + f32::from(bounds.size.width) * e;
    for &(y, k) in guides {
        let y = ink::pos(s, f32::from(bounds.top()) + y, 1.0);
        ink::line(
            window,
            (left, y),
            (reach, y),
            1.0,
            colors.ruler.opacity(0.12 * k),
            None,
        );
    }
}
