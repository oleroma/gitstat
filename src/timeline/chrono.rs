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
/// The closest and the farthest the ruler zooms: seconds per px. Closest,
/// a second is a card wide; side by side (the ruler's toggle) lays each
/// commit out in its own slot.
const MIN_SPP: f32 = 1.0 / SLOT;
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
#[derive(Clone, Copy)]
pub(super) struct Ruler {
    /// Seconds per logical px.
    spp: f32,
    /// Px the ruler is panned into the past from `anchor`'s place, PAD in
    /// from the strip's right end: in f64, as zoomed into a second, years
    /// back are tens of billions of px.
    pan: f64,
    /// The newest commit's time among the open rows: what sits at the
    /// right end, unpanned.
    anchor: f64,
    /// A zoom or an anchor's change glides: from what, since when.
    glide: Option<(f32, f64, f64, Instant, Duration)>,
    /// What a zoom keeps put while it glides: a time, at `x` px from the
    /// left end of a strip `right` px wide.
    pivot: Option<Pivot>,
    /// Laid out as a strip of slots rather than in time, and how.
    level: Option<Level>,
    /// A change of layout on its way: from which, at what pan.
    shift: Option<Shift>,
    /// The level side by side lays out at, kept while in time.
    side: Level,
}

/// How the strip lays its commits out side by side: each commit in its
/// own slot, a card wide, or each hour, day, week, month or year in one,
/// its commits stacked there.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Level {
    Each,
    Hour,
    Day,
    Week,
    Month,
    Year,
}

impl Level {
    pub const ALL: [Level; 6] = [
        Level::Each,
        Level::Hour,
        Level::Day,
        Level::Week,
        Level::Month,
        Level::Year,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Level::Each => "each",
            Level::Hour => "hour",
            Level::Day => "day",
            Level::Week => "week",
            Level::Month => "month",
            Level::Year => "year",
        }
    }

    /// The next finer level, which a zoom in goes to.
    fn finer(self) -> Option<Level> {
        let i = Level::ALL.iter().position(|&l| l == self)?;
        i.checked_sub(1).map(|i| Level::ALL[i])
    }

    /// The next coarser level, which a zoom out goes to.
    fn coarser(self) -> Option<Level> {
        let i = Level::ALL.iter().position(|&l| l == self)?;
        Level::ALL.get(i + 1).copied()
    }

    /// Where the slot holding `time` starts (local time `offset` seconds
    /// ahead of UTC): for `Each`, the commit's own moment.
    fn start(self, time: f64, offset: i64) -> f64 {
        let local = time.floor() as i64 + offset;
        let days = local.div_euclid(86_400);
        let day = match self {
            Level::Each => return time,
            Level::Hour => return (local.div_euclid(3_600) * 3_600 - offset) as f64,
            Level::Day => days,
            Level::Week => days - ((weekday(days) + 6) % 7) as i64,
            Level::Month => {
                let (y, m, _) = civil(days);
                days_from_civil(y, m, 1)
            }
            Level::Year => {
                let (y, _, _) = civil(days);
                days_from_civil(y, 1, 1)
            }
        };
        (day * 86_400 - offset) as f64
    }
}

/// The slots of the open rows at each level, and what they were made
/// from.
pub(super) type Layouts =
    std::cell::RefCell<std::collections::HashMap<Level, (Vec<(usize, i64)>, Arc<Slots>)>>;

/// What a slot of `level` starting at `start` (local time `offset`
/// seconds ahead of UTC) says on the ruler, and the span around it the
/// ruler's coarse tier marks: its key, and what it says.
pub(super) fn slot_words(level: Level, start: f64, offset: i64) -> (String, i64, String) {
    let local = start.floor() as i64 + offset;
    let days = local.div_euclid(86_400);
    let (y, m, d) = civil(days);
    let mon = MONTHS[(m - 1) as usize];
    let secs = local.rem_euclid(86_400);
    match level {
        Level::Each => (
            format!(
                "{:02}:{:02}:{:02}",
                secs / 3_600,
                secs % 3_600 / 60,
                secs % 60
            ),
            days,
            format!("{} {mon} {d}, {y}", DAYS[weekday(days)]),
        ),
        Level::Hour => (
            format!("{:02}:00", secs / 3_600),
            days,
            format!("{} {mon} {d}, {y}", DAYS[weekday(days)]),
        ),
        Level::Day => (
            format!("{} {d}", DAYS[weekday(days)]),
            y * 12 + m,
            format!("{mon} {y}"),
        ),
        Level::Week => (format!("{mon} {d}"), y * 12 + m, format!("{mon} {y}")),
        Level::Month => (mon.to_string(), y, y.to_string()),
        Level::Year => (y.to_string(), 0, String::new()),
    }
}

/// A change of layout: from `from` (None: in time) at `pan`, how far.
#[derive(Clone, Copy)]
struct Shift {
    from: Option<Level>,
    pan: f64,
    morph: Chrono,
}

/// Px between slots: a card and the gap between cards, and a hair more so
/// that neighbours never stack.
pub const SLOT: f32 = CARD_W + CARD_GAP + 2.0;

/// The slots of a strip laid out side by side: where each starts,
/// oldest first.
#[derive(Debug, PartialEq)]
pub struct Slots {
    pub level: Level,
    pub starts: Vec<f64>,
}

impl Slots {
    /// The slot `time` falls in.
    fn index(&self, time: f64) -> usize {
        self.starts
            .partition_point(|&t| t <= time)
            .saturating_sub(1)
    }
}

/// The layout a change of layout leaves: its slots (None: in time), its
/// pan, and how far the change has come.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Was {
    pub slots: Option<Arc<Slots>>,
    pub pan: f64,
    pub e: f32,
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
            level: None,
            shift: None,
            side: Level::Each,
        }
    }
}

