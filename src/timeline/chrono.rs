//! The chronology: a panel row double-clicked open grows into a strip
//! laid out in time. Its dots glide from their even steps to where their
//! commits were made on a time ruler that every open row shares, so rows
//! opened together line up by time. The wheel zooms the ruler, a drag
//! pans it, and a double click closes the row the same way back.

use super::{Colors, PAD, PRELOAD, RepoGraph, STEP, Timelines, progress};
use crate::history::Stat;
use crate::view::Palette;
use gpui::{
    AnyElement, App, Context, ElementId, Entity, Hsla, InteractiveElement, IntoElement,
    ParentElement, Pixels, ScrollWheelEvent, StatefulInteractiveElement, Styled, canvas, div,
    prelude::FluentBuilder, px,
};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Logical px the time ruler under the panel's top bar takes: a tier of
/// coarse labels (the month or year), a tier of fine ones, and a band
/// showing where the open rows' commits fall.
pub const RULER: f32 = 46.0;
/// How long after a zoom from a tree the next one keeps its commit.
const PIVOT_HOLD: Duration = Duration::from_millis(900);
/// How long the mark of the time a zoom keeps put stays on the ruler.
pub const PIVOT: Duration = Duration::from_millis(700);
/// How long a row takes to open into its chronology, or close.
const MORPH: Duration = Duration::from_millis(340);
/// A wheel step's zoom glides over this long.
const ZOOM_GLIDE: Duration = Duration::from_millis(160);
/// One wheel notch zooms by this much.
const ZOOM_STEP: f32 = 1.3;
/// The closest and the farthest the ruler zooms: seconds per px.
const MIN_SPP: f32 = 2.0;
const MAX_SPP: f32 = 86_400.0 * 30.0;
/// Opened alone, a row's newest this many commits fill its strip.
const FIT: usize = 20;
/// A commit's card under an open row's tree: its size, with the plates
/// a stack shows behind it.
pub const CARD_W: f32 = 240.0;
pub const CARD_H: f32 = 216.0;
/// How far each plate behind a stack's card shows, and how many.
const PLATE: f32 = 3.0;
const PLATES: f32 = 2.0;
/// Px from the tree's band down to the cards, which their stems cross.
pub const STEM: f32 = 16.0;
/// Px between two cards side by side.
const CARD_GAP: f32 = 8.0;
/// What an open row takes below its tree: the stems, the cards and a
/// margin under them.
pub const BELOW: f32 = STEM + CARD_H + 10.0;
/// Stems drawn into one stack, at most.
pub const STEMS: usize = 8;

/// A row's opening or closing.
#[derive(Clone, Copy)]
pub(super) struct Chrono {
    open: bool,
    /// Where it set off from, 0 closed to 1 open, along a straight time
    /// line; and when.
    from: f32,
    start: Instant,
    /// How long it takes all the way.
    over: Duration,
}

impl Chrono {
    /// How far open it is at `now` along a straight time line.
    fn linear(&self, now: Instant) -> f32 {
        let d = now.saturating_duration_since(self.start).as_secs_f32() / self.over.as_secs_f32();
        if self.open {
            (self.from + d).min(1.0)
        } else {
            (self.from - d).max(0.0)
        }
    }

    /// How far open it shows at `now`, eased the same both ways, and
    /// whether it is on its way.
    pub(super) fn shown(&self, now: Instant) -> (f32, bool) {
        let l = self.linear(now);
        let moving = if self.open { l < 1.0 } else { l > 0.0 };
        (l * l * (3.0 - 2.0 * l), moving)
    }
}

/// The time ruler every open row shares.
#[derive(Clone)]
pub(super) struct Ruler {
    /// Seconds per logical px.
    spp: f32,
    /// Px the ruler is panned into the past from `anchor`'s place, PAD in
    /// from the strip's right end.
    pan: f32,
    /// The newest commit's time among the open rows: what sits at the
    /// right end, unpanned.
    anchor: f64,
    /// A zoom or an anchor's change glides: from what, since when.
    glide: Option<(f32, f32, f64, Instant, Duration)>,
    /// What a zoom keeps put while it glides: a time, at `x` px from the
    /// left end of a strip `right` px wide.
    pivot: Option<Pivot>,
    /// Commits made in one push, spread side by side past the deepest
    /// zoom.
    burst: Option<Burst>,
}

/// Commits made in one push (so close in time they stack at the deepest
/// zoom), spread out evenly, a card's width apart, as the ruler opens
/// them: their repo, and how far open they are.
#[derive(Clone)]
pub(super) struct Burst {
    pub path: PathBuf,
    set: Arc<Pushed>,
    morph: Chrono,
}

/// A push's commits, oldest first, and when each was made.
#[derive(Debug, PartialEq)]
pub(super) struct Pushed {
    pub ids: Vec<String>,
    pub times: Vec<f64>,
}

/// Px between a push's commits spread side by side: their cards' width.
pub const SPREAD: f32 = CARD_W + CARD_GAP;

/// A push as the ruler shows it at a moment: how far spread.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Spread {
    pub set: Arc<Pushed>,
    pub e: f32,
}

impl Spread {
    /// The oldest and newest of its commits' times.
    pub fn span(&self) -> (f64, f64) {
        (self.set.times[0], self.set.times[self.set.times.len() - 1])
    }

    /// Px it takes spread all the way, past what it takes in time at
    /// `spp`.
    fn extra(&self, spp: f32) -> f32 {
        let (t0, t1) = self.span();
        let wide = SPREAD * (self.set.times.len() - 1) as f32;
        wide - ((t1 - t0) / spp as f64) as f32
    }
}

#[derive(Clone, Copy)]
struct Pivot {
    time: f64,
    x: f32,
    right: f32,
}

impl Default for Ruler {
    fn default() -> Self {
        Self {
            spp: 3_600.0,
            pan: 0.0,
            anchor: 0.0,
            glide: None,
            pivot: None,
            burst: None,
        }
    }
}

/// The ruler as drawn at a moment: seconds per px, pan and anchor, and
/// a push spread open on it.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Scale {
    pub spp: f32,
    pub pan: f32,
    pub anchor: f64,
    pub spread: Option<Spread>,
}

impl Scale {
    /// A scale with nothing spread.
    pub fn plain(spp: f32, pan: f32, anchor: f64) -> Self {
        Self {
            spp,
            pan,
            anchor,
            spread: None,
        }
    }

    fn base(&self, right: f32, time: f64) -> f32 {
        right - PAD - ((self.anchor - time) / self.spp as f64) as f32 + self.pan
    }

    /// Where `time` sits on a strip whose right end is at `right`.
    pub fn x(&self, right: f32, time: f64) -> f32 {
        self.place(right, time, None)
    }

    /// Where the commit `id`, made at `time`, sits: in a spread push, at
    /// its own place among its commits.
    pub fn x_id(&self, right: f32, time: f64, id: &str) -> f32 {
        self.place(right, time, Some(id))
    }

    fn place(&self, right: f32, time: f64, id: Option<&str>) -> f32 {
        let base = self.base(right, time);
        let Some(sp) = self.spread.as_ref().filter(|sp| sp.e > 0.0) else {
            return base;
        };
        let (t0, t1) = sp.span();
        let set = &sp.set;
        let slot = id.and_then(|id| set.ids.iter().position(|i| i == id));
        if slot.is_none() {
            // Newer than the push stays; older moves out of its way.
            if time > t1 {
                return base;
            }
            if time < t0 {
                return base - sp.e * sp.extra(self.spp);
            }
        }
        // Spread: the newest where it was, the rest a card apart.
        let n = set.times.len();
        let right_end = self.base(right, t1);
        let at = |i: usize| right_end - SPREAD * (n - 1 - i) as f32;
        let spread = match slot {
            Some(i) => at(i),
            None => {
                // A time some of them share: the first of those.
                let k = set.times.partition_point(|&t| t < time);
                if k >= n {
                    at(n - 1)
                } else if k == 0 || set.times[k] == time {
                    at(k)
                } else {
                    let (a, b) = (set.times[k - 1], set.times[k]);
                    let f = if b > a {
                        ((time - a) / (b - a)) as f32
                    } else {
                        0.0
                    };
                    at(k - 1) + (at(k) - at(k - 1)) * f
                }
            }
        };
        base + (spread - base) * sp.e
    }

    /// The time at `x` on a strip whose right end is at `right`.
    pub fn time(&self, right: f32, x: f32) -> f64 {
        let plain = |x: f32| self.anchor - (right - PAD + self.pan - x) as f64 * self.spp as f64;
        let Some(sp) = self.spread.as_ref().filter(|sp| sp.e > 0.0) else {
            return plain(x);
        };
        let (t0, t1) = sp.span();
        let (xl, xr) = (self.x(right, t0), self.x(right, t1));
        if x >= xr {
            plain(x)
        } else if x <= xl {
            plain(x + sp.e * sp.extra(self.spp))
        } else {
            t0 + (t1 - t0) * ((x - xl) / (xr - xl).max(1e-3)) as f64
        }
    }
}

