//! The chronology: a panel row double-clicked open grows into a strip
//! laid out in time. Its dots glide from their even steps to where their
//! commits were made on a time ruler that every open row shares, so rows
//! opened together line up by time. The wheel zooms the ruler, a drag
//! pans it, and a double click closes the row the same way back.

use super::card::CardText;
use super::{Colors, Draw, PAD, PRELOAD, RepoGraph, STEP, Timelines, progress};
use crate::history::Stat;
use crate::view::Palette;
use gpui::{
    AnyElement, App, Context, ElementId, Entity, Hsla, InteractiveElement, IntoElement,
    ParentElement, Pixels, ScrollWheelEvent, StatefulInteractiveElement, Styled, canvas, div,
    prelude::FluentBuilder, px,
};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub use gitstat_core::chrono::{
    Level, civil, days_from_civil, slot_words, snap, tiers, unit, unit_words, weekday,
};
mod cards;
pub(in crate::timeline) use cards::{Group, diff_blocks, groups, slot_groups};
use cards::{STACK_HEAD, STACK_LINE};
mod stacks;
mod view;
pub(in crate::timeline) use view::Before;

/// When the commit at `row` of `g` was made: see [`gitstat_core::chrono::moment`].
pub(super) fn moment(g: &RepoGraph, row: usize) -> f64 {
    gitstat_core::chrono::moment(&g.commits, row)
}

/// Logical px the time ruler under the panel's top bar takes: a tier of
/// coarse labels (the month or year), a tier of fine ones, and a band
/// showing where the open rows' commits fall.
pub const RULER: f32 = 46.0;
/// How long after a zoom from a tree the next one keeps its commit.
const PIVOT_HOLD: Duration = Duration::from_millis(900);
/// How long the mark of the time a zoom keeps put stays on the ruler.
pub const PIVOT: Duration = Duration::from_millis(700);
/// How long a row takes to open into its chronology, or close.
pub(super) const MORPH: Duration = Duration::from_millis(340);
/// A wheel step's zoom glides over this long.
const ZOOM_GLIDE: Duration = Duration::from_millis(160);
/// One wheel notch zooms by this much.
const ZOOM_STEP: f32 = 1.3;
/// The farthest the ruler zooms: seconds per px. The closest is a second
/// a slot ([`Ruler::min_spp`]); side by side (the ruler's toggle) lays
/// each commit out in its own slot.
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
/// A deck's frame, where its picked commit shows, at its fixed height.
const DECK_FRAME: f32 = 200.0;
/// A card side by side, a deck: its head, its span, three lines over its
/// frame and three under it.
pub const DECK_H: f32 = STACK_HEAD
    + DECK_SPAN
    + 2.0 * DECK_AROUND * (STACK_LINE + DECK_GAP)
    + DECK_FRAME
    + DECK_GAP
    + 2.0 * CARD_PAD;

/// What an open row takes below its tree: the stems, the cards and a
/// margin under them, laid out `slotted` of the way side by side, where
/// each card is a deck.
pub fn below(slotted: f32) -> f32 {
    STEM + CARD_H + (DECK_H - CARD_H) * slotted.clamp(0.0, 1.0) + 10.0
}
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
    /// Shut, and at rest.
    pub(super) fn closed() -> Self {
        Self {
            open: false,
            from: 0.0,
            start: crate::motion::now(),
            over: MORPH,
        }
    }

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
    /// Px a slot takes side by side: a card along the panel's strips, a
    /// row down the table's columns.
    slot: f32,
}

/// Which ruler: the panel's, along its rows opened into their chronology,
/// or the big window's, down every column of its table.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Axis {
    Panel,
    Table,
}

/// The slots of the open rows at each level, and what they were made
/// from.
pub(super) type Layouts =
    std::cell::RefCell<std::collections::HashMap<Level, (Vec<(usize, i64)>, Arc<Slots>)>>;

/// A change of layout: from `from` (None: in time) at `pan`, how far.
#[derive(Clone)]
struct Shift {
    from: Option<Arc<Slots>>,
    pan: f64,
    morph: Chrono,
}

/// Px between slots: a card and the gap between cards, and a hair more so
/// that neighbours never stack.
pub const SLOT: f32 = CARD_W + CARD_GAP + 2.0;