/// The ruler as drawn at a moment: seconds per px, pan and anchor; laid
/// out in slots instead, and the layout it is changing from.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Scale {
    pub spp: f32,
    pub pan: f64,
    pub anchor: f64,
    pub slots: Option<Arc<Slots>>,
    pub was: Option<Was>,
}

impl Scale {
    pub fn plain(spp: f32, pan: f64, anchor: f64) -> Self {
        Self {
            spp,
            pan,
            anchor,
            slots: None,
            was: None,
        }
    }

    fn lay(&self, slots: Option<&Slots>, pan: f64, right: f32, time: f64) -> f32 {
        let end = (right - PAD) as f64 + pan;
        match slots {
            None => (end - (self.anchor - time) / self.spp as f64) as f32,
            Some(s) => {
                // The newest slot's card ends at the strip's end, so no
                // card is pushed into its neighbour's place.
                let end = (right - SLOT / 2.0) as f64 + pan;
                let n = s.starts.len();
                let i = s.index(time);
                (end - SLOT as f64 * n.saturating_sub(1 + i) as f64) as f32
            }
        }
    }

    /// Where `time` sits on a strip whose right end is at `right`: on the
    /// way between two layouts, between where each puts it.
    pub fn x(&self, right: f32, time: f64) -> f32 {
        let to = self.lay(self.slots.as_deref(), self.pan, right, time);
        match &self.was {
            Some(w) if w.e < 1.0 => {
                let from = self.lay(w.slots.as_deref(), w.pan, right, time);
                from + (to - from) * w.e
            }
            _ => to,
        }
    }

    /// The time at `x` on a strip whose right end is at `right`: in slots,
    /// where the slot there starts.
    pub fn time(&self, right: f32, x: f32) -> f64 {
        let back = (right - PAD - x) as f64 + self.pan;
        match &self.slots {
            None => self.anchor - back * self.spp as f64,
            Some(s) if !s.starts.is_empty() => {
                let back = (right - SLOT / 2.0 - x) as f64 + self.pan;
                let n = s.starts.len() as f64;
                let i = ((n - 1.0) - (back / SLOT as f64).round()).clamp(0.0, n - 1.0);
                s.starts[i as usize]
            }
            Some(_) => self.anchor,
        }
    }

    /// How far it is laid out in slots: 0 in time, 1 in slots.
    pub fn slotted(&self) -> f32 {
        let to = if self.slots.is_some() { 1.0 } else { 0.0 };
        match &self.was {
            Some(w) if w.e < 1.0 => {
                let from = if w.slots.is_some() { 1.0 } else { 0.0 };
                from + (to - from) * w.e
            }
            _ => to,
        }
    }
}

/// When the commit at `row` of `g` was made, to the second, and placed
/// within its second: commits made in the same second share it evenly,
/// in their order (the oldest first), so a zoom into the second parts
/// them.
pub(super) fn moment(g: &RepoGraph, row: usize) -> f64 {
    let Some(c) = g.commits.get(row) else {
        return 0.0;
    };
    let same = |r: &usize| g.commits[*r].time == c.time;
    // Newer rows come first.
    let newer = (0..row).rev().take_while(same).count();
    let older = (row + 1..g.commits.len()).take_while(same).count();
    let n = newer + older + 1;
    c.time as f64 + older as f64 / n as f64
}

impl Ruler {
    pub(super) fn shown(&self, now: Instant) -> (Scale, bool) {
        let to = Scale::plain(self.spp, self.pan, self.anchor);
        let Some((spp, pan, anchor, start, over)) = self.glide else {
            return (to, false);
        };
        let t = progress(start, now, over);
        if t >= 1.0 {
            return (to, false);
        }
        // Zoomed in steps of a ratio: glides evenly in its log.
        let spp = (spp.ln() + (self.spp.ln() - spp.ln()) * t).exp();
        let anchor = anchor + (self.anchor - anchor) * t as f64;
        let mut s = Scale::plain(spp, pan + (self.pan - pan) * t as f64, anchor);
        // A zoom: its pivot stays exactly where it is on every frame, not
        // only where the glide ends.
        if let Some(p) = self.pivot {
            s.pan = 0.0;
            s.pan = (p.x - s.x(p.right, p.time)) as f64;
        }
        (s, true)
    }

    fn glide_from(&mut self, now: Instant, over: Duration) {
        let (s, _) = self.shown(now);
        self.glide = Some((s.spp, s.pan, s.anchor, now, over));
        self.pivot = None;
    }

    /// Whatever glides ends where it shows at `now`.
    fn settle(&mut self, now: Instant) {
        let (s, _) = self.shown(now);
        self.spp = s.spp;
        self.pan = s.pan;
        self.anchor = s.anchor;
        self.glide = None;
        self.pivot = None;
    }
}