impl Ruler {
    /// The push spread open at `now`, and whether it is on its way.
    fn spread(&self, now: Instant) -> (Option<Spread>, bool) {
        match &self.burst {
            Some(b) => {
                let (e, moving) = b.morph.shown(now);
                let spread = (e > 0.0).then(|| Spread {
                    set: b.set.clone(),
                    e,
                });
                (spread, moving)
            }
            None => (None, false),
        }
    }

    pub(super) fn shown(&self, now: Instant) -> (Scale, bool) {
        let (spread, spreading) = self.spread(now);
        let (spp, pan, anchor, gliding) = match self.glide {
            Some((spp, pan, anchor, start, over)) if progress(start, now, over) < 1.0 => {
                let t = progress(start, now, over);
                // Zoomed in steps of a ratio: glides evenly in its log.
                let spp = (spp.ln() + (self.spp.ln() - spp.ln()) * t).exp();
                let anchor = anchor + (self.anchor - anchor) * t as f64;
                (spp, pan + (self.pan - pan) * t, anchor, true)
            }
            _ => (self.spp, self.pan, self.anchor, false),
        };
        let mut s = Scale {
            spp,
            pan,
            anchor,
            spread,
        };
        // A zoom: its pivot stays exactly where it is on every frame, not
        // only where the glide ends; while a push closes with it too.
        if let Some(p) = self.pivot
            && (gliding || spreading)
        {
            s.pan = 0.0;
            s.pan = p.x - s.x(p.right, p.time);
        }
        (s, gliding || spreading)
    }

    /// Px the push takes spread all the way, past its time, once it is
    /// open: what everything older than it is moved by.
    fn burst_extra(&self) -> f32 {
        match &self.burst {
            Some(b) if b.morph.open => Spread {
                set: b.set.clone(),
                e: 1.0,
            }
            .extra(self.spp),
            _ => 0.0,
        }
    }

    /// The push shuts as it shows at `now`, gliding.
    fn shut_burst(&mut self, now: Instant) {
        if let Some(b) = &mut self.burst
            && b.morph.open
        {
            b.morph.from = b.morph.linear(now);
            b.morph.open = false;
            b.morph.start = now;
        }
    }

    fn glide_from(&mut self, now: Instant, over: Duration) {
        let (s, _) = self.shown(now);
        self.glide = Some((s.spp, s.pan, s.anchor, now, over));
        self.pivot = None;
    }
}

/// A press on an open row: a drag pans the ruler, a press let go where it
/// went down is a click.
pub(super) struct Press {
    pub path: PathBuf,
    pub x: f32,
    pub pan: f32,
    pub moved: bool,
}

/// Px a press may wander and still be a click.
const SLOP: f32 = 4.0;

/// The newest commit's time in `g`: in date order, among its first rows.
fn newest(g: &RepoGraph) -> Option<i64> {
    g.commits.iter().take(32).map(|c| c.time).max()
}

impl Timelines {
    /// How far `path`'s row is open into its chronology at `now`, and
    /// whether it is on its way.
    pub(super) fn chrono_shown(&self, path: &Path, now: Instant) -> (f32, bool) {
        self.chrono.get(path).map_or((0.0, false), |c| c.shown(now))
    }

    pub(super) fn chrono_moving(&self, now: Instant) -> bool {
        self.chrono.values().any(|c| c.shown(now).1)
            || self.ruler.shown(now).1
            || self.big_moving(now)
    }

    /// The ruler as it shows now.
    pub(super) fn scale(&self, now: Instant) -> (Scale, bool) {
        self.ruler.shown(now)
    }

    /// Whether `path`'s row is open, or opening.
    pub(super) fn chrono_open(&self, path: &Path) -> bool {
        self.chrono.get(path).is_some_and(|c| c.open)
    }

    /// The newest commit among the open rows.
    fn open_newest(&self) -> Option<i64> {
        self.chrono
            .iter()
            .filter(|(_, c)| c.open)
            .filter_map(|(p, _)| self.slots.get(p)?.graph.as_deref().and_then(newest))
            .max()
    }

    /// Opens `path`'s row into its chronology, or closes it. `width` is
    /// its strip's, logical px: opened alone, its newest commits fill it.
    pub(super) fn toggle_chrono(&mut self, path: &Path, width: f32, cx: &mut Context<Self>) {
        let now = Instant::now();
        self.chrono_width = width;
        let was_alone = !self.chrono.values().any(|c| c.open);
        let open = !self.chrono_open(path);
        let from = self.chrono.get(path).map_or(0.0, |c| c.linear(now));
        if !open && self.ruler.burst.as_ref().is_some_and(|b| b.path == path) {
            self.drop_burst();
        }
        self.chrono.insert(
            path.to_path_buf(),
            Chrono {
                open,
                from,
                start: now,
                over: MORPH,
            },
        );
        if open && was_alone {
            // The first open row sets the ruler: its newest commits across
            // its strip, from its newest at the right end.
            if let Some(g) = self.slots.get(path).and_then(|s| s.graph.as_deref())
                && let Some(top) = newest(g)
            {
                let n = g.commits.len().min(FIT);
                let oldest = g.commits[..n].iter().map(|c| c.time).min().unwrap_or(top);
                let room = (width - 2.0 * PAD).max(STEP);
                let span = (top - oldest).max(60) as f32;
                self.ruler = Ruler {
                    spp: (span / room).clamp(MIN_SPP, MAX_SPP),
                    pan: 0.0,
                    anchor: top as f64,
                    glide: None,
                    pivot: None,
                    burst: None,
                };
            }
        } else if let Some(top) = self.open_newest() {
            // The right end follows the newest open row's newest commit.
            if (top as f64 - self.ruler.anchor).abs() > 0.5 {
                self.ruler.glide_from(now, MORPH);
                self.ruler.anchor = top as f64;
            }
        }
        self.chrono_more(cx);
        self.unhover();
        cx.notify();
    }

    /// The rows left open, and the ones the flip closed, open as the panel
    /// opens: at once, as they were.
    pub(super) fn chrono_resume(&mut self) {
        let now = Instant::now();
        for p in std::mem::take(&mut self.chrono_parked) {
            if let Some(c) = self.chrono.get_mut(&p) {
                c.open = true;
            }
        }
        self.chrono.retain(|_, c| c.open);
        for c in self.chrono.values_mut() {
            c.from = 1.0;
            c.start = now;
        }
        self.ruler.glide = None;
        if let Some(b) = &mut self.ruler.burst {
            b.morph.from = if b.morph.open { 1.0 } else { 0.0 };
        }
        self.ruler_lit = false;
        self.chrono_big = None;
    }

    /// Every open row closes, the way a double click closes it, all the
    /// way in `over` at most: true when any was open. They open again
    /// when the panel next opens.
    pub(super) fn close_chrono(&mut self, over: Duration) -> bool {
        let now = Instant::now();
        let mut any = false;
        for (p, c) in self.chrono.iter_mut().filter(|(_, c)| c.open) {
            self.chrono_parked.push(p.clone());
            c.from = c.linear(now);
            c.open = false;
            c.start = now;
            c.over = over.min(MORPH);
            any = true;
        }
        any
    }

    /// Zooms the ruler by `notches` of the wheel (up zooms in) about the
    /// mouse at `x` across its window: the time under it stays put.
    pub fn zoom_at(&mut self, notches: f32, x: Pixels, cx: &mut Context<Self>) {
        let (left, width) = self.ruler_at;
        if width <= 0.0 {
            return;
        }
        // Over the words beside the trees, it zooms about the newest end.
        let x = (f32::from(x) - left).min(width);
        self.ruler_pivot = None;
        self.zoom(notches, x, width, cx);
    }

    /// Zooms the ruler by `notches` about the commit made at `time` (the
    /// wheel on a tree: the one its nearest stack's card shows), which
    /// stays exactly where it is. Off the strip, the point at its card,
    /// `home` px from the strip's left end, stays put instead: zoomed out,
    /// the commit comes in towards its card, and from where it shows on,
    /// stays put itself.
    ///
    /// At the deepest zoom, zooming in further spreads the stack's commits
    /// (`stack`, newest first, of `path`'s repo) side by side, when they
    /// are more than one: a push.
    pub(super) fn zoom_about(
        &mut self,
        notches: f32,
        (time, home): (f64, f32),
        stack: (&Path, &[(String, i64)]),
        cx: &mut Context<Self>,
    ) {
        let width = self.chrono_width;
        if width <= 0.0 {
            return;
        }
        if notches > 0.0 && self.ruler.spp <= MIN_SPP * 1.001 {
            self.open_burst(stack.0, stack.1, cx);
            return;
        }
        let now = Instant::now();
        // Wheeled on, it keeps the commit it started with, though the
        // stacks regroup under the mouse as it zooms.
        let time = match self.ruler_pivot {
            Some((kept, at)) if now.duration_since(at) < PIVOT_HOLD => kept,
            _ => time,
        };
        self.ruler_pivot = Some((time, now));
        // Where it shows now, which is where it stays.
        let (at, _) = self.ruler.shown(now);
        let x = at.x(width, time);
        let x = if (0.0..=width).contains(&x) {
            x
        } else {
            home.clamp(0.0, width)
        };
        self.zoom(notches, x, width, cx);
    }

