//! The time ruler over the trees: its scale, lanes and the words beside it.

use super::*;

/// What the time ruler shows: its scale, how wide the trees under it
/// are (its time runs over them, its words over their labels), when the
/// open rows' commits were made (sorted), the pivot of a zoom from a tree
/// and how much of it is left, whether the mouse is on it, how open it
/// is, its height now, and whether it lays commits side by side.
pub(super) struct RulerMarks {
    pub(super) side: bool,
    /// The slot that opens under the mouse, lit.
    pub(super) hot: Option<(chrono::Level, i64)>,
    pub(super) scale: chrono::Scale,
    pub(super) strip: f32,
    pub(super) times: Vec<i64>,
    pub(super) pivot: Option<(f64, f32)>,
    pub(super) lit: bool,
    pub(super) t: f32,
    pub(super) height: f32,
    /// How far in the words beside it start, past its lane buttons.
    pub(super) cell_in: f32,
}

/// Paints the time ruler: weekends shaded while days show, a tier of
/// coarse labels (each sticks at the left while its span is in view) and
/// a tier of fine ticks, where the open rows' commits fall along its
/// foot, now, the pivot of a zoom from a tree, and beside it, over the
/// labels, under the layout's buttons, the span in view, a tick's step,
/// and how many commits it holds.
pub(super) fn chrono_ruler(
    bounds: Bounds<Pixels>,
    m: &RulerMarks,
    colors: &Colors,
    window: &mut Window,
    _cx: &mut App,
) {
    let s = window.scale_factor();
    let left = f32::from(bounds.left());
    let top = f32::from(bounds.top());
    let strip = if m.strip > 0.0 {
        m.strip.min(f32::from(bounds.size.width))
    } else {
        f32::from(bounds.size.width)
    };
    let right = left + strip;
    let full = f32::from(bounds.right());
    let scale = &m.scale;
    let h = m.height;
    // How far open it is, its lanes and words scaling with it.
    let k = m.t;
    let t = if m.lit { m.t } else { m.t * 0.8 };
    if m.lit {
        // Lit while the mouse is on it: the wheel zooms it.
        window.paint_quad(fill(
            Bounds::new(bounds.origin, size(bounds.size.width, px(h))),
            colors.ruler.opacity(0.10 * t),
        ));
    }
    let r = RulerSpan {
        s,
        left,
        right,
        top,
        h,
        k,
        strip,
        scale,
        offset: local_offset(),
        unit: chrono::unit(scale.spp, 64.0),
        from: scale.time(strip, 0.0),
        to: scale.time(strip, strip),
    };
    let clip = Bounds::new(bounds.origin, size(px(strip), px(h)));
    window.with_content_mask(Some(ContentMask { bounds: clip }), |window| {
        // In time, or side by side in slots, or on the way
        // between: each fades as the other comes.
        let slotted = scale.slotted();
        let in_time = t * (1.0 - slotted);
        r.weekends(in_time, colors, window);
        r.tiers(in_time, colors, window);
        r.density(&m.times, in_time, colors, window);
        r.now_and_pivot(m.pivot, in_time, colors, window);
        // In slots: a tick at each, what it holds, and where the day (or
        // month, or year) changes, a line and its name, held at the left
        // while its span is in view.
        let slots = scale
            .slots
            .clone()
            .or_else(|| scale.was.as_ref().and_then(|w| w.slots.clone()));
        let in_slots = t * slotted;
        if let Some(slots) = slots.filter(|_| in_slots > 0.0) {
            chrono_lanes(
                (left, right, top, k),
                (scale, strip, &slots),
                (m.hot, m.lit, m.t, in_slots),
                colors,
                window,
            );
        }
    });
    // A hair line along its foot, under the trees and their labels both.
    ink::line(
        window,
        (left, ink::pos(s, top + h - 0.5, 1.0)),
        (full, ink::pos(s, top + h - 0.5, 1.0)),
        1.0,
        colors.ruler.opacity(0.2 * t),
        None,
    );
    if full - right > 40.0 {
        r.in_view_words(m, full, t, colors, window);
    }
}