/// A press on an open row: a drag pans the ruler, a press let go where it
/// went down is a click.
pub(super) struct Press {
    pub path: PathBuf,
    pub x: f32,
    pub pan: f64,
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
            || self.ruler.shift.is_some_and(|s| s.morph.shown(now).1)
            || self.big_moving(now)
    }

    /// The ruler as it shows now: side by side in slots, and on
    /// its way from one layout to another.
    pub(super) fn scale(&self, now: Instant) -> (Scale, bool) {
        let (mut s, moving) = self.ruler.shown(now);
        s.slots = self.ruler.level.map(|l| self.slots_for(l));
        let mut shifting = false;
        if let Some(sh) = self.ruler.shift {
            let (e, going) = sh.morph.shown(now);
            shifting = going;
            if e < 1.0 {
                s.was = Some(Was {
                    slots: sh.from.map(|l| self.slots_for(l)),
                    pan: sh.pan,
                    e,
                });
            }
        }
        (s, moving || shifting)
    }

    /// The slots of the open rows' commits at `level`, kept until their
    /// history changes.
    fn slots_for(&self, level: Level) -> Arc<Slots> {
        let rows: Vec<&RepoGraph> = self
            .chrono
            .iter()
            .filter(|(_, c)| c.open)
            .filter_map(|(p, _)| self.slots.get(p)?.graph.as_deref())
            .collect();
        let key: Vec<(usize, i64)> = rows
            .iter()
            .map(|g| (g.commits.len(), g.commits.first().map_or(0, |c| c.time)))
            .collect();
        if let Some((k, s)) = self.chrono_layouts.borrow().get(&level)
            && *k == key
        {
            return s.clone();
        }
        let offset = local_offset();
        let mut starts: Vec<f64> = rows
            .iter()
            .flat_map(|g| (0..g.commits.len()).map(|r| level.start(moment(g, r), offset)))
            .collect();
        starts.sort_by(f64::total_cmp);
        starts.dedup();
        let s = Arc::new(Slots { level, starts });
        self.chrono_layouts
            .borrow_mut()
            .insert(level, (key, s.clone()));
        s
    }

    /// The layout: in time (None), or in slots at a level; changed about
    /// `x` px along a strip `right` px wide, where what shows stays put.
    fn lay_out(&mut self, to: Option<Level>, x: f32, right: f32, cx: &mut Context<Self>) {
        if self.ruler.level == to {
            return;
        }
        let now = Instant::now();
        let (shown, _) = self.scale(now);
        let time = shown.time(right, x);
        self.ruler.settle(now);
        let from = (self.ruler.level, self.ruler.pan);
        self.ruler.level = to;
        if let Some(l) = to {
            self.ruler.side = l;
        }
        let mut new = Scale::plain(self.ruler.spp, 0.0, self.ruler.anchor);
        new.slots = to.map(|l| self.slots_for(l));
        self.ruler.pan = (x - new.x(right, time)) as f64;
        self.ruler.shift = Some(Shift {
            from: from.0,
            pan: from.1,
            morph: Chrono {
                open: true,
                from: 0.0,
                start: now,
                over: MORPH,
            },
        });
        self.ruler_pivot = None;
        self.chrono_more(cx);
        self.unhover();
        cx.notify();
    }

    /// The strip laid out in time, or side by side, at the level it had
    /// there: the ruler's toggle, about the middle of the strip.
    pub(super) fn toggle_side(&mut self, cx: &mut Context<Self>) {
        let to = match self.ruler.level {
            Some(_) => None,
            None => Some(self.ruler.side),
        };
        self.set_layout(to, cx);
    }

    /// The strip laid out in time, or in slots at `level`, from the ruler's
    /// buttons: about the middle of the strip.
    pub(super) fn set_layout(&mut self, to: Option<Level>, cx: &mut Context<Self>) {
        let width = self.chrono_width;
        if width > 0.0 {
            self.lay_out(to, width / 2.0, width, cx);
        }
    }

    /// The layout the strip has, or goes to.
    pub(super) fn layout(&self) -> Option<Level> {
        self.ruler.level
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
                    level: self.ruler.level,
                    side: self.ruler.side,
                    shift: None,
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
    pub(super) fn zoom_about(
        &mut self,
        notches: f32,
        (time, home): (f64, f32),
        cx: &mut Context<Self>,
    ) {
        let width = self.chrono_width;
        if width <= 0.0 {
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
        let (at, _) = self.scale(now);
        let x = at.x(width, time);
        let x = if (0.0..=width).contains(&x) {
            x
        } else {
            home.clamp(0.0, width)
        };
        self.zoom(notches, x, width, cx);
    }

    /// Ctrl+wheel on a dot: zooms about its commit, at `time` (its
    /// moment), which stays exactly where it is; held while the wheel
    /// turns.
    pub(super) fn zoom_on(&mut self, notches: f32, time: f64, cx: &mut Context<Self>) {
        let width = self.chrono_width;
        if width <= 0.0 {
            return;
        }
        let now = Instant::now();
        self.ruler_pivot = Some((time, now));
        let (at, _) = self.scale(now);
        self.zoom(notches, at.x(width, time), width, cx);
    }

    /// Zooms the ruler by `notches` of the wheel (up zooms in), keeping the
    /// time at `x` (px from the left end of a strip `right` px wide) put.
    pub(super) fn zoom(&mut self, notches: f32, x: f32, right: f32, cx: &mut Context<Self>) {
        let now = Instant::now();
        self.chrono_width = right;
        // Not while the layout changes: one notch, one step.
        if self.ruler.shift.is_some_and(|s| s.morph.shown(now).1) {
            return;
        }
        if let Some(level) = self.ruler.level {
            // Side by side, zooming in goes finer, down to each commit, and
            // zooming out coarser, up to a year: never back to time, which
            // only the toggle does.
            let to = if notches > 0.0 {
                level.finer()
            } else if notches < 0.0 {
                level.coarser()
            } else {
                None
            };
            if let Some(to) = to {
                self.lay_out(Some(to), x, right, cx);
            }
            return;
        }
        let to = (self.ruler.spp / ZOOM_STEP.powf(notches)).clamp(MIN_SPP, MAX_SPP);
        let mut to = snap(self.ruler.spp, to, (right - 2.0 * PAD).max(STEP));
        if to > self.ruler.spp {
            // Zoomed out no further than the whole history across the strip.
            to = to.min(self.max_spp(right).max(self.ruler.spp));
        }
        if (to - self.ruler.spp).abs() < f32::EPSILON {
            // The deepest zoom (a second a card) or the widest: it stays.
            return;
        }
        // The time shown at `x` now stays there, through the glide and
        // after: past the newest end too, rather than move.
        let (shown, _) = self.scale(now);
        let time = shown.time(right, x);
        let new = Scale::plain(to, 0.0, self.ruler.anchor);
        self.ruler.glide_from(now, ZOOM_GLIDE);
        self.ruler.pivot = Some(Pivot { time, x, right });
        self.ruler.spp = to;
        self.ruler.pan = (x - new.x(right, time)) as f64;
        let (_, hi) = self.pan_bounds();
        if self.ruler.pan > hi {
            // Kept from going past the first commit: the pan glides there
            // with the zoom, rather than the pivot holding still and the
            // strip jumping back when it lands.
            self.ruler.pan = hi;
            self.ruler.pivot = None;
        }
        self.chrono_more(cx);
        self.unhover();
        cx.notify();
    }

    /// The pan the ruler may have: the open rows' newest commit kept in
    /// view on its left, and their oldest commit read so far on its right,
    /// so the strip never shows time before a repo's first commit (older
    /// history loads as that end comes near, and the bound moves with it).
    /// Past the newest end only as far as a zoom has already left it.
    fn pan_bounds(&self) -> (f64, f64) {
        let right = self.chrono_width;
        let mut top = None::<f64>;
        let mut oldest = None::<f64>;
        for (p, _) in self.chrono.iter().filter(|(_, c)| c.open) {
            let Some(g) = self.slots.get(p).and_then(|s| s.graph.as_deref()) else {
                continue;
            };
            if let Some(n) = newest(g) {
                let n = n as f64 + 0.999;
                top = Some(top.map_or(n, |t: f64| t.max(n)));
            }
            if let Some(last) = g.commits.iter().map(|c| c.time).min() {
                let last = last as f64;
                oldest = Some(oldest.map_or(last, |o: f64| o.min(last)));
            }
        }
        // Where they are, unpanned, in the layout the ruler goes to.
        let mut at = Scale::plain(self.ruler.spp, 0.0, self.ruler.anchor);
        at.slots = self.ruler.level.map(|l| self.slots_for(l));
        let floor = self.ruler.pan.min(0.0);
        let lo = top.map_or(floor, |n| floor.max((PAD - at.x(right, n)) as f64));
        let hi = oldest.map_or(f64::INFINITY, |o| {
            ((right - PAD - at.x(right, o)) as f64).max(lo)
        });
        (lo, hi)
    }

    /// The widest zoom, seconds per px, on a strip `right` px wide: once
    /// the open rows' whole history is loaded, all of it from their first
    /// commit to their newest fits the strip, and no wider.
    fn max_spp(&self, right: f32) -> f32 {
        let mut span = None::<(i64, i64)>;
        for (p, _) in self.chrono.iter().filter(|(_, c)| c.open) {
            let Some(g) = self.slots.get(p).and_then(|s| s.graph.as_deref()) else {
                continue;
            };
            if !g.end {
                return MAX_SPP;
            }
            let (Some(lo), Some(hi)) = (
                g.commits.iter().map(|c| c.time).min(),
                g.commits.iter().map(|c| c.time).max(),
            ) else {
                continue;
            };
            span = Some(span.map_or((lo, hi), |(a, b)| (a.min(lo), b.max(hi))));
        }
        span.map_or(MAX_SPP, |(lo, hi)| {
            ((hi - lo) as f32 / (right - 2.0 * PAD).max(STEP)).clamp(MIN_SPP, MAX_SPP)
        })
    }

    /// Pans the ruler to `pan` px into the past, at once (a drag).
    pub(super) fn pan_to(&mut self, pan: f64, cx: &mut Context<Self>) {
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
        self.chrono_more(cx);
        self.unhover();
        cx.notify();
    }

    /// Pans the ruler by `dx` px into the past, gliding (the wheel).
    pub(super) fn pan_by(&mut self, dx: f32, cx: &mut Context<Self>) {
        let now = Instant::now();
        self.ruler.glide_from(now, ZOOM_GLIDE);
        let (lo, hi) = self.pan_bounds();
        self.ruler.pan = (self.ruler.pan + dx as f64).clamp(lo, hi);
        self.chrono_more(cx);
        self.unhover();
        cx.notify();
    }

    /// Loads older history for open rows whose loaded commits end within
    /// reach of the strip's left end.
    fn chrono_more(&mut self, cx: &mut Context<Self>) {
        let (s, _) = self.scale(Instant::now());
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
        let pan = press.pan + (x - press.x) as f64;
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

/// The cards along a strip laid out in slots: one for each slot, holding
/// exactly the commits in it (a commit, or a day's, week's, month's or
/// year's), never merged with a neighbour's however near.
pub fn slot_groups(dots: &[(usize, f32)], width: f32) -> Vec<Group> {
    let mut dots: Vec<(usize, f32)> = dots
        .iter()
        .copied()
        .filter(|&(_, x)| x > -CARD_W && x < width + CARD_W)
        .collect();
    dots.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
    let mut out: Vec<Group> = Vec::new();
    for (row, x) in dots {
        if let Some(g) = out.last_mut()
            && (g.attach - x).abs() < 1.0
        {
            g.rows.push(row);
            continue;
        }
        out.push(Group {
            rows: vec![row],
            left: x - CARD_W / 2.0,
            attach: x,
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
        // A deck takes all the room it may, so that nothing in it moves
        // as it flips; a list, what it needs.
        let h = if self.chrono_deck {
            f32::MAX / 4.0
        } else {
            self.chrono_stacks.get(&b.lead).map_or(0.0, |s| s.1)
        };
        let whole = (h + STACK_HEAD + 2.0 * CARD_PAD).min(cap.max(CARD_H));
        e * (whole - CARD_H).max(0.0)
    }

    /// Expands the card led by `lead` over its row, or shuts it.
    pub(super) fn toggle_big(
        &mut self,
        path: &Path,
        lead: &str,
        (ids, left): (Vec<String>, f32),
        others: Vec<(String, Vec<String>, f32)>,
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
                    others,
                });
                self.chrono_stacks.clear();
                self.chrono_glides.borrow_mut().clear();
                self.chrono_focus = None;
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
                self.chrono_focus = None;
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
        // Grouped by day, week, month or year, a stack opens with its
        // neighbours in view.
        let neighbours: std::rc::Rc<Vec<(String, Vec<String>, f32)>> =
            std::rc::Rc::new(if self.ruler.level.is_some_and(|l| l != Level::Each) {
                groups
                    .iter()
                    .filter(|gr| gr.rows.len() > 1 && gr.left < width && gr.left + CARD_W > 0.0)
                    .filter_map(|gr| {
                        let ids: Vec<String> = gr
                            .rows
                            .iter()
                            .filter_map(|&r| g.commits.get(r).map(|c| c.id.clone()))
                            .collect();
                        Some((ids.first()?.clone(), ids, gr.left))
                    })
                    .collect()
            } else {
                Vec::new()
            });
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
            let neighbours = neighbours.clone();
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
            // Its corner: a stack's expand button, and its place in it.
            let corner = div()
                .absolute()
                .top(px(4.0))
                .right(px(4.0))
                .flex()
                .flex_col()
                .items_end()
                .gap_1()
                .when(n > 1 || expanded, |d| {
                    d.child(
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
                            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| {
                                cx.stop_propagation()
                            })
                            .on_click(move |_, _, cx| {
                                expander.update(cx, |t, cx| {
                                    t.toggle_big(
                                        &big_path,
                                        &big_lead,
                                        (stack_ids.clone(), stack_left),
                                        neighbours
                                            .iter()
                                            .filter(|(l, _, _)| *l != big_lead)
                                            .cloned()
                                            .collect(),
                                        cx,
                                    )
                                });
                            }),
                    )
                })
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
    /// Its neighbours' stacks, open beside it: each one's newest commit's
    /// id, its commits and its card's left edge.
    others: Vec<(String, Vec<String>, f32)>,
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
    /// One stack's column in the panel's stack view, newest first: as a
    /// deck, the commit picked in a frame that stands still, the rest a
    /// line each, the wheel flipping it; as a list, every commit open,
    /// the wheel flipping and Ctrl+wheel scrolling. A click on a line
    /// picks it; ✕ or a click beside the columns shuts the view.
    /// It is `lead`'s stack, its commits `ids`, at `left` px along the
    /// strip; the one the view was opened on has its mode and its close.
    /// Also whether its deck glides.
    #[allow(clippy::too_many_arguments)]
    fn stack_column(
        this: &Entity<Timelines>,
        t: &Timelines,
        g: &RepoGraph,
        path: &Path,
        (lead, ids, left): (&str, &[String], f32),
        (e, main): (f32, bool),
        title: String,
        colors: &Colors,
        p: &Palette,
    ) -> (AnyElement, bool) {
        let rows: Vec<usize> = ids
            .iter()
            .filter_map(|id| g.commits.iter().position(|c| &c.id == id))
            .collect();
        let n = rows.len();
        let pick = t
            .chrono_pick
            .get(lead)
            .copied()
            .unwrap_or(0)
            .min(n.saturating_sub(1));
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
            let color = colors.node(g, row);
            // As a deck only the picked commit is open; as a list, all.
            if k == pick || !deck {
                let mut lines = t
                    .commit_card(g, row, path, colors, p, true)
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
                            .child(diff_blocks(stat, 10, 8.0, colors, p))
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
                let card = div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .p(px(CARD_PAD))
                    .child(graphic)
                    .children(lines);
                // In a deck its frame draws its edge; in a list, it does.
                items.push(if deck {
                    card.into_any_element()
                } else {
                    card.rounded_md()
                        .border_1()
                        .border_color(if k == pick {
                            color.opacity(0.7)
                        } else {
                            p.border
                        })
                        .bg(p.bg)
                        .when(k == pick, |d| d.shadow_md())
                        .into_any_element()
                });
            } else {
                let picker = this.clone();
                let lead = lead.to_string();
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
                        .child(diff_blocks(t.stats.get(&c.id).copied(), 5, 5.0, colors, p))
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
        let scroll = t.chrono_stacks.get(lead).map_or(0.0, |s| s.0);
        let (measure, scroller, closer, moder) =
            (this.clone(), this.clone(), this.clone(), this.clone());
        let (want_path, want_rows, measured) = (path.to_path_buf(), rows.clone(), lead.to_string());
        // Where in time each of its commits is, between its oldest and its
        // newest: the one picked lit.
        let times: Vec<(i64, Hsla)> = rows
            .iter()
            .map(|&r| (g.commits[r].time, colors.node(g, r)))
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
        let (lead, len) = (lead.to_string(), n);
        let left = left.max(0.0);
        let mut moving = false;
        let body = if deck {
            let (body, glides) =
                Self::deck((this, t), (path, &lead), (&rows, pick), items, colors, p);
            moving = glides;
            body
        } else {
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
                                let s = t.chrono_stacks.entry(measured.clone()).or_default();
                                if (s.1 - h).abs() > 0.5 {
                                    s.1 = h;
                                    cx.notify();
                                }
                            });
                        },
                        |_, _, _, _| {},
                    )
                    .absolute()
                    .inset_0(),
                );
            div()
                .relative()
                .flex_1()
                .overflow_hidden()
                .child(list)
                .into_any_element()
        };
        let head = div()
            .h(px(STACK_HEAD))
            .flex()
            .items_center()
            .gap_2()
            .px(px(CARD_PAD))
            .text_xs()
            .text_color(p.muted)
            .child(div().flex_1().child(format!(
                "{title} · {n} commit{}",
                if n == 1 { "" } else { "s" }
            )))
            .when(main, |d| d.child(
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
            ))
            .when(main, |d| d.child(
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
            ));
        let column = div()
            .id(ElementId::Name(format!("stack-column-{lead}").into()))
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
                    // The wheel flips the stack under it, the picked commit
                    // kept in sight; with Ctrl it scrolls the column.
                    if t.chrono_deck {
                        // A deck stands still but for its frame's content:
                        // there is nothing to scroll.
                        t.flip(&lead, len, d, cx);
                    } else if !ev.modifiers.control {
                        t.flip(&lead, len, d, cx);
                        let k = t.chrono_pick.get(&lead).copied().unwrap_or(0) as f32;
                        // About where it is down the list.
                        let h = t.chrono_stacks.get(&lead).map_or(0.0, |s| s.1);
                        let top = h * k / len.max(1) as f32;
                        let view = f32::from(window.viewport_size().height) * 0.5;
                        let s = t.chrono_stacks.entry(lead.clone()).or_default();
                        if top < s.0 || top > s.0 + view {
                            s.0 = (top - STACK_LINE).max(0.0);
                        }
                    } else {
                        let s = t.chrono_stacks.entry(lead.clone()).or_default();
                        let most = (s.1 - STACK_LINE * 2.0).max(0.0);
                        s.0 = (s.0 - d).clamp(0.0, most);
                    }
                    cx.notify();
                });
            })
            .child(head)
            .when(n > 1, |d| {
                d.child(div().px(px(CARD_PAD)).pb_1().child(span))
            })
            .child(body)
            .into_any_element();
        (column, moving)
    }

    /// A stack as a deck: the picked commit open in one frame whose top
    /// never moves, three lines down under the three newer commits'
    /// lines, the older ones' lines under it. A flip only swaps what the
    /// frame shows, its height easing to the new commit's, at most what
    /// leaves three lines in view under it; the lines glide to their new
    /// places, under the frame where they cross it. A commit too long for
    /// it fades out at its foot: a click on the frame shows it whole.
    fn deck(
        (this, t): (&Entity<Timelines>, &Timelines),
        (path, lead): (&Path, &str),
        (rows, pick): (&[usize], usize),
        items: Vec<AnyElement>,
        colors: &Colors,
        p: &Palette,
    ) -> (AnyElement, bool) {
        let now = Instant::now();
        let row = STACK_LINE + DECK_GAP;
        let top = DECK_AROUND * row;
        let body = t.chrono_body.get(lead).copied().unwrap_or(0.0);
        let cap = (body - top - DECK_AROUND * row).max(2.0 * STACK_LINE);
        let id = rows
            .get(pick)
            .and_then(|&r| t.slots.get(path)?.graph.as_ref()?.commits.get(r))
            .map(|c| c.id.clone());
        let whole = id
            .as_ref()
            .and_then(|id| t.chrono_heights.get(id).copied())
            .unwrap_or(CARD_H);
        let want = whole.min(cap);
        let (shown, height, moving) = if body <= 0.0 {
            // Not laid out yet: nothing to glide from.
            (pick as f32, want, false)
        } else {
            let mut glides = t.chrono_glides.borrow_mut();
            let gl = glides.entry(lead.to_string()).or_insert(Glide {
                from: pick as f32,
                to: pick,
                start: now,
                h_from: want,
                h_to: want,
                h_start: now,
            });
            if gl.to != pick {
                gl.from = gl.pick(now).0;
                gl.to = pick;
                gl.start = now;
            }
            if (gl.h_to - want).abs() > 0.5 {
                gl.h_from = gl.height(now).0;
                gl.h_to = want;
                gl.h_start = now;
            }
            let ((at, a), (h, b)) = (gl.pick(now), gl.height(now));
            (at, h, a || b)
        };
        let mut lines = Vec::new();
        let mut card = None;
        for (k, item) in items.into_iter().enumerate() {
            if k == pick {
                card = Some(item);
                continue;
            }
            // Newer above the frame, a line apart; older under it. Those
            // crossing it pass under it.
            let d = k as f32 - shown;
            let y = if d <= 0.0 {
                top + d * row
            } else {
                top + height + DECK_GAP + (d - 1.0) * row
            };
            if y + STACK_LINE < 0.0 || y > body {
                continue;
            }
            lines.push(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .top(px(y))
                    .child(item)
                    .into_any_element(),
            );
        }
        let edge = rows
            .get(pick)
            .and_then(|&r| Some(colors.node(t.slots.get(path)?.graph.as_ref()?, r)))
            .unwrap_or(p.border);
        let cut = whole > height + 1.0;
        let (measure, measured, focus) = (this.clone(), id.clone(), this.clone());
        let (sizer, sized, want_path, want_rows) = (
            this.clone(),
            lead.to_string(),
            path.to_path_buf(),
            rows.to_vec(),
        );
        let frame = card.map(|card| {
            div()
                .id(ElementId::Name(format!("stack-frame-{lead}").into()))
                .absolute()
                .left_0()
                .right_0()
                .top(px(top))
                .h(px(height))
                .overflow_hidden()
                .rounded_md()
                .border_1()
                .border_color(edge.opacity(0.7))
                .bg(p.bg)
                .shadow_md()
                .cursor_pointer()
                .child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .right_0()
                        .child(card)
                        .child(
                            canvas(
                                move |bounds, _, cx| {
                                    // Its edge's two px with it.
                                    let h = f32::from(bounds.size.height) + 2.0;
                                    if let Some(id) = &measured {
                                        measure.update(cx, |t, cx| {
                                            let was = t.chrono_heights.insert(id.clone(), h);
                                            if was.is_none_or(|w| (w - h).abs() > 0.5) {
                                                cx.notify();
                                            }
                                        });
                                    }
                                },
                                |_, _, _, _| {},
                            )
                            .absolute()
                            .inset_0(),
                        ),
                )
                .when(cut, |d| {
                    d.child(
                        div()
                            .absolute()
                            .left_0()
                            .right_0()
                            .bottom_0()
                            .h(px(DECK_FADE))
                            .flex()
                            .items_end()
                            .justify_center()
                            .pb(px(3.0))
                            .text_xs()
                            .text_color(p.muted)
                            .bg(gpui::linear_gradient(
                                180.,
                                gpui::linear_color_stop(p.bg.opacity(0.0), 0.),
                                gpui::linear_color_stop(p.bg, 0.6),
                            ))
                            .child("Click for all of it"),
                    )
                })
                .on_click(move |_, _, cx| {
                    let id = id.clone();
                    focus.update(cx, |t, cx| {
                        t.chrono_focus = id;
                        cx.notify();
                    });
                })
        });
        let deck = div()
            .relative()
            .flex_1()
            .overflow_hidden()
            .children(lines)
            .children(frame)
            .child(
                canvas(
                    move |bounds, _, cx| {
                        let h = f32::from(bounds.size.height);
                        sizer.update(cx, |t, cx| {
                            t.want_cards(&want_path, &want_rows, cx);
                            let was = t.chrono_body.insert(sized.clone(), h);
                            if was.is_none_or(|w| (w - h).abs() > 0.5) {
                                cx.notify();
                            }
                        });
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            )
            .into_any_element();
        (deck, moving)
    }

    /// One commit alone over the stack view, its whole card scrolling:
    /// ← or a click beside it goes back to the deck.
    fn focus_view(
        this: &Entity<Timelines>,
        t: &Timelines,
        g: &RepoGraph,
        path: &Path,
        row: usize,
        colors: &Colors,
        p: &Palette,
    ) -> AnyElement {
        let lines = t
            .commit_card(g, row, path, colors, p, true)
            .unwrap_or_default();
        let c = &g.commits[row];
        let stat = t.stats.get(&c.id).copied();
        let web = g.info.web.clone().map(|web| {
            let url = format!("{web}/commit/{}", c.id);
            div()
                .id("stack-focus-web")
                .text_color(colors.trunk)
                .cursor_pointer()
                .hover(|d| d.underline())
                .on_click(move |_, _, cx| cx.open_url(&url))
                .child(if web.contains("github.com") {
                    "Open on GitHub ↗"
                } else {
                    "Open in the browser ↗"
                })
        });
        let (back, beside) = (this.clone(), this.clone());
        div()
            .id("stack-focus")
            .absolute()
            .inset_0()
            .occlude()
            .bg(p.surface)
            .flex()
            .flex_col()
            .on_mouse_down(gpui::MouseButton::Left, move |_, _, cx| {
                cx.stop_propagation();
                beside.update(cx, |t, cx| {
                    t.chrono_focus = None;
                    cx.notify();
                });
            })
            .child(
                div()
                    .h(px(STACK_HEAD))
                    .flex_none()
                    .flex()
                    .items_center()
                    .px(px(CARD_PAD))
                    .text_xs()
                    .text_color(p.muted)
                    .child(
                        div()
                            .id("stack-focus-back")
                            .px_1()
                            .h(px(18.0))
                            .flex()
                            .items_center()
                            .rounded_sm()
                            .cursor_pointer()
                            .hover(|d| d.bg(p.hover).text_color(p.text))
                            .child("← Back")
                            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| {
                                cx.stop_propagation()
                            })
                            .on_click(move |_, _, cx| {
                                back.update(cx, |t, cx| {
                                    t.chrono_focus = None;
                                    cx.notify();
                                });
                            }),
                    ),
            )
            .child(
                div()
                    .id("stack-focus-body")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px(px(CARD_PAD))
                    .pb(px(CARD_PAD))
                    .child(
                        div()
                            .w_full()
                            .max_w(px(FOCUS_W))
                            .flex()
                            .flex_col()
                            .gap_1()
                            .p(px(CARD_PAD))
                            .rounded_md()
                            .border_1()
                            .border_color(colors.node(g, row).opacity(0.7))
                            .bg(p.bg)
                            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| {
                                cx.stop_propagation()
                            })
                            .child(diff_blocks(stat, 10, 8.0, colors, p))
                            .children(lines)
                            .children(web),
                    ),
            )
            .into_any_element()
    }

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
        let name = b
            .path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        // Grouped by day, week, month or year, its neighbours open with it,
        // each over its own slot, named by it.
        let level = t.ruler.level.filter(|&l| l != Level::Each);
        let offset = local_offset();
        let title = |ids: &[String]| match level {
            Some(level) => {
                let time = ids
                    .first()
                    .and_then(|id| g.commits.iter().position(|c| &c.id == id))
                    .map_or(0.0, |r| moment(&g, r));
                slot_words(level, level.start(time, offset), offset).0
            }
            None => name.clone(),
        };
        let (main, mut moving_cols) = Self::stack_column(
            this,
            t,
            &g,
            &b.path,
            (&b.lead, &b.ids, b.left),
            (e, true),
            title(&b.ids),
            &colors,
            p,
        );
        let mut columns = vec![main];
        for (lead, ids, left) in &b.others {
            let (column, glides) = Self::stack_column(
                this,
                t,
                &g,
                &b.path,
                (lead, ids, *left),
                (e, false),
                title(ids),
                &colors,
                p,
            );
            columns.push(column);
            moving_cols |= glides;
        }
        let moving = moving || moving_cols;
        // A commit the deck's frame was clicked on, alone over it all.
        let focus = t
            .chrono_focus
            .as_ref()
            .and_then(|id| g.commits.iter().position(|c| &c.id == id))
            .map(|row| Self::focus_view(this, t, &g, &b.path, row, &colors, p));
        let outside = this.clone();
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
                .children(columns)
                .children(focus)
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