    /// Ctrl+wheel on a dot: zooms about its commit, made at `time`, which
    /// stays exactly where it is; held while the wheel turns. Past the
    /// deepest zoom, its stack spreads.
    pub(super) fn zoom_on(
        &mut self,
        notches: f32,
        time: f64,
        stack: (&Path, &[(String, i64)]),
        cx: &mut Context<Self>,
    ) {
        let width = self.chrono_width;
        if width <= 0.0 {
            return;
        }
        if notches > 0.0 && self.ruler.spp <= MIN_SPP * 1.001 {
            self.open_burst(stack.0, stack.1, cx);
            return;
        }
        let now = Instant::now();
        self.ruler_pivot = Some((time, now));
        let (at, _) = self.ruler.shown(now);
        self.zoom(notches, at.x(width, time), width, cx);
    }

    /// Zooms the ruler by `notches` of the wheel (up zooms in), keeping the
    /// time at `x` (px from the left end of a strip `right` px wide) put.
    pub(super) fn zoom(&mut self, notches: f32, x: f32, right: f32, cx: &mut Context<Self>) {
        let now = Instant::now();
        self.chrono_width = right;
        let to = (self.ruler.spp / ZOOM_STEP.powf(notches)).clamp(MIN_SPP, MAX_SPP);
        let to = snap(self.ruler.spp, to, (right - 2.0 * PAD).max(STEP));
        if (to - self.ruler.spp).abs() < f32::EPSILON {
            return;
        }
        // The time shown at `x` now stays there, through the glide and
        // after: past the newest end too, rather than move. A spread push
        // shuts with it.
        let (shown, _) = self.ruler.shown(now);
        let time = shown.time(right, x);
        let new = Scale::plain(to, 0.0, self.ruler.anchor);
        self.ruler.glide_from(now, ZOOM_GLIDE);
        self.ruler.shut_burst(now);
        self.ruler.pivot = Some(Pivot { time, x, right });
        self.ruler.spp = to;
        self.ruler.pan = x - new.x(right, time);
        self.chrono_more(cx);
        self.unhover();
        cx.notify();
    }

    /// The pan the ruler may have: the open rows' newest commit kept in
    /// view on its left, and, once their whole history is loaded, their
    /// oldest on its right. Past the newest end only as far as a zoom has
    /// already left it.
    fn pan_bounds(&self) -> (f32, f32) {
        let right = self.chrono_width;
        let (spp, anchor) = (self.ruler.spp as f64, self.ruler.anchor);
        let room = (right - 2.0 * PAD).max(0.0);
        let mut top = None::<i64>;
        let mut oldest = None::<i64>;
        let mut all = true;
        for (p, _) in self.chrono.iter().filter(|(_, c)| c.open) {
            let Some(g) = self.slots.get(p).and_then(|s| s.graph.as_deref()) else {
                continue;
            };
            all &= g.end;
            if let Some(n) = newest(g) {
                top = Some(top.map_or(n, |t| t.max(n)));
            }
            if let Some(last) = g.commits.iter().map(|c| c.time).min() {
                oldest = Some(oldest.map_or(last, |o| o.min(last)));
            }
        }
        let floor = self.ruler.pan.min(0.0);
        let lo = top.map_or(floor, |n| {
            floor.max(((anchor - n as f64) / spp) as f32 - room)
        });
        let hi = match (all, oldest) {
            (true, Some(o)) => {
                (((anchor - o as f64) / spp) as f32 + self.ruler.burst_extra()).max(lo)
            }
            _ => f32::INFINITY,
        };
        (lo, hi)
    }

    /// Spreads the commits of `stack` (newest first) of `path`'s repo side
    /// by side, the newest where it is, the rest towards the past; slid
    /// into the strip as far as the oldest needs.
    fn open_burst(&mut self, path: &Path, stack: &[(String, i64)], cx: &mut Context<Self>) {
        if stack.len() < 2 {
            return;
        }
        let ids: Vec<String> = stack.iter().rev().map(|(id, _)| id.clone()).collect();
        let times: Vec<f64> = stack.iter().rev().map(|&(_, t)| t as f64).collect();
        if self
            .ruler
            .burst
            .as_ref()
            .is_some_and(|b| b.morph.open && b.set.ids == ids)
        {
            return;
        }
        self.drop_burst();
        let now = Instant::now();
        self.ruler.burst = Some(Burst {
            path: path.to_path_buf(),
            set: Arc::new(Pushed { ids, times }),
            morph: Chrono {
                open: true,
                from: 0.0,
                start: now,
                over: MORPH,
            },
        });
        self.ruler_pivot = None;
        self.ruler.pivot = None;
        // Its oldest card in the strip.
        let width = self.chrono_width;
        let (mut open, _) = self.ruler.shown(now);
        open.pan = self.ruler.pan;
        open.spp = self.ruler.spp;
        open.anchor = self.ruler.anchor;
        if let Some(sp) = &mut open.spread {
            sp.e = 1.0;
        }
        if let Some(sp) = open.spread.clone() {
            let (t0, _) = sp.span();
            let left = open.x(width, t0) - CARD_W / 2.0;
            if left < 0.0 {
                self.ruler.glide_from(now, MORPH);
                self.ruler.pan -= left;
            }
        }
        self.unhover();
        cx.notify();
    }

    /// The spread push goes at once, its commits back to their times;
    /// when it is mostly on the newer side of the strip, what is older
    /// than it, on show, stays where it is.
    fn drop_burst(&mut self) {
        let now = Instant::now();
        let (shown, _) = self.ruler.shown(now);
        let Some(sp) = shown.spread.clone() else {
            self.ruler.burst = None;
            return;
        };
        let width = self.chrono_width;
        let (_, t1) = sp.span();
        if shown.x(width, t1) > width / 2.0 {
            let extra = sp.e * sp.extra(shown.spp);
            self.ruler.pan -= extra;
            if let Some(g) = &mut self.ruler.glide {
                g.1 -= extra;
            }
            if let Some(p) = &mut self.chrono_press {
                p.pan -= extra;
            }
        }
        self.ruler.burst = None;
        self.ruler.pivot = None;
    }

    /// Scrolled past the spread push, it goes.
    fn burst_passed(&mut self) {
        let Some(b) = self.ruler.burst.as_ref().filter(|b| b.morph.open) else {
            return;
        };
        let mut at = Scale::plain(self.ruler.spp, self.ruler.pan, self.ruler.anchor);
        at.spread = Some(Spread {
            set: b.set.clone(),
            e: 1.0,
        });
        let width = self.chrono_width;
        let (t0, t1) = at.spread.as_ref().map(Spread::span).unwrap_or_default();
        let gone = at.x(width, t0) - CARD_W / 2.0 > width || at.x(width, t1) + CARD_W / 2.0 < 0.0;
        if gone {
            self.drop_burst();
        }
    }

    /// Pans the ruler to `pan` px into the past, at once (a drag).
    pub(super) fn pan_to(&mut self, pan: f32, cx: &mut Context<Self>) {
        let now = Instant::now();
        let (shown, gliding) = self.ruler.shown(now);
        if gliding {
            // Whatever glides finishes where it shows now.
            self.ruler.spp = shown.spp;
            self.ruler.anchor = shown.anchor;
            self.ruler.glide = None;
        }
        let (lo, hi) = self.pan_bounds();
        self.ruler.pan = pan.clamp(lo, hi);
        // Not held by a zoom's pivot any more.
        self.ruler.pivot = None;
        self.burst_passed();
        self.chrono_more(cx);
        self.unhover();
        cx.notify();
    }

    /// Pans the ruler by `dx` px into the past, gliding (the wheel).
    pub(super) fn pan_by(&mut self, dx: f32, cx: &mut Context<Self>) {
        let now = Instant::now();
        self.ruler.glide_from(now, ZOOM_GLIDE);
        let (lo, hi) = self.pan_bounds();
        self.ruler.pan = (self.ruler.pan + dx).clamp(lo, hi);
        self.burst_passed();
        self.chrono_more(cx);
        self.unhover();
        cx.notify();
    }

    /// Loads older history for open rows whose loaded commits end within
    /// reach of the strip's left end.
    fn chrono_more(&mut self, cx: &mut Context<Self>) {
        let (s, _) = self.ruler.shown(Instant::now());
        let width = self.chrono_width;
        let more: Vec<PathBuf> = self
            .chrono
            .iter()
            .filter(|(_, c)| c.open)
            .filter_map(|(p, _)| {
                let g = self.slots.get(p)?.graph.as_deref()?;
                let oldest = g.commits.last()?.time as f64;
                // In strip units: the right end at `width`.
                (!g.end && s.x(width, oldest) > -PRELOAD).then(|| p.clone())
            })
            .collect();
        for p in more {
            self.load_more(&p, cx);
        }
    }

