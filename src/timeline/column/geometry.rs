//! Where a column's rows and dots go, down its body.

use super::*;

/// Where a column's rows and lanes sit. Rows are counted in "positions":
/// with uncommitted changes, HEAD and everything below it move down one, and
/// the work-in-progress dot takes the position HEAD left. A position is
/// `ROW` tall unless its row is open ([`Open`]): then as tall as `tall`
/// says, its dot on its first line.
#[derive(Clone, Default)]
pub(super) struct Geometry {
    pub(super) top: f32,
    pub(super) dirty: bool,
    pub(super) head: Option<usize>,
    pub(super) wip_pos: f32,
    pub(super) wip_lane: usize,
    pub(super) lanes: usize,
    /// The positions taller than `ROW`, in order, and how tall.
    pub(super) tall: Arc<Vec<(usize, f32)>>,
    /// Laid out in time ([`Times`]), or on the way there.
    pub(super) time: Option<Times>,
    /// Px further up than its place it shows, gliding there as new commits
    /// land.
    pub(super) slid: f32,
}

/// A column laid out in time: each commit's row's top, logical px from
/// the top of the table (which the body is lifted to while it shows
/// time), and how far from its rows to there it is, 0 to 1.
#[derive(Clone)]
pub(in crate::timeline) struct Times {
    pub tops: Arc<Vec<f32>>,
    pub e: f32,
}

impl Geometry {
    pub(super) fn new(g: &RepoGraph, dirty: bool, top: f32) -> Self {
        let rows = g.layout.nodes.len();
        let head = g.head_row.filter(|&r| r < rows);
        let wip_lane = head.map_or(0, |h| g.layout.free_lane_above(h));
        // The uncommitted changes' dot may need a lane past the tree's.
        let lanes = match dirty {
            true => g.layout.width.max(wip_lane + 1),
            false => g.layout.width,
        };
        Geometry {
            top,
            dirty,
            head,
            wip_pos: head.map_or(0.0, |h| h as f32),
            wip_lane,
            lanes: lanes.clamp(1, LANES),
            tall: Arc::default(),
            time: None,
            slid: 0.0,
        }
    }

    pub(super) fn with_tall(mut self, tall: Vec<(usize, f32)>) -> Self {
        self.tall = Arc::new(tall);
        self
    }

    pub(super) fn with_slid(mut self, slid: f32) -> Self {
        self.slid = slid;
        self
    }

    pub(super) fn with_times(mut self, time: Option<Times>) -> Self {
        self.time = time.filter(|t| t.e > 0.0 && !t.tops.is_empty());
        self
    }

    /// The commit row at position `pos`, or none for the
    /// work-in-progress dot's.
    pub(super) fn row_at(&self, pos: usize) -> Option<usize> {
        if !self.dirty {
            return Some(pos);
        }
        if pos as f32 == self.wip_pos {
            return None;
        }
        if self.head.is_none_or(|h| pos > h) {
            Some(pos - 1)
        } else {
            Some(pos)
        }
    }

    /// Where position `pos` starts laid out in time: its commit's top
    /// (past the last commit, a row each further on), the
    /// work-in-progress dot a row over HEAD's. Fractional between two.
    pub(super) fn time_top(&self, t: &Times, pos: f32) -> f32 {
        let whole = pos.floor().max(0.0);
        let at = |p: usize| -> f32 {
            let tops = &t.tops;
            let last = tops.len() - 1;
            match self.row_at(p) {
                None => tops[self.head.unwrap_or(0).min(last)] - ROW,
                Some(r) if r <= last => tops[r],
                Some(r) => tops[last] + (r - last) as f32 * ROW,
            }
        };
        let a = at(whole as usize);
        let f = pos - whole;
        if f > 0.0 {
            a + (at(whole as usize + 1) - a) * f
        } else {
            a
        }
    }