/// The time ruler's span, as it is painted: where its trees' part is, how
/// far open it is, and the time it shows.
pub(super) struct RulerSpan<'a> {
    pub(super) s: f32,
    pub(super) left: f32,
    pub(super) right: f32,
    pub(super) top: f32,
    pub(super) h: f32,
    pub(super) k: f32,
    pub(super) strip: f32,
    pub(super) scale: &'a chrono::Scale,
    pub(super) offset: i64,
    pub(super) unit: gitstat_core::chrono::Unit,
    pub(super) from: f64,
    pub(super) to: f64,
}

impl RulerSpan<'_> {
    /// The scale's x is from the trees' left end.
    pub(super) fn x_of(&self, time: f64) -> f32 {
        self.left + self.scale.x(self.strip, time)
    }

    pub(super) fn dev(&self, v: f32) -> i32 {
        (v * self.s).round() as i32
    }

    /// Weekends, while a day is wide enough to see.
    pub(super) fn weekends(&self, t: f32, colors: &Colors, window: &mut Window) {
        if self.scale.spp * 20.0 >= 86_400.0 {
            return;
        }
        let shade = colors.ruler.opacity(0.07 * t);
        let first = (self.from.floor() as i64 + self.offset).div_euclid(86_400);
        let last = (self.to.ceil() as i64 + self.offset).div_euclid(86_400);
        for day in first..=last.min(first + 400) {
            if !matches!(chrono::weekday(day), 0 | 6) {
                continue;
            }
            let a = self
                .x_of((day * 86_400 - self.offset) as f64)
                .max(self.left);
            let b = self
                .x_of(((day + 1) * 86_400 - self.offset) as f64)
                .min(self.right);
            if b > a {
                window.paint_quad(fill(
                    Bounds::new(point(px(a), px(self.top)), size(px(b - a), px(self.h))),
                    shade,
                ));
            }
        }
    }

    /// The coarse tier: a line down the ruler at each, its label beside
    /// it, the one the view starts inside held at the left until the next
    /// one pushes it off. Then the fine tier's ticks and labels.
    pub(super) fn tiers(&self, t: f32, colors: &Colors, window: &mut Window) {
        use crate::scene::text::{Align, Look, paint};
        let (s, left, right, top, k) = (self.s, self.left, self.right, self.top, self.k);
        let (fine, coarse) = chrono::tiers(self.unit, self.from, self.to, self.offset);
        let big = Look::new(11.0, colors.ruler.opacity(t)).bold();
        let line = colors.ruler.opacity(0.22 * t);
        let xs: Vec<f32> = coarse.iter().map(|(c, _)| self.x_of(*c as f64)).collect();
        for (i, (_, label)) in coarse.iter().enumerate() {
            let x = ink::pos(s, xs[i], 1.0);
            if x >= left && x <= right {
                ink::line(window, (x, top), (x, top + self.h), 1.0, line, None);
            }
            let next = xs.get(i + 1).copied().unwrap_or(f32::INFINITY);
            let at = (x + 4.0).max(left + 4.0).min(next - 4.0 - 90.0);
            if at > right || next < left {
                continue;
            }
            paint(
                window,
                &label.clone().into(),
                &big,
                (self.dev(at), self.dev(top + 3.0 * k)),
                14.0,
                None,
                Align::Left,
            );
        }
        let small = Look::new(10.5, colors.ruler.opacity(0.85 * t));
        let tick = colors.ruler.opacity(0.5 * t);
        let foot = top + 30.0 * k;
        for (time, label) in fine {
            let x = ink::pos(s, self.x_of(time as f64), 1.0);
            if x < left - 60.0 || x > right {
                continue;
            }
            ink::line(window, (x, foot - 4.0), (x, foot), 1.0, tick, None);
            paint(
                window,
                &label.into(),
                &small,
                (self.dev(x + 3.0), self.dev(top + 17.0 * k)),
                13.0,
                None,
                Align::Left,
            );
        }
    }

    /// Where the commits fall: how many in each few px, as bars along its
    /// foot.
    pub(super) fn density(&self, times: &[i64], t: f32, colors: &Colors, window: &mut Window) {
        let (strip, k) = (self.strip, self.k);
        let bin = 3.0;
        let n = (strip / bin).ceil().max(1.0) as usize;
        let mut counts = vec![0u32; n];
        let lo = times.partition_point(|&c| (c as f64) < self.from);
        let hi = times.partition_point(|&c| (c as f64) <= self.to);
        for &c in &times[lo..hi] {
            let x = self.scale.x(strip, c as f64);
            if (0.0..strip).contains(&x) {
                counts[((x / bin) as usize).min(n - 1)] += 1;
            }
        }
        let most = counts.iter().copied().max().unwrap_or(0).max(1) as f32;
        let band = 11.0 * k;
        let base = self.top + self.h - 2.0 * k;
        let dots = colors.ruler.opacity(0.55 * t);
        for (i, &c) in counts.iter().enumerate() {
            if c == 0 {
                continue;
            }
            // Even one commit shows; many grow on a gentle curve.
            let tall = (2.0 + (band - 2.0) * ((c as f32).ln_1p() / most.ln_1p())).round();
            let x = self.left + i as f32 * bin;
            window.paint_quad(fill(
                Bounds::new(point(px(x), px(base - tall)), size(px(bin - 1.0), px(tall))),
                dots,
            ));
        }
    }

    /// Now, when it is in view, and the time a zoom from a tree kept put.
    pub(super) fn now_and_pivot(
        &self,
        pivot: Option<(f64, f32)>,
        t: f32,
        colors: &Colors,
        window: &mut Window,
    ) {
        let (s, top, h) = (self.s, self.top, self.h);
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0.0, |d| d.as_secs_f64());
        let x = ink::pos(s, self.x_of(now), 1.0);
        if x >= self.left && x <= self.right {
            ink::line(
                window,
                (x, top),
                (x, top + h),
                1.0,
                colors.unpulled.opacity(0.7 * t),
                None,
            );
        }
        if let Some((time, left_of)) = pivot {
            let x = ink::pos(s, self.x_of(time), 1.0);
            let c = colors.unpushed.opacity(left_of * t);
            ink::line(window, (x, top), (x, top + h), 1.0, c, None);
            let tri = 4.0;
            window.paint_quad(fill(
                Bounds::new(
                    point(px(x - tri), px(top + h - 2.0 * tri)),
                    size(px(2.0 * tri), px(2.0 * tri)),
                ),
                c,
            ));
        }
    }

    /// Over the labels, under the buttons: what is in view. In time, a
    /// tick's step and how many commits are in view; side by side, how
    /// many.
    pub(super) fn in_view_words(
        &self,
        m: &RulerMarks,
        full: f32,
        t: f32,
        colors: &Colors,
        window: &mut Window,
    ) {
        use crate::scene::text::{Align, Look, paint};
        let (right, top) = (self.right, self.top);
        let x = ink::pos(self.s, right, 1.0);
        ink::line(
            window,
            (x, top),
            (x, top + self.h),
            1.0,
            colors.ruler.opacity(0.2 * t),
            None,
        );
        let count = m.times.partition_point(|&c| (c as f64) <= self.to)
            - m.times.partition_point(|&c| (c as f64) < self.from);
        let commits = format!("{count} commit{}", if count == 1 { "" } else { "s" });
        let line = if m.side {
            commits
        } else {
            format!("tick: {} · {commits}", chrono::unit_words(self.unit))
        };
        let max = self.dev(full - right - 16.0 - m.cell_in);
        paint(
            window,
            &line.into(),
            &Look::new(10.5, colors.ruler.opacity(0.85 * t)),
            (
                self.dev(right + 10.0 + m.cell_in),
                self.dev(top + chrono::CELL_WORDS * self.k),
            ),
            14.0,
            Some(max),
            Align::Left,
        );
    }
}