    /// A press on an open row at `x`.
    pub(super) fn chrono_press(&mut self, path: &Path, x: f32) {
        self.chrono_press = Some(Press {
            path: path.to_path_buf(),
            x,
            pan: self.ruler.pan,
            moved: false,
        });
    }

    /// The mouse moved to `x` with the button down: past the slop, the
    /// ruler pans with it. True while a drag goes on.
    pub(super) fn chrono_drag(&mut self, x: f32, cx: &mut Context<Self>) -> bool {
        let Some(press) = &mut self.chrono_press else {
            return false;
        };
        if !press.moved && (x - press.x).abs() < SLOP {
            return false;
        }
        press.moved = true;
        let pan = press.pan + (x - press.x);
        self.pan_to(pan, cx);
        true
    }

    /// The button went up: whether the press was a click (it didn't drag).
    pub(super) fn chrono_release(&mut self) -> Option<bool> {
        self.chrono_press.take().map(|p| !p.moved)
    }

    pub(super) fn chrono_dragging(&self) -> bool {
        self.chrono_press.as_ref().is_some_and(|p| p.moved)
    }
}

/// Spans the zoom settles on, seconds: the strip showing a day, a week or
/// a year.
const SNAPS: [f32; 3] = [86_400.0, 7.0 * 86_400.0, 365.25 * 86_400.0];
/// How near a snap a zoom has to land to settle on it, as a ratio.
const SNAP_NEAR: f32 = 1.15;

/// Where a zoom from `from` to `to` seconds per px settles, on a strip
/// whose ruler shows `room` px: on a day, a week or a year across it when
/// it passes one or lands near one, unless it starts there (the next
/// step goes on past it).
fn snap(from: f32, to: f32, room: f32) -> f32 {
    let (lo, hi) = (from.min(to), from.max(to));
    SNAPS
        .iter()
        .map(|span| span / room)
        .filter(|&at| (from / at).ln().abs() > 1e-3)
        .filter(|&at| (lo..=hi).contains(&at) || (to / at).ln().abs() < SNAP_NEAR.ln())
        .min_by(|a, b| (to / a).ln().abs().total_cmp(&(to / b).ln().abs()))
        .unwrap_or(to)
}

/// A card under an open row's tree: the commits it holds, newest first
/// (more than one, it is a stack), and where it is, px from the strip's
/// left end: its left edge, and where its stems meet its top.
#[derive(Clone, Debug, PartialEq)]
pub struct Group {
    pub rows: Vec<usize>,
    pub left: f32,
    pub attach: f32,
    /// Which of `rows` its card shows.
    pub shown: usize,
}

/// Lays the cards out along a strip `width` px wide, from the commits'
/// dots `(row, x)`: from the newest, each card centred under its dot
/// (kept inside the strip while its dot is), and every older commit whose
/// card would run into it stacked behind it. Zoomed in, the dots spread
/// and stacks come apart.
pub fn groups(dots: &[(usize, f32)], width: f32) -> Vec<Group> {
    let mut dots: Vec<(usize, f32)> = dots
        .iter()
        .copied()
        .filter(|&(_, x)| x > -CARD_W && x < width + CARD_W)
        .collect();
    // Newest first: right to left, and by row where they meet.
    dots.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
    let mut out: Vec<Group> = Vec::new();
    for (row, x) in dots {
        if let Some(g) = out.last_mut() {
            // Its own card, centred under it, would reach this one's.
            if x + CARD_W / 2.0 + CARD_GAP > g.left {
                g.rows.push(row);
                continue;
            }
        }
        let mut left = x - CARD_W / 2.0;
        if (0.0..=width).contains(&x) && width >= CARD_W {
            left = left.clamp(0.0, width - CARD_W);
        }
        if let Some(g) = out.last() {
            left = left.min(g.left - CARD_GAP - CARD_W);
        }
        let attach = x.clamp(left + 10.0, left + CARD_W - PLATE * PLATES - 10.0);
        out.push(Group {
            rows: vec![row],
            left,
            attach,
            shown: 0,
        });
    }
    out
}

impl Timelines {
    /// Which of a stack's commits its card shows: the newest until Ctrl+
    /// wheel flips it.
    pub(super) fn picked(&self, g: &RepoGraph, gr: &Group) -> usize {
        gr.rows
            .first()
            .and_then(|&row| g.commits.get(row))
            .and_then(|c| self.chrono_pick.get(&c.id))
            .map_or(0, |&k| k.min(gr.rows.len().saturating_sub(1)))
    }

    /// How far `path`'s card led by `lead` is expanded at `now`, and
    /// whether it is on its way.
    pub(super) fn big_shown(&self, path: &Path, lead: &str, now: Instant) -> (f32, bool) {
        match &self.chrono_big {
            Some(b) if b.path == path && b.lead == lead => b.morph.shown(now),
            _ => (0.0, false),
        }
    }

    /// How far any card of `path`'s row is expanded at `now`.
    pub(super) fn row_big(&self, path: &Path, now: Instant) -> f32 {
        match &self.chrono_big {
            Some(b) if b.path == path => b.morph.shown(now).0,
            _ => 0.0,
        }
    }

    /// Px `path`'s row grows by while its stack is open: enough for the
    /// stack's list to show whole, up to `cap` px tall (then it scrolls).
    pub(super) fn big_extra(&self, path: &Path, cap: f32) -> f32 {
        let Some(b) = self.chrono_big.as_ref().filter(|b| b.path == path) else {
            return 0.0;
        };
        let (e, _) = b.morph.shown(Instant::now());
        let whole = (self.chrono_stack_h + STACK_HEAD + 2.0 * CARD_PAD).min(cap.max(CARD_H));
        e * (whole - CARD_H).max(0.0)
    }

    /// Expands the card led by `lead` over its row, or shuts it.
    pub(super) fn toggle_big(
        &mut self,
        path: &Path,
        lead: &str,
        (ids, left): (Vec<String>, f32),
        cx: &mut Context<Self>,
    ) {
        let now = Instant::now();
        let same = self
            .chrono_big
            .as_ref()
            .is_some_and(|b| b.path == path && b.lead == lead);
        match &mut self.chrono_big {
            Some(b) if same => {
                let l = b.morph.linear(now);
                b.morph = Chrono {
                    open: !b.morph.open,
                    from: l,
                    start: now,
                    over: EXPAND,
                };
            }
            _ => {
                self.chrono_big = Some(Big {
                    path: path.to_path_buf(),
                    lead: lead.to_string(),
                    morph: Chrono {
                        open: true,
                        from: 0.0,
                        start: now,
                        over: EXPAND,
                    },
                    ids,
                    left,
                });
                self.chrono_stack_scroll = 0.0;
            }
        }
        cx.notify();
    }

    /// The expanded card of `path`'s row, if any, shuts: it shows only
    /// while it is read. True when one did.
    pub(super) fn shut_big(&mut self, path: &Path, cx: &mut Context<Self>) -> bool {
        let now = Instant::now();
        match &mut self.chrono_big {
            Some(b) if b.morph.open && b.path == path => {
                let l = b.morph.linear(now);
                b.morph = Chrono {
                    open: false,
                    from: l,
                    start: now,
                    over: EXPAND,
                };
                cx.notify();
                true
            }
            _ => false,
        }
    }

    pub(super) fn big_moving(&self, now: Instant) -> bool {
        self.chrono_big
            .as_ref()
            .is_some_and(|b| b.morph.shown(now).1)
    }

    /// Puts the `k`th commit of the stack led by `lead` on top.
    pub(super) fn pick(&mut self, lead: &str, k: usize, cx: &mut Context<Self>) {
        if self.chrono_pick.get(lead).copied().unwrap_or(0) != k {
            self.chrono_pick.insert(lead.to_string(), k);
            cx.notify();
        }
    }

    /// Ctrl+wheel on a card: flips its stack by `dy` px of wheel, a
    /// commit a notch, newer up.
    fn flip(&mut self, lead: &str, len: usize, dy: f32, cx: &mut Context<Self>) {
        self.chrono_flip += dy;
        let steps = (self.chrono_flip / FLIP_NOTCH).trunc();
        if steps == 0.0 {
            return;
        }
        self.chrono_flip -= steps * FLIP_NOTCH;
        let k = self.chrono_pick.get(lead).copied().unwrap_or(0) as i64;
        let to = (k - steps as i64).clamp(0, len.saturating_sub(1) as i64) as usize;
        if to as i64 != k {
            self.chrono_pick.insert(lead.to_string(), to);
            cx.notify();
        }
    }