    pub(super) fn pos(&self, row: usize) -> f32 {
        let shifted = self.dirty && self.head.is_none_or(|h| row >= h);
        row as f32 + if shifted { 1.0 } else { 0.0 }
    }

    /// How tall position `pos` is: in time, a row whatever opens it,
    /// as its rows' tops stay where their times are.
    pub(super) fn height(&self, pos: usize) -> f32 {
        let plain = self
            .tall
            .iter()
            .find(|&&(p, _)| p == pos)
            .map_or(ROW, |&(_, h)| h);
        match &self.time {
            Some(t) => plain + (ROW - plain) * t.e,
            None => plain,
        }
    }

    /// Where the line under position `pos` runs, from the body's top: at
    /// its foot, or in time, where the next row starts when that comes
    /// first.
    pub(super) fn bottom(&self, pos: usize) -> f32 {
        let foot = self.row_top(pos as f32) + self.height(pos);
        if self.time.is_some() {
            foot.min(self.row_top(pos as f32 + 1.0))
        } else {
            foot
        }
    }

    /// How far down from position 0 position `pos` starts; part way into
    /// it for a fractional one.
    pub(super) fn start(&self, pos: f32) -> f32 {
        let pos = pos.max(0.0);
        let whole = pos.floor() as usize;
        let above: f32 = self
            .tall
            .iter()
            .filter(|&&(p, _)| p < whole)
            .map(|&(_, h)| h - ROW)
            .sum();
        whole as f32 * ROW + above + pos.fract() * self.height(whole)
    }

    /// The position `y` px down from position 0, fractional part way
    /// into one: [`Geometry::start`]'s inverse.
    pub(super) fn pos_at(&self, y: f32) -> f32 {
        let mut y = y.max(0.0);
        let mut at = 0usize;
        for &(p, h) in self.tall.iter() {
            let plain = (p - at) as f32 * ROW;
            if y < plain {
                break;
            }
            y -= plain;
            if y < h {
                return p as f32 + y / h;
            }
            y -= h;
            at = p + 1;
        }
        at as f32 + y / ROW
    }

    /// Where position `pos` starts, from the body's top: in rows, or in
    /// time, or on the way between.
    pub(super) fn row_top(&self, pos: f32) -> f32 {
        let rows = self.start(pos) - self.start(self.top) - self.slid;
        match &self.time {
            Some(t) => rows + (self.time_top(t, pos) - rows) * t.e,
            None => rows,
        }
    }

    /// y of a position's dot, from the body's top: on its first line.
    pub(super) fn y(&self, pos: f32) -> f32 {
        self.row_top(pos) + ROW / 2.0
    }

    pub(super) fn x(&self, lane: usize) -> f32 {
        PAD + lane.min(LANES - 1) as f32 * LANE
    }

    pub(super) fn text_left(&self) -> f32 {
        self.x(self.lanes.max(1) - 1) + PAD
    }

    /// Where `row` on `lane` is drawn in a body whose corner is at `o`,
    /// in a window of scale `s`, of a tree `rows` rows long: on the device
    /// pixel grid, so runs are crisp and bends meet them exactly.
    pub(super) fn at(&self, s: f32, o: (f32, f32), rows: usize, row: f32, lane: f32) -> (f32, f32) {
        // Fractional rows only come from segment ends, which are whole.
        let pos = if row >= rows as f32 {
            row + if self.dirty { 1.0 } else { 0.0 }
        } else {
            self.pos(row as usize)
        };
        (
            ink::pos(s, o.0 + self.x(lane.round() as usize), STROKE),
            ink::pos(s, o.1 + self.y(pos), STROKE),
        )
    }