/// A deck: px between its lines, how many show on each side of its
/// frame, how tall its fade is, and how long its lines and its frame's
/// height take to glide on a flip.
const DECK_GAP: f32 = 4.0;
const DECK_AROUND: f32 = 3.0;
const DECK_FADE: f32 = 34.0;
const DECK_GLIDE: Duration = Duration::from_millis(180);
/// The widest a commit shows alone.
const FOCUS_W: f32 = 640.0;

/// A deck's glide on a flip: from which pick to which, and its frame's
/// height from what to what, each since when.
pub(super) struct Glide {
    from: f32,
    to: usize,
    start: Instant,
    h_from: f32,
    h_to: f32,
    h_start: Instant,
}

impl Glide {
    /// Where along the stack the deck stands at `now`, and whether it moves.
    fn pick(&self, now: Instant) -> (f32, bool) {
        let (e, moving) = ease(self.start, now);
        (self.from + (self.to as f32 - self.from) * e, moving)
    }

    /// How tall the frame is at `now`, and whether it changes.
    fn height(&self, now: Instant) -> (f32, bool) {
        let (e, moving) = ease(self.h_start, now);
        (self.h_from + (self.h_to - self.h_from) * e, moving)
    }
}

/// How far a deck's glide set off at `start` is at `now`, eased.
fn ease(start: Instant, now: Instant) -> (f32, bool) {
    let l =
        (now.saturating_duration_since(start).as_secs_f32() / DECK_GLIDE.as_secs_f32()).min(1.0);
    (l * l * (3.0 - 2.0 * l), l < 1.0)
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
    Seconds(i64),
    Minutes(i64),
    Hours(i64),
    Days(i64),
    Months(i64),
    Years(i64),
}