    /// The cards under `path`'s open row: `top` px down the strip, at
    /// `alpha`. Each shows one commit of its stack, flipped by Ctrl+wheel;
    /// its ⤢ expands it over the row, `extra` px taller, to focus on that
    /// stack: there the wheel scrolls a message too long for it, and
    /// Ctrl+wheel still flips. A stack's count zooms in on it.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn chrono_cards(
        &self,
        this: &Entity<Timelines>,
        g: &RepoGraph,
        path: &Path,
        groups: &[Group],
        (top, width, alpha, extra): (f32, f32, f32, f32),
        web: Option<&str>,
        colors: &Colors,
        p: &Palette,
    ) -> Vec<AnyElement> {
        let now = Instant::now();
        let w0 = CARD_W - PLATE * PLATES;
        let h0 = CARD_H - PLATE * PLATES;
        let others = 1.0 - self.row_big(path, now);
        let mut out = Vec::new();
        let mut big = None;
        for gr in groups {
            if gr.left >= width || gr.left + CARD_W <= 0.0 {
                continue;
            }
            let (Some(&lead_row), Some(&row)) = (gr.rows.first(), gr.rows.get(gr.shown)) else {
                continue;
            };
            let (Some(lead), Some(c)) = (g.commits.get(lead_row), g.commits.get(row)) else {
                continue;
            };
            let (lead, id) = (lead.id.clone(), c.id.clone());
            // Its stack opens in the panel's stack view, not here.
            let (e, expanded) = (0.0, false);
            let Some(mut lines) = self.commit_card(g, row, path, colors, p, true) else {
                continue;
            };
            if let Some(web) = web {
                let url = format!("{web}/commit/{id}");
                let words = if web.contains("github.com") {
                    "Open on GitHub ↗"
                } else {
                    "Open in the browser ↗"
                };
                lines.push(
                    div()
                        .flex()
                        .child(
                            div()
                                .id(ElementId::Name(format!("chrono-web-{id}").into()))
                                .text_color(colors.trunk)
                                .cursor_pointer()
                                .hover(|d| d.underline())
                                .on_click(move |_, _, cx| cx.open_url(&url))
                                .child(words),
                        )
                        .into_any_element(),
                );
            }
            // Expanded, it grows from its place over the whole row and
            // down to its whole message.
            let left = gr.left * (1.0 - e);
            let w = w0 + (width - w0) * e;
            let h = h0 + if expanded { extra } else { 0.0 };
            let (scroll, natural) = self.chrono_cards.get(&id).copied().unwrap_or_default();
            let max = (natural - (h - 2.0 * CARD_PAD)).max(0.0);
            // Only an expanded card scrolls its message.
            let scroll = if expanded { scroll.min(max) } else { 0.0 };
            let n = gr.rows.len();
            let (measure, scroller, zoomer, expander) =
                (this.clone(), this.clone(), this.clone(), this.clone());
            let (measured_id, scrolled_id, flip_lead, big_lead, big_path) = (
                id.clone(),
                id.clone(),
                lead.clone(),
                lead.clone(),
                path.to_path_buf(),
            );
            let stack_ids: Vec<String> = gr
                .rows
                .iter()
                .filter_map(|&r| g.commits.get(r).map(|c| c.id.clone()))
                .collect();
            let stack_left = gr.left;
            let attach = gr.attach;
            // The plates behind a stack, farthest first.
            let plates = (1..=(n - 1).min(PLATES as usize)).rev().map(|k| {
                let off = PLATE * k as f32;
                div()
                    .absolute()
                    .left(px(off))
                    .top(px(off))
                    .w(px(w))
                    .h(px(h))
                    .rounded_md()
                    .border_1()
                    .border_color(p.border)
                    .bg(p.surface)
                    .into_any_element()
            });
            let content = div()
                .absolute()
                .left(px(CARD_PAD))
                .right(px(CARD_PAD + 18.0))
                .top(px(CARD_PAD - scroll))
                .flex()
                .flex_col()
                .gap_1()
                .text_xs()
                .text_color(p.text)
                .children(lines)
                .child(
                    canvas(
                        move |b, _, cx| {
                            let natural = f32::from(b.size.height);
                            measure.update(cx, |t, cx| {
                                let e = t.chrono_cards.entry(measured_id.clone()).or_default();
                                if (e.1 - natural).abs() > 0.5 {
                                    e.1 = natural;
                                    cx.notify();
                                }
                            });
                        },
                        |_, _, _, _| {},
                    )
                    .absolute()
                    .inset_0(),
                );
            // Fades where the message runs on past the card.
            let surface = p.bg;
            let ends = canvas(
                |_, _, _| (),
                move |bounds, _, window, _| {
                    if max < 0.5 {
                        return;
                    }
                    let above = (scroll / super::FADE).clamp(0.0, 1.0);
                    let below = ((max - scroll) / super::FADE).clamp(0.0, 1.0);
                    super::fade_ends(bounds, surface, (above, below), true, window);
                },
            )
            .absolute()
            .inset_0();
            // Its corner: the expand button, and a stack's place in it.
            let corner = div()
                .absolute()
                .top(px(4.0))
                .right(px(4.0))
                .flex()
                .flex_col()
                .items_end()
                .gap_1()
                .child(
                    div()
                        .id(ElementId::Name(format!("chrono-big-{lead}").into()))
                        .size(px(16.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded_sm()
                        .text_xs()
                        .text_color(p.muted)
                        .cursor_pointer()
                        .hover(|d| d.bg(p.hover).text_color(p.text))
                        .child(if expanded { "✕" } else { "⤢" })
                        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(move |_, _, cx| {
                            expander.update(cx, |t, cx| {
                                t.toggle_big(
                                    &big_path,
                                    &big_lead,
                                    (stack_ids.clone(), stack_left),
                                    cx,
                                )
                            });
                        }),
                )
                .when(n > 1, |d| {
                    d.child(
                        div()
                            .id(ElementId::Name(format!("chrono-stack-{lead}").into()))
                            .px_1()
                            .rounded_sm()
                            .bg(p.hover)
                            .text_xs()
                            .text_color(p.muted)
                            .cursor_pointer()
                            .child(format!("{}/{n}", gr.shown + 1))
                            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| {
                                cx.stop_propagation()
                            })
                            .on_click(move |_, _, cx| {
                                zoomer.update(cx, |t, cx| t.zoom(3.0, attach, width, cx));
                            }),
                    )
                });
            let card = div()
                .id(ElementId::Name(format!("chrono-card-{lead}").into()))
                .absolute()
                .left_0()
                .top_0()
                .w(px(w))
                .h(px(h))
                .rounded_md()
                .border_1()
                .border_color(if expanded {
                    colors.trunk.opacity(0.6)
                } else {
                    p.border
                })
                .bg(p.bg)
                .overflow_hidden()
                // Expanded, a press on it is for it: the row's drag and
                // the press that shuts it are past it.
                .when(expanded, |d| {
                    d.on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                })
                .on_scroll_wheel(move |ev: &ScrollWheelEvent, _, cx: &mut App| {
                    let d = f32::from(ev.delta.pixel_delta(px(FLIP_NOTCH)).y);
                    if ev.modifiers.control {
                        // Flips through the stack.
                        cx.stop_propagation();
                        scroller.update(cx, |t, cx| t.flip(&flip_lead, n, d, cx));
                    } else if expanded && max > 0.5 {
                        // Expanded and still too long, the wheel reads on
                        // down its message.
                        cx.stop_propagation();
                        scroller.update(cx, |t, cx| {
                            let entry = t.chrono_cards.entry(scrolled_id.clone()).or_default();
                            let to = (entry.0 - d).clamp(0.0, max);
                            if (to - entry.0).abs() > 0.01 {
                                entry.0 = to;
                                cx.notify();
                            }
                        });
                    }
                })
                .child(content)
                .child(ends)
                .child(corner);
            let el = div()
                .absolute()
                .left(px(left))
                .top(px(top))
                .w(px(w + PLATE * PLATES))
                .h(px(h + PLATE * PLATES))
                .opacity(alpha * if expanded { 1.0 } else { others })
                .children(plates)
                .child(card)
                .into_any_element();
            // The expanded one over the rest.
            if expanded {
                big = Some(el);
            } else {
                out.push(el);
            }
        }
        out.extend(big);
        out
    }

    /// The cards' commits' messages and line stats, asked for once.
    pub(super) fn want_cards(&mut self, path: &Path, rows: &[usize], cx: &mut Context<Self>) {
        for &row in rows {
            self.request_message(path, row, cx);
            self.request_stat(path, row, cx);
        }
    }
}

/// A card expanded over its row: whose row, the newest commit of its
/// stack (which names it), and its growing or shrinking.
pub(super) struct Big {
    path: PathBuf,
    lead: String,
    morph: Chrono,
    /// The stack's commits, newest first, and its card's left edge, px
    /// from the strip's left end: where the stack opens.
    ids: Vec<String>,
    left: f32,
}