/// The slots of a strip laid out side by side: where each starts,
/// oldest first, and how many slots back from the newest end each is.
/// The table's are rows of stacks, some open into the stacks of the
/// level under them ([`SlotRow`]): those hold no commits of their own.
#[derive(Debug, PartialEq)]
pub struct Slots {
    pub level: Level,
    pub starts: Vec<f64>,
    pub at: Vec<f32>,
    /// The table's rows, newest first, open ones too; empty along the
    /// panel's strips.
    pub rows: Vec<SlotRow>,
    /// The row each start is, in `rows`.
    pub leaf: Vec<usize>,
    /// Where each row is in `rows`, by its level and start.
    pub place: HashMap<(Level, u64), usize>,
    /// How many slots back from the newest end each row is. The table
    /// gives an open row a place of its own, its words heading the rows
    /// under it; along the panel's strips an open slot gives its place up
    /// to the slots under it, so the cards stay side by side with no gap,
    /// and stands at its newest one.
    pub backs: Vec<f32>,
    /// The open rows, in `rows`.
    pub opened: Vec<usize>,
}

/// A row of the table (a slot of the panel) laid out side by side: an
/// interval at its level, how many commits it holds, and whether it is
/// open into the intervals under it. One holding a single commit never
/// opens.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SlotRow {
    pub level: Level,
    pub start: f64,
    pub depth: u8,
    pub open: bool,
    pub count: usize,
}

impl SlotRow {
    /// Whether it can open into the intervals under it.
    pub fn opens(&self) -> bool {
        inner(self.level).is_some() && (self.open || self.count > 1)
    }
}

impl Slots {
    /// Slots each a start, oldest first, the newest at the end.
    #[cfg(test)]
    pub fn even(level: Level, starts: Vec<f64>) -> Self {
        let n = starts.len();
        Self {
            level,
            at: (0..n).map(|i| (n - 1 - i) as f32).collect(),
            starts,
            rows: Vec::new(),
            leaf: Vec::new(),
            place: HashMap::new(),
            backs: Vec::new(),
            opened: Vec::new(),
        }
    }

    /// The row the slot `time` falls in starts, in the table's rows.
    pub fn row_of(&self, time: f64) -> Option<&SlotRow> {
        if self.starts.is_empty() {
            return None;
        }
        self.leaf
            .get(self.index(time))
            .and_then(|&k| self.rows.get(k))
    }

    /// Where `row` is in `rows`, how many slots back from the newest end;
    /// else where the slot its start falls in is. A row opening or
    /// closing, or the level changing, moves each row between the two: a
    /// row coming out of its stack or going back in moves from or to the
    /// row that holds it.
    pub fn place_of(&self, row: &SlotRow) -> f32 {
        if let Some(&k) = self.place.get(&(row.level, row.start.to_bits())) {
            return self.backs.get(k).copied().unwrap_or(k as f32);
        }
        if self.starts.is_empty() {
            return 0.0;
        }
        self.at.get(self.index(row.start)).copied().unwrap_or(0.0)
    }

    /// The last row under the open row `k` (itself when it holds none).
    pub fn last_under(&self, k: usize) -> usize {
        let depth = self.rows[k].depth;
        let mut j = k;
        while self.rows.get(j + 1).is_some_and(|r| r.depth > depth) {
            j += 1;
        }
        j
    }

    /// The row at `back` slots from the newest end: a slot holding
    /// commits, or in the table an open row too.
    pub fn row_at(&self, back: f32) -> Option<&SlotRow> {
        let mut i = self.backs.partition_point(|&b| b < back - 0.5);
        while self
            .rows
            .get(i)
            .is_some_and(|r| r.open && self.backs.get(i + 1) == self.backs.get(i))
        {
            i += 1;
        }
        self.rows
            .get(i)
            .filter(|_| (self.backs[i] - back).abs() < 0.5)
    }

    /// The slot `time` falls in.
    pub fn index(&self, time: f64) -> usize {
        self.starts
            .partition_point(|&t| t <= time)
            .saturating_sub(1)
    }
}

/// A stack's top in a column side by side: the commit that shows, how
/// many the stack holds, and whether that is all of them (else its
/// interval reaches past the history read so far).
pub(super) struct Face {
    pub row: usize,
    pub count: usize,
    pub whole: bool,
}

/// Whether two rows are one interval.
fn same(a: &SlotRow, b: &SlotRow) -> bool {
    a.level == b.level && a.start == b.start
}

/// Whether `row`'s interval holds the moment `time`.
fn holds(row: &SlotRow, time: f64) -> bool {
    start_of(row.level, time) == row.start
}