/// The finest step whose ticks are at least `min_px` apart at `spp`.
pub(super) fn unit(spp: f32, min_px: f32) -> Unit {
    let secs = spp as f64 * min_px as f64;
    const STEPS: [Unit; 21] = [
        Unit::Seconds(1),
        Unit::Seconds(5),
        Unit::Seconds(15),
        Unit::Seconds(30),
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
            Unit::Seconds(n) => n as f64,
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
        Unit::Seconds(_) | Unit::Minutes(_) | Unit::Hours(_) | Unit::Days(_) => {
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
                    } else if secs % 60 != 0 {
                        format!(
                            "{:02}:{:02}:{:02}",
                            secs / 3_600,
                            secs % 3_600 / 60,
                            secs % 60
                        )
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
                Unit::Seconds(_) => {
                    let secs = local.rem_euclid(86_400);
                    format!(
                        "{:02}:{:02}:{:02}",
                        secs / 3_600,
                        secs % 3_600 / 60,
                        secs % 60
                    )
                }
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
        Unit::Seconds(_) | Unit::Minutes(_) | Unit::Hours(_) => Unit::Days(1),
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
                Unit::Seconds(_) | Unit::Minutes(_) | Unit::Hours(_) => format!(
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
        Unit::Seconds(k) => n(k, "second", "seconds"),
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
    fn levels_step_finer_and_coarser_and_hours_start_on_the_hour() {
        assert_eq!(Level::Day.finer(), Some(Level::Hour));
        assert_eq!(Level::Hour.finer(), Some(Level::Each));
        assert_eq!(Level::Each.finer(), None);
        assert_eq!(Level::Each.coarser(), Some(Level::Hour));
        assert_eq!(Level::Year.coarser(), None);
        let t = (days_from_civil(2025, 12, 3) * 86_400 + 14 * 3_600 + 1_234) as f64;
        assert_eq!(Level::Hour.start(t, 0), t - 1_234.0);
        // Half an hour ahead, 14:50 local: its hour began at 13:30 UTC.
        assert_eq!(Level::Hour.start(t, 1_800), t - 1_234.0 - 1_800.0);
        assert_eq!(slot_words(Level::Hour, t - 1_234.0, 0).0, "14:00");
    }

    #[test]
    fn slots_lay_commits_a_card_apart() {
        let noon = (days_from_civil(2025, 12, 3) * 86_400 + 43_200) as f64;
        let monday = (days_from_civil(2025, 12, 1) * 86_400) as f64;
        assert_eq!(Level::Week.start(noon, 0), monday);
        assert_eq!(
            Level::Day.start(noon, 3_600),
            monday + 2.0 * 86_400.0 - 3_600.0
        );
        let mut s = Scale::plain(1.0, 0.0, 30.0);
        s.slots = Some(Arc::new(Slots {
            level: Level::Each,
            starts: vec![10.0, 20.0, 30.0],
        }));
        assert_eq!(s.x(500.0, 30.0), 500.0 - SLOT / 2.0);
        assert_eq!(s.x(500.0, 20.0), 500.0 - SLOT / 2.0 - SLOT);
        assert_eq!(s.x(500.0, 25.0), s.x(500.0, 20.0));
        assert_eq!(s.time(500.0, s.x(500.0, 20.0)), 20.0);
        s.was = Some(Was {
            slots: None,
            pan: 0.0,
            e: 0.5,
        });
        assert_eq!(s.slotted(), 0.5);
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