/// A commit's lines added and removed as `n` blocks `size` px square, as
/// GitHub shows them: green for added, red for removed, grey for the rest
/// of a small change.
fn diff_blocks(stat: Option<Stat>, n: u32, size: f32, colors: &Colors, p: &Palette) -> AnyElement {
    let (green, red) = match stat {
        Some(s) if s.added + s.removed > 0 => {
            let total = s.added + s.removed;
            // A small change fills only some of the blocks.
            let filled = (n as f32 * (total as f32 / 50.0).min(1.0)).ceil().max(1.0) as u32;
            let green = ((s.added as f32 / total as f32) * filled as f32).round() as u32;
            (green, filled - green)
        }
        _ => (0, 0),
    };
    div()
        .flex()
        .flex_none()
        .gap(px(1.0))
        .children((0..n).map(|i| {
            let color = if i < green {
                colors.added
            } else if i < green + red {
                colors.removed
            } else {
                p.hover
            };
            div().size(px(size)).rounded(px(1.0)).bg(color)
        }))
        .into_any_element()
}

/// The stack view's head line: the repo, the count and ✕.
const STACK_HEAD: f32 = 26.0;
/// A folded commit's line in the stack view.
const STACK_LINE: f32 = 22.0;

impl Timelines {
    /// The panel's stack view while a card's stack is open: over the whole
    /// list, everything else gone, the stack top to bottom at its card's
    /// place, newest first. The commit picked is open to its whole card,
    /// the rest a line each; Ctrl+wheel moves along, a click on a line
    /// picks it, the wheel scrolls a stack too tall for the screen, and
    /// ✕ or a click beside it shuts it.
    pub fn stack_view(
        this: &Entity<Timelines>,
        p: &Palette,
        dark: bool,
        cx: &App,
    ) -> Option<AnyElement> {
        let t = this.read(cx);
        let b = t.chrono_big.as_ref()?;
        let (e, moving) = b.morph.shown(Instant::now());
        if e <= 0.0 {
            return None;
        }
        let g = t.slots.get(&b.path)?.graph.clone()?;
        let colors = Colors::new(dark, p);
        let rows: Vec<usize> = b
            .ids
            .iter()
            .filter_map(|id| g.commits.iter().position(|c| &c.id == id))
            .collect();
        let n = rows.len();
        let pick = t
            .chrono_pick
            .get(&b.lead)
            .copied()
            .unwrap_or(0)
            .min(n.saturating_sub(1));
        let name = b
            .path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let unix_now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs() as i64);
        let web = g.info.web.clone();
        let deck = t.chrono_deck;
        // The stack's biggest change, which each one's size is set beside.
        let biggest = rows
            .iter()
            .filter_map(|&r| t.stats.get(&g.commits[r].id))
            .map(|s| s.added + s.removed)
            .max()
            .unwrap_or(0);
        let mut items: Vec<AnyElement> = Vec::new();
        for (k, &row) in rows.iter().enumerate() {
            let c = &g.commits[row];
            let color = colors.node(&g, row);
            // As a deck only the picked commit is open; as a list, all.
            if k == pick || !deck {
                let mut lines = t
                    .commit_card(&g, row, &b.path, &colors, p, true)
                    .unwrap_or_default();
                if let Some(web) = &web {
                    let url = format!("{web}/commit/{}", c.id);
                    lines.push(
                        div()
                            .flex()
                            .child(
                                div()
                                    .id(ElementId::Name(format!("stack-web-{}", c.id).into()))
                                    .text_color(colors.trunk)
                                    .cursor_pointer()
                                    .hover(|d| d.underline())
                                    .on_click(move |_, _, cx| cx.open_url(&url))
                                    .child(if web.contains("github.com") {
                                        "Open on GitHub ↗"
                                    } else {
                                        "Open in the browser ↗"
                                    }),
                            )
                            .into_any_element(),
                    );
                }
                // How big a change it is, at a glance: its lines added and
                // removed as blocks, and its size beside the stack's biggest.
                let stat = t.stats.get(&c.id).copied();
                let changed = stat.map_or(0, |s| s.added + s.removed);
                let share = if biggest > 0 {
                    changed as f32 / biggest as f32
                } else {
                    0.0
                };
                let graphic = div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(diff_blocks(stat, 10, 8.0, &colors, p))
                            .child(div().text_xs().text_color(p.muted).child(stat.map_or_else(
                                String::new,
                                |s| {
                                    format!(
                                        "{} file{}",
                                        s.files,
                                        if s.files == 1 { "" } else { "s" }
                                    )
                                },
                            ))),
                    )
                    .when(n > 1, |d| {
                        d.child(
                            div().h(px(3.0)).w_full().rounded_full().bg(p.hover).child(
                                div()
                                    .h_full()
                                    .rounded_full()
                                    .bg(color)
                                    .w(gpui::relative(share.clamp(0.02, 1.0))),
                            ),
                        )
                    });
                items.push(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .p(px(CARD_PAD))
                        .rounded_md()
                        .border_1()
                        .border_color(if k == pick {
                            color.opacity(0.7)
                        } else {
                            p.border
                        })
                        .bg(p.bg)
                        .when(k == pick, |d| d.shadow_md())
                        .child(graphic)
                        .children(lines)
                        .into_any_element(),
                );
            } else {
                let picker = this.clone();
                let lead = b.lead.clone();
                // Set back behind the front card: further and fainter the
                // farther it is from it, its header still readable.
                let far = (k as i64 - pick as i64).unsigned_abs() as f32;
                let (inset, fade) = ((far * 4.0).min(16.0), (1.0 - 0.14 * far).max(0.4));
                items.push(
                    div()
                        .id(ElementId::Name(format!("stack-line-{}", c.id).into()))
                        .h(px(STACK_LINE))
                        .mx(px(inset))
                        .flex()
                        .items_center()
                        .gap_2()
                        .px(px(CARD_PAD))
                        .rounded_md()
                        .border_1()
                        .border_color(p.border)
                        .bg(p.bg)
                        .opacity(fade)
                        .cursor_pointer()
                        .hover(|d| d.bg(p.hover).opacity(1.0))
                        .child(div().size(px(7.0)).rounded_full().bg(color).flex_none())
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .text_xs()
                                .text_color(p.text)
                                .child(c.subject.clone()),
                        )
                        .child(diff_blocks(t.stats.get(&c.id).copied(), 5, 5.0, &colors, p))
                        .child(
                            div()
                                .flex_none()
                                .text_xs()
                                .text_color(p.muted)
                                .child(crate::history::ago(unix_now, c.time)),
                        )
                        .on_click(move |_, _, cx| {
                            picker.update(cx, |t, cx| {
                                t.chrono_pick.insert(lead.clone(), k);
                                cx.notify();
                            });
                        })
                        .into_any_element(),
                );
            }
        }
        let scroll = t.chrono_stack_scroll;
        let (measure, scroller, closer, outside, moder) = (
            this.clone(),
            this.clone(),
            this.clone(),
            this.clone(),
            this.clone(),
        );
        let (want_path, want_rows) = (b.path.clone(), rows.clone());
        // Where in time each of its commits is, between its oldest and its
        // newest: the one picked lit.
        let times: Vec<(i64, Hsla)> = rows
            .iter()
            .map(|&r| (g.commits[r].time, colors.node(&g, r)))
            .collect();
        let muted = p.muted;
        let span = canvas(
            |_, _, _| (),
            move |bounds, _, window, _| {
                let (lo, hi) = times
                    .iter()
                    .fold((i64::MAX, i64::MIN), |(lo, hi), &(t, _)| {
                        (lo.min(t), hi.max(t))
                    });
                let (l, r) = (
                    f32::from(bounds.left()) + 5.0,
                    f32::from(bounds.right()) - 5.0,
                );
                let y = f32::from(bounds.center().y);
                let s = window.scale_factor();
                let y = super::ink::pos(s, y, 1.0);
                super::ink::line(window, (l, y), (r, y), 1.0, muted.opacity(0.35), None);
                for (k, &(time, color)) in times.iter().enumerate() {
                    let at = if hi > lo {
                        (hi - time) as f32 / (hi - lo) as f32
                    } else {
                        0.0
                    };
                    // Newest at the right, as on the timeline.
                    let x = r - (r - l) * at;
                    let rad = if k == pick { 4.0 } else { 2.5 };
                    super::ink::circle(window, (x, y), rad, Some(color), None);
                }
            },
        )
        .h(px(12.0))
        .w_full();
        let (lead, len) = (b.lead.clone(), n);
        let left = b.left.max(0.0);
        let list = div()
            .absolute()
            .left_0()
            .right_0()
            .top(px(-scroll))
            .flex()
            .flex_col()
            .gap_1()
            .children(items)
            .child(
                canvas(
                    move |bounds, _, cx| {
                        let h = f32::from(bounds.size.height);
                        measure.update(cx, |t, cx| {
                            t.want_cards(&want_path, &want_rows, cx);
                            if (t.chrono_stack_h - h).abs() > 0.5 {
                                t.chrono_stack_h = h;
                                cx.notify();
                            }
                        });
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            );
        let head = div()
            .h(px(STACK_HEAD))
            .flex()
            .items_center()
            .gap_2()
            .px(px(CARD_PAD))
            .text_xs()
            .text_color(p.muted)
            .child(div().flex_1().child(format!(
                "{name} · {n} commit{}",
                if n == 1 { "" } else { "s" }
            )))
            .child(
                div()
                    .id("stack-mode")
                    .px_1()
                    .h(px(18.0))
                    .flex()
                    .items_center()
                    .rounded_sm()
                    .cursor_pointer()
                    .hover(|d| d.bg(p.hover).text_color(p.text))
                    .child(if deck { "Deck" } else { "List" })
                    .tooltip(crate::view::tip(
                        vec![("A deck: the picked commit in front. A list: every commit open, scrolled".to_string(), p.text)],
                        p,
                    ))
                    .on_click(move |_, _, cx| {
                        moder.update(cx, |t, cx| {
                            t.chrono_deck = !t.chrono_deck;
                            cx.notify();
                        });
                    }),
            )
            .child(
                div()
                    .id("stack-close")
                    .size(px(18.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_sm()
                    .cursor_pointer()
                    .hover(|d| d.bg(p.hover).text_color(p.text))
                    .child("✕")
                    .on_click(move |_, _, cx| {
                        closer.update(cx, |t, cx| t.shut_any_big(cx));
                    }),
            );
        let column = div()
            .id("stack-column")
            .absolute()
            .left(px(left))
            .top(px(CARD_PAD + (1.0 - e) * 12.0))
            .bottom(px(CARD_PAD))
            .w(px(CARD_W))
            .flex()
            .flex_col()
            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_scroll_wheel(move |ev: &ScrollWheelEvent, window, cx: &mut App| {
                cx.stop_propagation();
                let d = f32::from(ev.delta.pixel_delta(px(FLIP_NOTCH)).y);
                scroller.update(cx, |t, cx| {
                    // As a list, every commit open, the wheel only scrolls.
                    if ev.modifiers.control && t.chrono_deck {
                        t.flip(&lead, len, d, cx);
                        // The one picked stays in sight.
                        let k = t.chrono_pick.get(&lead).copied().unwrap_or(0) as f32;
                        let top = k * (STACK_LINE + 4.0);
                        let view = f32::from(window.viewport_size().height) * 0.5;
                        if top < t.chrono_stack_scroll || top > t.chrono_stack_scroll + view {
                            t.chrono_stack_scroll = (top - STACK_LINE).max(0.0);
                        }
                    } else {
                        let most = (t.chrono_stack_h - STACK_LINE * 2.0).max(0.0);
                        t.chrono_stack_scroll = (t.chrono_stack_scroll - d).clamp(0.0, most);
                    }
                    cx.notify();
                });
            })
            .child(head)
            .when(n > 1, |d| {
                d.child(div().px(px(CARD_PAD)).pb_1().child(span))
            })
            .child(div().relative().flex_1().overflow_hidden().child(list));
        Some(
            div()
                .id("stack-view")
                .size_full()
                .relative()
                .occlude()
                .opacity(e)
                .bg(p.surface)
                .on_mouse_down(gpui::MouseButton::Left, move |_, _, cx| {
                    outside.update(cx, |t, cx| t.shut_any_big(cx));
                })
                .child(column)
                // Drawn again each frame while it fades in or out.
                .child(
                    canvas(
                        |_, _, _| (),
                        move |_, _, window, _| {
                            if moving {
                                window.request_animation_frame();
                            }
                        },
                    )
                    .absolute()
                    .size_0(),
                )
                .into_any_element(),
        )
    }

    /// The open stack shuts.
    pub(super) fn shut_any_big(&mut self, cx: &mut Context<Self>) {
        if let Some(path) = self.chrono_big.as_ref().map(|b| b.path.clone()) {
            self.shut_big(&path, cx);
        }
    }
}

/// How long a card takes to expand over its row, or shrink back.
const EXPAND: Duration = Duration::from_millis(220);
/// Px of wheel that flip a stack by one commit.
const FLIP_NOTCH: f32 = 20.0;

/// Px inside a card's edge.
const CARD_PAD: f32 = 8.0;

/// A tick's step on the ruler, seconds, and how its labels read.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Unit {
    Minutes(i64),
    Hours(i64),
    Days(i64),
    Months(i64),
    Years(i64),
}

/// The finest step whose ticks are at least `min_px` apart at `spp`.
pub(super) fn unit(spp: f32, min_px: f32) -> Unit {
    let secs = spp as f64 * min_px as f64;
    const STEPS: [Unit; 17] = [
        Unit::Minutes(1),
        Unit::Minutes(5),
        Unit::Minutes(15),
        Unit::Minutes(30),
        Unit::Hours(1),
        Unit::Hours(3),
        Unit::Hours(6),
        Unit::Hours(12),
        Unit::Days(1),
        Unit::Days(2),
        Unit::Days(7),
        Unit::Months(1),
        Unit::Months(3),
        Unit::Months(6),
        Unit::Years(1),
        Unit::Years(5),
        Unit::Years(10),
    ];
    STEPS
        .into_iter()
        .find(|u| u.approx_secs() >= secs)
        .unwrap_or(Unit::Years(10))
}

impl Unit {
    fn approx_secs(self) -> f64 {
        match self {
            Unit::Minutes(n) => n as f64 * 60.0,
            Unit::Hours(n) => n as f64 * 3_600.0,
            Unit::Days(n) => n as f64 * 86_400.0,
            Unit::Months(n) => n as f64 * 30.44 * 86_400.0,
            Unit::Years(n) => n as f64 * 365.25 * 86_400.0,
        }
    }
}

/// Days from 1970-01-01 to `y-m-d` (Howard Hinnant's days_from_civil).
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// `(y, m, d)` of day `days` from 1970-01-01.
fn civil(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// The ticks of `unit` from `from` to `to` (Unix seconds, local time
/// `offset` seconds ahead of UTC): each one's time and its label.
pub(super) fn ticks(unit: Unit, from: f64, to: f64, offset: i64) -> Vec<(i64, String)> {
    let mut out = Vec::new();
    let (from, to) = (from.floor() as i64 + offset, to.ceil() as i64 + offset);
    let label_day = |t: i64| {
        let (_, m, d) = civil(t.div_euclid(86_400));
        format!("{} {d}", MONTHS[(m - 1) as usize])
    };
    match unit {
        Unit::Minutes(_) | Unit::Hours(_) | Unit::Days(_) => {
            let step = unit.approx_secs() as i64;
            // Days and weeks from midnight; a week from a Monday.
            let base = match unit {
                Unit::Days(7) => 4 * 86_400,
                _ => 0,
            };
            let mut t = (from - base).div_euclid(step) * step + base;
            while t <= to && out.len() < 400 {
                if t >= from {
                    let secs = t.rem_euclid(86_400);
                    let label = if secs == 0 {
                        label_day(t)
                    } else {
                        format!("{:02}:{:02}", secs / 3_600, secs % 3_600 / 60)
                    };
                    out.push((t - offset, label));
                }
                t += step;
            }
        }
        Unit::Months(n) | Unit::Years(n) => {
            let months = if let Unit::Years(_) = unit { n * 12 } else { n };
            let (y0, m0, _) = civil(from.div_euclid(86_400));
            let mut k = (y0 * 12 + m0 - 1).div_euclid(months) * months;
            loop {
                let (y, m) = (k.div_euclid(12), k.rem_euclid(12) + 1);
                let t = days_from_civil(y, m, 1) * 86_400;
                if t > to || out.len() >= 400 {
                    break;
                }
                if t >= from {
                    let label = if m == 1 {
                        y.to_string()
                    } else {
                        MONTHS[(m - 1) as usize].to_string()
                    };
                    out.push((t - offset, label));
                }
                k += months;
            }
        }
    }
    out
}

/// Ticks on the ruler: each one's time and its label.
pub(super) type Ticks = Vec<(i64, String)>;

const DAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];

/// The weekday of local day `days` from 1970-01-01, 0 for Sunday.
pub(super) fn weekday(days: i64) -> usize {
    (days + 4).rem_euclid(7) as usize
}

/// The ruler's two tiers for fine ticks of `unit` from `from` to `to`
/// (Unix seconds, local time `offset` seconds ahead of UTC): the fine
/// ticks, labelled within the coarse ones, and the coarse ones (each
/// day, month or year), with the one the view starts inside first.
pub(super) fn tiers(unit: Unit, from: f64, to: f64, offset: i64) -> (Ticks, Ticks) {
    let fine = ticks(unit, from, to, offset)
        .into_iter()
        .map(|(t, _)| {
            let local = t + offset;
            let (y, m, d) = civil(local.div_euclid(86_400));
            let label = match unit {
                Unit::Minutes(_) | Unit::Hours(_) => {
                    let secs = local.rem_euclid(86_400);
                    format!("{:02}:{:02}", secs / 3_600, secs % 3_600 / 60)
                }
                Unit::Days(_) => d.to_string(),
                Unit::Months(_) => MONTHS[(m - 1) as usize].to_string(),
                Unit::Years(_) => y.to_string(),
            };
            (t, label)
        })
        .collect();
    let coarse = match unit {
        Unit::Minutes(_) | Unit::Hours(_) => Unit::Days(1),
        Unit::Days(_) => Unit::Months(1),
        Unit::Months(_) => Unit::Years(1),
        Unit::Years(_) => return (fine, Vec::new()),
    };
    let coarse = ticks(coarse, from - coarse.approx_secs() * 1.1, to, offset)
        .into_iter()
        .map(|(t, _)| {
            let local = t + offset;
            let days = local.div_euclid(86_400);
            let (y, m, d) = civil(days);
            let label = match unit {
                Unit::Minutes(_) | Unit::Hours(_) => format!(
                    "{} {} {d}, {y}",
                    DAYS[weekday(days)],
                    MONTHS[(m - 1) as usize]
                ),
                Unit::Days(_) => format!("{} {y}", MONTHS[(m - 1) as usize]),
                _ => y.to_string(),
            };
            (t, label)
        })
        .collect();
    (fine, coarse)
}

/// The span from `from` to `to` (Unix seconds, local time `offset`
/// seconds ahead of UTC) in words: "Mar 12 – Jun 3, 2026".
pub(super) fn span_words(from: f64, to: f64, offset: i64) -> String {
    let day = |t: f64| civil((t.floor() as i64 + offset).div_euclid(86_400));
    let ((y0, m0, d0), (y1, m1, d1)) = (day(from), day(to));
    let (a, b) = (MONTHS[(m0 - 1) as usize], MONTHS[(m1 - 1) as usize]);
    if (y0, m0, d0) == (y1, m1, d1) {
        format!("{a} {d0}, {y0}")
    } else if y0 == y1 {
        format!("{a} {d0} – {b} {d1}, {y1}")
    } else {
        format!("{a} {d0}, {y0} – {b} {d1}, {y1}")
    }
}

/// What one fine tick of `unit` is, in words.
pub(super) fn unit_words(unit: Unit) -> String {
    let n = |n: i64, one: &str, many: &str| {
        if n == 1 {
            one.to_string()
        } else {
            format!("{n} {many}")
        }
    };
    match unit {
        Unit::Minutes(k) => n(k, "minute", "minutes"),
        Unit::Hours(k) => n(k, "hour", "hours"),
        Unit::Days(7) => "week".to_string(),
        Unit::Days(k) => n(k, "day", "days"),
        Unit::Months(k) => n(k, "month", "months"),
        Unit::Years(k) => n(k, "year", "years"),
    }
}

/// Seconds local time is ahead of UTC now.
#[cfg(windows)]
pub(super) fn local_offset() -> i64 {
    use windows_sys::Win32::System::SystemInformation::{GetLocalTime, GetSystemTime};
    let mut l = unsafe { std::mem::zeroed() };
    let mut u = unsafe { std::mem::zeroed() };
    unsafe {
        GetLocalTime(&mut l);
        GetSystemTime(&mut u);
    }
    let secs = |t: &windows_sys::Win32::Foundation::SYSTEMTIME| {
        days_from_civil(t.wYear as i64, t.wMonth as i64, t.wDay as i64) * 86_400
            + t.wHour as i64 * 3_600
            + t.wMinute as i64 * 60
    };
    // To the quarter hour, which every zone keeps to.
    ((secs(&l) - secs(&u)) as f64 / 900.0).round() as i64 * 900
}

#[cfg(not(windows))]
pub(super) fn local_offset() -> i64 {
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ruler_tiers() {
        // 2025-12-02 12:00 UTC, an hour ahead locally.
        let t = 1_764_676_800.0;
        let (fine, coarse) = tiers(Unit::Days(1), t - 10.0 * 86_400.0, t, 3_600);
        assert_eq!(fine[0].1, "23");
        assert_eq!(coarse.last().unwrap().1, "Dec 2025");
        let (_, coarse) = tiers(Unit::Hours(3), t - 86_400.0, t, 3_600);
        assert_eq!(coarse.last().unwrap().1, "Tue Dec 2, 2025");
        assert_eq!(
            span_words(t - 4.0 * 86_400.0, t, 3_600),
            "Nov 28 – Dec 2, 2025"
        );
        assert_eq!(unit_words(Unit::Days(7)), "week");
    }

    #[test]
    fn cards_stack_until_they_fit_side_by_side() {
        // Three commits close together, one far older.
        let g = groups(&[(0, 600.0), (1, 560.0), (2, 500.0), (3, 100.0)], 640.0);
        assert_eq!(g.len(), 2);
        assert_eq!(g[0].rows, vec![0, 1, 2]);
        assert_eq!(g[1].rows, vec![3]);
        // The newest card stays inside the strip, the older clear of it.
        assert!(g[0].left + CARD_W <= 640.0);
        assert!(g[1].left + CARD_W + CARD_GAP <= g[0].left + 0.01);
        // Spread apart, each has its own.
        let g = groups(&[(0, 900.0), (1, 600.0), (2, 300.0)], 1000.0);
        assert_eq!(g.len(), 3);
    }

    #[test]
    fn zoom_settles_on_a_day_then_goes_on_past_it() {
        let room = 300.0;
        let day = 86_400.0 / room;
        // Zooming out across a day stops on it.
        assert_eq!(snap(day / 1.5, day * 1.2, room), day);
        // Landing near one settles on it.
        assert_eq!(snap(day * 1.4, day * 1.1, room), day);
        // From it, the next step leaves it.
        assert_eq!(snap(day, day * 1.3, room), day * 1.3);
        // Far from any, nothing changes.
        assert_eq!(snap(day * 2.0, day * 2.6, room), day * 2.6);
    }

    #[test]
    fn civil_round_trips() {
        for days in [-1000, 0, 1, 59, 365, 10_957, 20_000, 20_789] {
            let (y, m, d) = civil(days);
            assert_eq!(days_from_civil(y, m, d), days);
        }
        assert_eq!(civil(0), (1970, 1, 1));
    }

    #[test]
    fn push_spreads_its_commits() {
        let set = Arc::new(Pushed {
            ids: vec!["a".into(), "b".into(), "c".into()],
            times: vec![1000.0, 1000.0, 1010.0],
        });
        let mut s = Scale::plain(2.0, 0.0, 1100.0);
        let shut = s.clone();
        s.spread = Some(Spread { set, e: 1.0 });
        // The newest stays; the others a card apart, older ones moved on.
        let c = s.x_id(1000.0, 1010.0, "c");
        assert_eq!(c, shut.x(1000.0, 1010.0));
        assert_eq!(s.x_id(1000.0, 1000.0, "b"), c - SPREAD);
        assert_eq!(s.x_id(1000.0, 1000.0, "a"), c - 2.0 * SPREAD);
        assert_eq!(s.x(1000.0, 1011.0), shut.x(1000.0, 1011.0));
        assert!((s.x(1000.0, 999.0) - (c - 2.0 * SPREAD - 0.5)).abs() < 1e-3);
        for t in [900.0, 1005.0, 1050.0] {
            assert!((s.time(1000.0, s.x(1000.0, t)) - t).abs() < 1e-3);
        }
    }

    #[test]
    fn scale_maps_time_both_ways() {
        let s = Scale::plain(60.0, 30.0, 1_000_000.0);
        let x = s.x(400.0, 994_000.0);
        assert!((s.time(400.0, x) - 994_000.0).abs() < 1e-3);
        assert!((s.x(400.0, 1_000_000.0) - (400.0 - PAD + 30.0)).abs() < 1e-3);
    }

    #[test]
    fn units_grow_with_zoom() {
        assert_eq!(unit(1.0, 60.0), Unit::Minutes(1));
        assert_eq!(unit(60.0, 60.0), Unit::Hours(1));
        assert_eq!(unit(86_400.0, 60.0), Unit::Months(3));
    }

    #[test]
    fn day_ticks_land_on_local_midnight() {
        // 2026-12-01 00:00 UTC, an hour ahead.
        let t0 = days_from_civil(2026, 12, 1) * 86_400;
        let ticks = ticks(Unit::Days(1), t0 as f64, (t0 + 2 * 86_400) as f64, 3_600);
        assert_eq!(ticks[0], (t0 + 86_400 - 3_600, "Dec 2".to_string()));
    }

    #[test]
    fn month_ticks_say_the_year_in_january() {
        let t0 = days_from_civil(2025, 11, 15) * 86_400;
        let t1 = days_from_civil(2026, 2, 15) * 86_400;
        let labels: Vec<String> = ticks(Unit::Months(1), t0 as f64, t1 as f64, 0)
            .into_iter()
            .map(|(_, l)| l)
            .collect();
        assert_eq!(labels, ["Dec", "2026", "Feb"]);
    }
}