    /// The positions in view for a body this tall, as rows: a row of
    /// slack below for the shift a dirty tree makes.
    pub(super) fn rows_in(&self, height: Pixels) -> std::ops::Range<usize> {
        if let Some(t) = &self.time {
            // Each row's top only ever goes down the column, in rows, in
            // time and on the way: the first and the last in view.
            let h = f32::from(height);
            let n = t.tops.len();
            let top_of = |r: usize| self.row_top(self.pos(r));
            let first = partition(n, |r| top_of(r) + ROW < 0.0);
            let last = partition(n, |r| top_of(r) <= h);
            return first.saturating_sub(1)..(last + 2).max(first);
        }
        let from = self.start(self.top) + self.slid;
        let first = match self.slid {
            0.0 => self.top.floor().max(0.0) as usize,
            _ => self.pos_at(from).floor() as usize,
        };
        let last = self.pos_at(from + f32::from(height)).floor() as usize;
        first..last + 2
    }
}

/// Where the bend from the dot at `upper` down to the one at `lower`
/// starts: across a gap taller than a plain row (an open row, the
/// uncommitted changes' dot), it keeps a plain row's height and comes
/// last, next to the lower dot, a straight run on the upper lane leading
/// to it. `s` is the window's scale.
pub(in crate::timeline) fn bend_start(s: f32, upper: (f32, f32), lower: (f32, f32)) -> (f32, f32) {
    let bend = (ROW * s).round() / s;
    if lower.1 - upper.1 > bend + 0.5 {
        (upper.0, lower.1 - bend)
    } else {
        upper
    }
}

/// How many of `0..n` come before the first for which `pred` fails, as
/// `pred` holds for a run from 0 and then never again.
pub(super) fn partition(n: usize, pred: impl Fn(usize) -> bool) -> usize {
    let (mut lo, mut hi) = (0, n);
    while lo < hi {
        let mid = (lo + hi) / 2;
        if pred(mid) {
            lo = mid + 1;
        } else {
            hi = mid;
        }
    }
    lo
}

/// Where a column body at its newest commits puts its tree, for the flip
/// to turn the tree to.
#[derive(Clone)]
pub(in crate::timeline) struct ColumnGeo {
    pub(super) geo: Geometry,
    pub(super) s: f32,
    pub(super) o: (f32, f32),
    pub(super) bottom: f32,
    pub(super) rows: usize,
}

impl ColumnGeo {
    pub(in crate::timeline) fn new(
        bounds: Bounds<Pixels>,
        g: &RepoGraph,
        dirty: bool,
        s: f32,
    ) -> Self {
        Self {
            geo: Geometry::new(g, dirty, 0.0),
            s,
            o: (f32::from(bounds.left()), f32::from(bounds.top())),
            bottom: f32::from(bounds.bottom()),
            rows: g.layout.nodes.len(),
        }
    }

    pub(in crate::timeline) fn at(&self, row: f32, lane: f32) -> (f32, f32) {
        self.geo.at(self.s, self.o, self.rows, row, lane)
    }

    /// The body's bottom edge.
    pub(in crate::timeline) fn bottom(&self) -> f32 {
        self.bottom
    }

    /// The rows it draws, a row of slack each side.
    pub(in crate::timeline) fn rows(&self) -> (usize, usize) {
        let span = self.geo.rows_in(px(self.bottom - self.o.1));
        (span.start.saturating_sub(1), (span.end + 1).min(self.rows))
    }

    /// The work-in-progress dot's centre, and the ends of the dashed
    /// noodle that joins it to HEAD (at HEAD, at the dot) when there is a
    /// HEAD commit. `r` is the dot's radius.
    pub(in crate::timeline) fn wip(&self, g: &RepoGraph, r: f32) -> super::super::Wip {
        let c = (
            ink::pos(self.s, self.o.0 + self.geo.x(self.geo.wip_lane), STROKE),
            ink::pos(self.s, self.o.1 + self.geo.y(self.geo.wip_pos), STROKE),
        );
        let noodle = self.geo.head.map(|h| {
            let to = self.at(h as f32, g.layout.nodes[h].lane as f32);
            [(to.0, to.1 - DOT), (c.0, c.1 + r)]
        });
        (c, noodle)
    }
}