/// Where the slot at `level` holding `time` starts, in local time.
pub(super) fn start_of(level: Level, time: f64) -> f64 {
    level.start_local(time, offset_at)
}

/// Seconds local time was ahead of UTC at `time`, which differs over the
/// year where clocks change. Kept by the quarter hour, on which they do,
/// and read again now and then in case the time zone is changed.
pub(super) fn offset_at(time: f64) -> i64 {
    const QUARTER: i64 = 900;
    const KEPT_FOR: Duration = Duration::from_secs(600);
    type Kept = Option<(Instant, HashMap<i64, i64>)>;
    thread_local! {
        static KEPT: std::cell::RefCell<Kept> = const { std::cell::RefCell::new(None) };
    }
    let quarter = (time.floor() as i64).div_euclid(QUARTER);
    KEPT.with(|kept| {
        let mut kept = kept.borrow_mut();
        if kept.as_ref().is_none_or(|(at, _)| at.elapsed() > KEPT_FOR) {
            *kept = Some((crate::motion::now(), HashMap::new()));
        }
        let (_, offsets) = kept.get_or_insert_with(|| (crate::motion::now(), HashMap::new()));
        *offsets
            .entry(quarter)
            .or_insert_with(|| zone_offset(quarter * QUARTER))
    })
}

/// An open row's band on the table's ruler: its bar's left, px from the
/// ruler's left, and how far each level in sets it.
pub(super) const BAND_LEFT: f32 = 0.0;
pub(super) const BAND_INDENT: f32 = 12.0;

/// Where an open row's name sits on the table's ruler, its band's top at
/// `top`: the deeper, the lower, so nested names don't meet.
pub(super) fn band_name_y(top: f32, depth: u8) -> f32 {
    top + 10.0 + depth as f32 * 15.0
}

/// The panel's ruler side by side: where its first lane's middle is and
/// how far apart its lanes are, a level a lane, logical px at full
/// height; how tall a row's pill is, holding its name, and how far in from
/// its slot's ends.
pub const LANE_TOP: f32 = 4.0 + LANE / 2.0;
pub const LANE: f32 = 16.0;
pub const PILL: f32 = 14.0;
pub const PILL_IN: f32 = 4.0;

/// How tall the panel's ruler is: in time, [`RULER`]; side by side, a
/// lane for each level open, the coarsest on top; on the way between
/// two layouts, between the two.
pub(super) fn ruler_height(s: &Scale) -> f32 {
    let lanes = |slots: &Slots| {
        slots
            .rows
            .iter()
            .map(|r| r.depth)
            .max()
            .map_or(1.0, |d| d as f32 + 1.0)
    };
    let side = |n: f32| (8.0 + n * LANE).max(RULER_SIDE_MIN);
    let now = s.slots.as_deref().map_or(1.0, lanes);
    let n = match &s.was {
        Some(w) if w.e < 1.0 => {
            let was = w.slots.as_deref().map_or(now, lanes);
            was + (now - was) * w.e
        }
        _ => now,
    };
    let slotted = s.slotted();
    RULER + (side(n) - RULER) * slotted
}

/// How far in from its card's ends a slot's dots spread.
const SPREAD_IN: f32 = 14.0;

/// The cell beside the panel's ruler: its buttons' height, the first's
/// top, the gap between them, and the top of the words under them.
pub const BUTTON: f32 = 14.0;
pub const CELL_TOP: f32 = 4.0;
pub const CELL_GAP: f32 = 3.0;
pub const CELL_WORDS: f32 = CELL_TOP + BUTTON + CELL_GAP;
/// A lane button's width, beside the panel's ruler.
pub const LANE_BUTTON: f32 = 26.0;

/// A level's short name on its lane's button.
pub fn lane_name(level: Level) -> &'static str {
    match level {
        Level::Year => "Ye",
        Level::Month => "Mo",
        Level::Week => "We",
        Level::Day => "Da",
        Level::Hour => "Ho",
        Level::Minute => "Mi",
        Level::Each => "",
    }
}

/// Side by side, the ruler keeps room for the layout buttons beside it.
const RULER_SIDE_MIN: f32 = 40.0;

/// How dark a level's dots and pills are on a ruler: the finer, the
/// darker.
pub fn ink(level: Level) -> f32 {
    match level {
        Level::Year => 0.35,
        Level::Month => 0.5,
        Level::Week => 0.55,
        Level::Day => 0.65,
        Level::Hour => 0.8,
        Level::Minute => 0.85,
        Level::Each => 0.9,
    }
}