/// Buttons joined into one control, `words` each and whether it is on:
/// each rounded at the control's ends, lit under the mouse, the one on
/// filled. With each, its index.
pub(crate) fn segmented<const N: usize>(
    key: &str,
    words: [(&'static str, bool); N],
    p: &Palette,
) -> [(gpui::Stateful<gpui::Div>, usize); N] {
    let (hover, on_bg, border, text, muted) = (p.hover, p.border, p.border, p.text, p.muted);
    let mut i = 0;
    words.map(|(w, on)| {
        let k = i;
        i += 1;
        let r = px(chrono::BUTTON / 2.0);
        let b = div()
            .id(gpui::ElementId::Name(format!("{key}-{k}").into()))
            .h(px(chrono::BUTTON))
            .px(px(5.0))
            .flex()
            .items_center()
            .justify_center()
            .overflow_hidden()
            .border_1()
            .border_color(border)
            .when(k > 0, |d| d.border_l_0())
            .when(k == 0, |d| d.rounded_l(r))
            .when(k + 1 == N, |d| d.rounded_r(r))
            .cursor_pointer()
            .text_color(if on { text } else { muted })
            .when(on, |d| d.bg(on_bg).font_weight(gpui::FontWeight::SEMIBOLD))
            .hover(move |d| d.bg(hover).text_color(text))
            .child(w)
            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation());
        (b, k)
    })
}

/// The panel's ruler side by side: a lane for each level, the coarsest
/// on top. A slot that opens is a dot on its level's lane with its words
/// beside it, lit under the mouse; opened, it stretches into a pill along
/// its lane over the slots it opened into, whose dots, darker, lie on the
/// lane under it. A slot that doesn't open (a single commit) has its words
/// alone.
pub(super) fn chrono_lanes(
    (left, right, top, k): (f32, f32, f32, f32),
    (scale, strip, slots): (&chrono::Scale, f32, &chrono::Slots),
    (hot, lit, open_t, t): (Option<(chrono::Level, i64)>, bool, f32, f32),
    colors: &Colors,
    window: &mut Window,
) {
    use crate::scene::text::{Align, Look, paint, width};
    let s = window.scale_factor();
    let dev = |v: f32| (v * s).round() as i32;
    let offset = local_offset();
    let half = chrono::SLOT / 2.0;
    let lane = |d: f32| top + (chrono::LANE_TOP + d * chrono::LANE) * k;
    let ground = if lit {
        ink::over(colors.ruler.opacity(0.10 * open_t), colors.bg)
    } else {
        colors.bg
    };
    let seen = |a: f32, b: f32| b >= left && a <= right;
    // A row going back into the one it came out of eases to its lane.
    let toggled = scale
        .was
        .as_ref()
        .filter(|w| w.e < 1.0)
        .and_then(|w| Some((w.slots.as_ref()?, w.e)))
        .filter(|(was, _)| was.level == slots.level);
    let depth_of = |r: &chrono::SlotRow| match toggled {
        Some((was, e)) if !was.place.contains_key(&(r.level, r.start.to_bits())) => {
            (r.depth as f32 - 1.0).max(0.0) + e
        }
        _ => r.depth as f32,
    };
    // Every row is a pill along its lane holding its name: one closed
    // as long as its slot, right over its stack; one open over all the
    // slots it opened into; a commit's with the second it was made.
    let mut pills: Vec<(f32, f32, f32, &chrono::SlotRow)> = Vec::new();
    for &o in &slots.opened {
        let (r, last) = (&slots.rows[o], slots.last_under(o));
        let (Some(newest), Some(oldest)) = (slots.rows.get(o + 1), slots.rows.get(last)) else {
            continue;
        };
        let a = left + scale.row_x(strip, oldest) - half + chrono::PILL_IN;
        let b = left + scale.row_x(strip, newest) + half - chrono::PILL_IN;
        if seen(a, b) {
            pills.push((a, b, depth_of(r), r));
        }
    }
    let near = scale.rows_near(slots, strip, -chrono::SLOT, strip + chrono::SLOT);
    for r in slots.rows[near].iter().filter(|r| !r.open) {
        let x = left + scale.row_x(strip, r);
        let (a, b) = (x - half + chrono::PILL_IN, x + half - chrono::PILL_IN);
        if seen(a, b) {
            pills.push((a, b, depth_of(r), r));
        }
    }
    if let Some((was, e)) = toggled {
        for r in &was.rows {
            if r.open || slots.place.contains_key(&(r.level, r.start.to_bits())) {
                continue;
            }
            let x = left + scale.row_x(strip, r);
            let (a, b) = (x - half + chrono::PILL_IN, x + half - chrono::PILL_IN);
            if seen(a, b) {
                pills.push((a, b, (r.depth as f32 - e).max(0.0), r));
            }
        }
    }
    // The deepest first, so those going back in pass under the others.
    pills.sort_by(|a, b| b.2.total_cmp(&a.2));
    let tall = chrono::PILL * k;
    // Where the span of the top level changes, its words with the slot's.
    let mut spans = std::collections::HashSet::new();
    for &(a, b, d, r) in &pills {
        let y = lane(d);
        let on = hot == Some((r.level, r.start as i64));
        let fill_k = chrono::pill_fill(r.level);
        // Every row a pill on its lane, a commit's too with the second it
        // was made. One that opens is a button: lit under the mouse; a
        // press opens it, or folds it back.
        {
            let tone = if on {
                ink::over(colors.trunk.opacity(0.6 * t), ground)
            } else {
                ink::over(colors.ruler.opacity(fill_k * t), ground)
            };
            let (a0, b0) = (ink::pos(s, a, 1.0), ink::pos(s, b, 1.0));
            window.paint_quad(
                fill(
                    Bounds::new(
                        point(px(a0), px(y - tall / 2.0)),
                        size(px(b0 - a0), px(tall)),
                    ),
                    tone,
                )
                .corner_radii(gpui::Corners::all(px(tall / 2.0))),
            );
        }
        // Its name at its left end, held in view while any of it is.
        let mut text = chrono::slot_words(r.level, r.start, offset).0;
        let top_start = slots.level.start(r.start, offset);
        let (_, key, span) = chrono::slot_words(slots.level, top_start, offset);
        if r.depth == 0 && !r.open && !span.is_empty() && (spans.insert(key) || a < left + 4.0) {
            text = format!("{text} {span}");
        }
        let at = a.max(left + 2.0) + 8.0;
        let room = b.min(right) - at - 6.0;
        if room < 12.0 || k < 0.5 {
            continue;
        }
        // On a dark pill, its words in the ground's colour.
        let tone = if on || fill_k >= 0.4 {
            ground.opacity(t)
        } else {
            colors.ruler.opacity(0.85 * t)
        };
        let look = Look::new(10.5, tone);
        let look = if on || r.open { look.bold() } else { look };
        let w = width(&text, &look, window).min(room);
        if w <= 0.0 {
            continue;
        }
        paint(
            window,
            &text.into(),
            &look,
            (dev(at), dev(y - 6.5)),
            13.0,
            Some(dev(room)),
            Align::Left,
        );
    }
}

/// The stems from an open row's dots down to their cards, whose tops are
/// at `top`: a stack's dots all lead to its one card.
#[allow(clippy::too_many_arguments)]
pub(super) fn chrono_stems(
    bounds: Bounds<Pixels>,
    top: f32,
    groups: &[chrono::Group],
    fades: &[f32],
    dots: &[(Point<Pixels>, Dot)],
    t: f32,
    g: &RepoGraph,
    colors: &Colors,
    window: &mut Window,
) {
    let left = f32::from(bounds.left());
    let s = window.scale_factor();
    for (gr, &fade) in groups.iter().zip(fades) {
        let t = t * fade;
        if t <= 0.0 {
            continue;
        }
        let to = (ink::pos(s, left + gr.attach, 1.0), top);
        for &row in gr.rows.iter().take(chrono::STEMS) {
            let Some(&(at, _)) = dots.iter().find(|(_, d)| *d == Dot::Commit(row)) else {
                continue;
            };
            let from = (f32::from(at.x), f32::from(at.y) + DOT + 1.0);
            let lead = Some(&row) == gr.rows.get(gr.shown);
            let alpha = if lead { 0.55 } else { 0.25 } * t;
            let color = ink::over(colors.node(g, row).opacity(alpha), colors.bg);
            let c = graph::noodle(from, to, (0.0, 1.0));
            ink::cubic(window, c, 1.0, color, None);
        }
        // The dot whose card shows: larger, ringed apart from the tree.
        let Some(&row) = gr.rows.get(gr.shown) else {
            continue;
        };
        let Some(&(at, _)) = dots.iter().find(|(_, d)| *d == Dot::Commit(row)) else {
            continue;
        };
        let node = colors.node(g, row);
        let c = (f32::from(at.x), f32::from(at.y));
        ink::circle(
            window,
            c,
            DOT + 4.0,
            Some(ink::over(node.opacity(0.18 * t), colors.bg)),
            Some((1.0, ink::over(node.opacity(0.7 * t), colors.bg), false)),
        );
        ink::circle(
            window,
            c,
            DOT + 1.5,
            Some(ink::over(node.opacity(t), colors.bg)),
            None,
        );
    }
}

impl Timelines {
    /// The panel's time ruler, over the trees under its top bar, while any
    /// row is open into its chronology: how tall it is now, logical px,
    /// and the element that draws it. The wheel on it zooms the time
    /// under the mouse in or out.
    pub fn ruler_bar(
        this: &Entity<Timelines>,
        p: &Palette,
        dark: bool,
        cx: &App,
    ) -> (f32, Option<AnyElement>) {
        let t = this.read(cx);
        let now = Instant::now();
        let open = t
            .chrono
            .values()
            .map(|c| c.shown(now).0)
            .fold(0.0f32, f32::max);
        if open <= 0.0 {
            return (0.0, None);
        }
        let (scale, moving) = t.scale(now);
        // As tall as its lanes, side by side.
        let height = open * chrono::ruler_height(&scale);
        // The pivot of the last zoom from a tree, fading.
        let pivot = t.ruler_pivot.and_then(|(time, at)| {
            let k = progress(at, now, chrono::PIVOT);
            (k < 1.0).then_some((time, 1.0 - k))
        });
        let moving = moving || pivot.is_some();
        // When the open rows' commits were made, for the band along its
        // foot.
        let mut times: Vec<i64> = t
            .chrono
            .keys()
            .filter(|p| t.chrono_open(p))
            .filter_map(|p| t.slots.get(p)?.graph.as_deref())
            .flat_map(|g| g.commits.iter().map(|c| c.time))
            .collect();
        times.sort_unstable();
        let marks = RulerMarks {
            side: t.layout(Axis::Panel).is_some(),
            hot: t.ruler_hot,
            scale,
            strip: t.chrono_width,
            times,
            pivot,
            lit: t.ruler_lit,
            t: open,
            height,
            cell_in: if t.layout(Axis::Panel).is_some() {
                chrono::LANE_BUTTON + 6.0
            } else {
                0.0
            },
        };
        // Beside the trees, under what is in view: side by side, a button
        // by each lane that opens every slot on it, or folds them all;
        // beside those, to either end of the timeline. Each lit under the
        // mouse.
        let chips_left = t.chrono_width + 10.0;
        let lanes = t.lane_buttons(now);
        let lane_buttons = lanes.iter().map(|&(d, level, all_open)| {
            let [(b, _)] = segmented(
                &format!("chrono-lane-{}", level.name()),
                [(chrono::lane_name(level), all_open)],
                p,
            );
            let fold = this.clone();
            b.absolute()
                .left_0()
                .w(px(chrono::LANE_BUTTON))
                .top(px((chrono::LANE_TOP + d as f32 * chrono::LANE
                    - chrono::BUTTON / 2.0)
                    * open))
                .on_click(move |_, _, cx| {
                    fold.update(cx, |t, cx| t.toggle_lane(Axis::Panel, level, cx));
                })
        });
        let ends_left = if lanes.is_empty() {
            0.0
        } else {
            chrono::LANE_BUTTON + 6.0
        };
        let ends =
            segmented("chrono-end", [("⇤ oldest", false), ("newest ⇥", false)], p).map(|(b, i)| {
                let seek = this.clone();
                b.on_click(move |_, _, cx| {
                    seek.update(cx, |t, cx| t.seek_end(Axis::Panel, i == 0, cx));
                })
            });
        let chips = div()
            .absolute()
            .left(px(chips_left))
            .top_0()
            .right_0()
            .bottom_0()
            .text_size(px(10.0))
            .opacity(open)
            .children(lane_buttons)
            .child(
                div()
                    .absolute()
                    .left(px(ends_left))
                    .top(px(chrono::CELL_TOP * open))
                    .flex()
                    .children(ends),
            );
        let colors = Colors::new(dark, p);
        let (hover, wheel, placed, click) =
            (this.clone(), this.clone(), this.clone(), this.clone());
        let painter = canvas(
            move |bounds, window, cx| {
                // Where its time runs, for the wheel to zoom about the
                // mouse: over the trees, which start at its left.
                placed.update(cx, |t, _| {
                    let strip = if t.chrono_width > 0.0 {
                        t.chrono_width
                    } else {
                        f32::from(bounds.size.width)
                    };
                    t.ruler_at = (f32::from(bounds.left()), strip);
                    t.ruler_top = f32::from(bounds.top());
                });
                window.insert_hitbox(bounds, HitboxBehavior::Normal)
            },
            move |bounds, hitbox, window, cx| {
                if moving {
                    window.request_animation_frame();
                }
                chrono_ruler(bounds, &marks, &colors, window, cx);
                window.on_mouse_event(move |_: &MouseMoveEvent, phase, window, cx| {
                    if phase != DispatchPhase::Bubble {
                        return;
                    }
                    let on = hitbox.is_hovered(window);
                    let at = window.mouse_position();
                    let (x, y) = (f32::from(at.x), f32::from(at.y));
                    hover.update(cx, |t, cx| {
                        if t.ruler_lit != on {
                            t.ruler_lit = on;
                            cx.notify();
                        }
                        // The dot under the mouse lights, inviting a press.
                        let hot = on
                            .then(|| t.panel_ruler_hit(x - t.ruler_at.0, y - t.ruler_top))
                            .flatten()
                            .map(|(r, _)| (r.level, r.start as i64));
                        if t.ruler_hot != hot {
                            t.ruler_hot = hot;
                            cx.notify();
                        }
                    });
                });
            },
        )
        .size_full();
        let bar = div()
            .id("chrono-ruler")
            .size_full()
            .on_scroll_wheel(move |e: &ScrollWheelEvent, _, cx| {
                let d = e.delta.pixel_delta(px(STEP * 3.0));
                let (x, y) = (f32::from(d.x), f32::from(d.y));
                cx.stop_propagation();
                wheel.update(cx, |t, cx| {
                    if x.abs() > y.abs() || e.modifiers.shift {
                        t.pan_by(Axis::Panel, if x != 0.0 { x } else { y }, cx);
                    } else {
                        t.zoom_at(y / (STEP * 3.0), e.position.x, cx);
                    }
                });
            })
            // Side by side, a double click on a slot's dot opens it into
            // the slots under it, a lane lower; one on an open slot's pill
            // closes it.
            .on_mouse_down(gpui::MouseButton::Left, move |e, _, cx| {
                // A pill is a button: a press folds it back into its dot.
                // A press on a dot opens it.
                click.update(cx, |t, cx| {
                    let x = f32::from(e.position.x) - t.ruler_at.0;
                    let y = f32::from(e.position.y) - t.ruler_top;
                    match t.panel_ruler_hit(x, y) {
                        Some((r, true)) if e.click_count == 1 => {
                            cx.stop_propagation();
                            t.toggle_stack(Axis::Panel, r.level, r.start, cx);
                        }
                        Some((r, false)) if e.click_count == 1 => {
                            cx.stop_propagation();
                            if r.opens() {
                                t.toggle_stack(Axis::Panel, r.level, r.start, cx);
                            } else {
                                t.fold_parent(Axis::Panel, r, cx);
                            }
                        }
                        _ => {}
                    }
                });
            })
            .child(painter)
            .when(chips_left > 0.0 && open > 0.5, |d| d.child(chips))
            .into_any_element();
        (height, Some(bar))
    }
}