/// How strongly a level's pill on the panel's ruler is filled: the year
/// lightest, each finer level clearly darker, a single commit's darkest.
pub fn pill_fill(level: Level) -> f32 {
    match level {
        Level::Year => 0.12,
        Level::Month => 0.22,
        Level::Week => 0.28,
        Level::Day => 0.34,
        Level::Hour => 0.46,
        Level::Minute => 0.56,
        Level::Each => 0.66,
    }
}

/// The level a table's stack opens into: year into months, a month into
/// days, a day into hours, an hour into minutes, a minute into its
/// commits. Weeks don't nest.
pub fn inner(level: Level) -> Option<Level> {
    match level {
        Level::Year => Some(Level::Month),
        Level::Month | Level::Week => Some(Level::Day),
        Level::Day => Some(Level::Hour),
        Level::Hour => Some(Level::Minute),
        Level::Minute => Some(Level::Each),
        Level::Each => None,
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
            // A row opens side by side, a deck a month.
            level: Some(Level::Month),
            shift: None,
            side: Level::Month,
            slot: SLOT,
        }
    }
}

impl Ruler {
    /// The table's ruler: side by side a month a row, as the panel's, a
    /// row a stack's card tall with room under it for its plates.
    pub(super) fn table() -> Self {
        Self {
            slot: super::column::STACK_SLOT,
            ..Self::default()
        }
    }

    /// The closest it zooms: a second a slot.
    fn min_spp(&self) -> f32 {
        1.0 / self.slot
    }

    /// Its scale at `spp` and `pan`, from its anchor.
    fn at(&self, spp: f32, pan: f64) -> Scale {
        Scale::plain(spp, pan, self.anchor).with_slot(self.slot)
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
    /// Px a slot takes.
    pub slot: f32,
}

impl Scale {
    pub fn plain(spp: f32, pan: f64, anchor: f64) -> Self {
        Self {
            spp,
            pan,
            anchor,
            slots: None,
            was: None,
            slot: SLOT,
        }
    }

    pub fn with_slot(mut self, slot: f32) -> Self {
        self.slot = slot;
        self
    }

    fn lay(&self, slots: Option<&Slots>, pan: f64, right: f32, time: f64) -> f32 {
        let end = (right - PAD) as f64 + pan;
        match slots {
            None => (end - (self.anchor - time) / self.spp as f64) as f32,
            Some(s) => {
                // The newest slot's card ends at the strip's end, so no
                // card is pushed into its neighbour's place.
                let end = (right - self.slot / 2.0) as f64 + pan;
                let back = s.at.get(s.index(time)).copied().unwrap_or(0.0);
                (end - self.slot as f64 * back as f64) as f32
            }
        }
    }

    /// Where each of `g`'s commits sits on a strip whose right end is at
    /// `right`, by row: in time, at its time; side by side, a slot's
    /// commits evenly spread over its card's width in order, the newest
    /// at the right; on the way between two layouts, between the two.
    pub fn row_xs(&self, right: f32, g: &RepoGraph) -> Vec<f32> {
        let times: Vec<f64> = (0..g.commits.len()).map(|r| moment(g, r)).collect();
        let to = self.spread(self.slots.as_deref(), self.pan, right, &times);
        match &self.was {
            Some(w) if w.e < 1.0 => {
                let from = self.spread(w.slots.as_deref(), w.pan, right, &times);
                from.iter()
                    .zip(&to)
                    .map(|(a, b)| a + (b - a) * w.e)
                    .collect()
            }
            _ => to,
        }
    }

    fn spread(&self, slots: Option<&Slots>, pan: f64, right: f32, times: &[f64]) -> Vec<f32> {
        let mut xs: Vec<f32> = times
            .iter()
            .map(|&t| self.lay(slots, pan, right, t))
            .collect();
        let Some(slots) = slots.filter(|s| !s.starts.is_empty()) else {
            return xs;
        };
        let mut by_slot: HashMap<usize, Vec<usize>> = HashMap::new();
        for (r, &t) in times.iter().enumerate() {
            by_slot.entry(slots.index(t)).or_default().push(r);
        }
        let wide = CARD_W - 2.0 * SPREAD_IN;
        for rows in by_slot.values_mut() {
            let n = rows.len() as f32;
            if n < 2.0 {
                continue;
            }
            rows.sort_by(|&a, &b| times[b].total_cmp(&times[a]).then(a.cmp(&b)));
            for (i, &r) in rows.iter().enumerate() {
                xs[r] += wide / 2.0 - (i as f32 + 0.5) * wide / n;
            }
        }
        xs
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
                let back = (right - self.slot / 2.0 - x) as f64 + self.pan;
                let back = (back / self.slot as f64).round() as f32;
                // `at` runs down from the oldest: the first at or past it.
                let i = s.at.partition_point(|&a| a > back).min(s.starts.len() - 1);
                s.starts[i]
            }
            Some(_) => self.anchor,
        }
    }

    /// Where the middle of the row (the panel's slot) of stacks `row` is
    /// on a strip whose right end is at `right`: on the way between two
    /// layouts, between where each puts it (in time, where its interval
    /// starts).
    pub fn row_x(&self, right: f32, row: &SlotRow) -> f32 {
        let place = |slots: Option<&Slots>, pan: f64| match slots {
            Some(s) if !s.rows.is_empty() => {
                let back = s.place_of(row) as f64;
                ((right - self.slot / 2.0) as f64 + pan - self.slot as f64 * back) as f32
            }
            _ => self.lay(None, pan, right, row.start),
        };
        let to = place(self.slots.as_deref(), self.pan);
        match &self.was {
            Some(w) if w.e < 1.0 => {
                let from = place(w.slots.as_deref(), w.pan);
                from + (to - from) * w.e
            }
            _ => to,
        }
    }

    /// Which of `slots`' rows (newest first) may have their middles
    /// between `lo` and `hi` px along a strip whose right end is at
    /// `right`, so that only those are drawn: all of them while the
    /// layout changes.
    pub fn rows_near(&self, slots: &Slots, right: f32, lo: f32, hi: f32) -> std::ops::Range<usize> {
        let n = slots.rows.len();
        if self.was.as_ref().is_some_and(|w| w.e < 1.0) {
            return 0..n;
        }
        let end = (right - self.slot / 2.0) as f64 + self.pan;
        let slot = self.slot as f64;
        let near = ((end - hi as f64) / slot).floor() as f32 - 1.0;
        let far = ((end - lo as f64) / slot).ceil() as f32 + 1.0;
        let a = slots.backs.partition_point(|&b| b < near);
        let b = slots.backs.partition_point(|&b| b <= far);
        a.min(n)..b.min(n)
    }

    /// [`Scale::row_x`] down a table whose time runs `len` px.
    pub fn row_y(&self, len: f32, row: &SlotRow) -> f32 {
        TABLE_HEAD + len - self.row_x(len, row)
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

impl Ruler {
    pub(super) fn shown(&self, now: Instant) -> (Scale, bool) {
        let to = self.at(self.spp, self.pan);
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
        let mut s =
            Scale::plain(spp, pan + (self.pan - pan) * t as f64, anchor).with_slot(self.slot);
        // A zoom: its pivot stays exactly where it is on every frame, not
        // only where the glide ends.
        if let Some(p) = self.pivot {
            s.pan = 0.0;
            s.pan = (p.x - s.x(p.right, p.time)) as f64;
        }
        (s, true)
    }

    /// Measures from `top` instead, everything staying where it shows.
    fn anchor_at(&mut self, top: f64) {
        let by = (top - self.anchor) / self.spp as f64;
        self.pan += by;
        if let Some((spp, pan, anchor, ..)) = &mut self.glide {
            *pan += (top - *anchor) / *spp as f64;
            *anchor = top;
        }
        if let Some(shift) = self.shift.as_mut().filter(|s| s.from.is_none()) {
            shift.pan += by;
        }
        self.anchor = top;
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

/// Logical px down from the table's top where its time starts: under the
/// columns' headers, where the newest commit sits unpanned.
pub const TABLE_HEAD: f32 = 92.0;
/// The table's time ruler's width, logical px.
pub const TABLE_RULER: f32 = 112.0;

/// Where `time` sits down the table laid out on `s`, logical px from the
/// table's top, the ruler `len` px long under [`TABLE_HEAD`]: newest at
/// the top. Its length cancels out unless the ruler is laid out side by
/// side from its other end, so a column needs no more than the ruler.
pub(super) fn table_y(s: &Scale, len: f32, time: f64) -> f32 {
    TABLE_HEAD + len - s.x(len, time)
}

/// The time at `y` px down the table: [`table_y`]'s inverse.
pub(super) fn table_time(s: &Scale, len: f32, y: f32) -> f64 {
    s.time(len, TABLE_HEAD + len - y)
}

/// A deck: px between its lines, how many show on each side of its
/// frame, how tall the line of where its commits
/// fall in its slot is, and how long its lines take to glide on a flip.
const DECK_GAP: f32 = 4.0;
const DECK_AROUND: f32 = 3.0;
const DECK_SPAN: f32 = 16.0;
const DECK_GLIDE: Duration = Duration::from_millis(180);

/// A deck's glide on a flip: from which pick to which, since when.
pub(super) struct Glide {
    from: f32,
    to: usize,
    start: Instant,
}

impl Glide {
    /// Where along the stack the deck stands at `now`, and whether it moves.
    fn pick(&self, now: Instant) -> (f32, bool) {
        let (e, moving) = ease(self.start, now);
        (self.from + (self.to as f32 - self.from) * e, moving)
    }
}

/// How far a deck's glide set off at `start` is at `now`, eased.
fn ease(start: Instant, now: Instant) -> (f32, bool) {
    let l =
        (now.saturating_duration_since(start).as_secs_f32() / DECK_GLIDE.as_secs_f32()).min(1.0);
    (l * l * (3.0 - 2.0 * l), l < 1.0)
}

/// Px of wheel that flip a stack by one commit.
pub(super) const FLIP_NOTCH: f32 = 20.0;

/// How long the card a stack opened around glows.
const FOCUS_GLOW: Duration = Duration::from_millis(1600);

/// Px inside a card's edge.
const CARD_PAD: f32 = 8.0;

/// Seconds the PC's time zone is ahead of UTC at `time`, Unix seconds; 0
/// for a time Windows can't say it for (before 1601).
#[cfg(windows)]
fn zone_offset(time: i64) -> i64 {
    use windows_sys::Win32::Foundation::SYSTEMTIME;
    use windows_sys::Win32::System::Time::SystemTimeToTzSpecificLocalTimeEx;
    let (year, month, day) = civil(time.div_euclid(86_400));
    let secs = time.rem_euclid(86_400);
    let utc = SYSTEMTIME {
        wYear: u16::try_from(year).unwrap_or(0),
        wMonth: month as u16,
        wDayOfWeek: 0,
        wDay: day as u16,
        wHour: (secs / 3_600) as u16,
        wMinute: (secs % 3_600 / 60) as u16,
        wSecond: (secs % 60) as u16,
        wMilliseconds: 0,
    };
    let mut local = utc;
    let read = unsafe { SystemTimeToTzSpecificLocalTimeEx(std::ptr::null(), &utc, &mut local) };
    if read == 0 {
        return 0;
    }
    let days = days_from_civil(local.wYear as i64, local.wMonth as i64, local.wDay as i64);
    let clock = local.wHour as i64 * 3_600 + local.wMinute as i64 * 60 + local.wSecond as i64;
    days * 86_400 + clock - time
}

#[cfg(not(windows))]
fn zone_offset(_: i64) -> i64 {
    0
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn slots_lay_commits_a_card_apart() {
        let noon = (days_from_civil(2025, 12, 3) * 86_400 + 43_200) as f64;
        let monday = (days_from_civil(2025, 12, 1) * 86_400) as f64;
        assert_eq!(Level::Week.start(noon, 0), monday);
        assert_eq!(
            Level::Day.start(noon, 3_600),
            monday + 2.0 * 86_400.0 - 3_600.0
        );
        let mut s = Scale::plain(1.0, 0.0, 30.0);
        s.slots = Some(Arc::new(Slots::even(Level::Each, vec![10.0, 20.0, 30.0])));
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
    fn a_newer_commit_moves_nothing_that_shows() {
        let mut r = Ruler {
            spp: 60.0,
            pan: 50.0,
            anchor: 1_000_000.0,
            level: None,
            ..Ruler::default()
        };
        let x = |r: &Ruler| r.at(r.spp, r.pan).x(400.0, 990_000.0);
        let before = x(&r);
        r.anchor_at(1_006_000.0);
        assert_eq!(r.anchor, 1_006_000.0);
        assert!((x(&r) - before).abs() < 1e-3);
    }

    #[test]
    fn scale_maps_time_both_ways() {
        let s = Scale::plain(60.0, 30.0, 1_000_000.0);
        let x = s.x(400.0, 994_000.0);
        assert!((s.time(400.0, x) - 994_000.0).abs() < 1e-3);
        assert!((s.x(400.0, 1_000_000.0) - (400.0 - PAD + 30.0)).abs() < 1e-3);
    }
}
