//! Big mode's open rows. A click on a commit opens its row across the
//! table: each commit in it grows to show its card, as tall as that is up
//! to `CAP`, and scrolls inside with Ctrl+wheel. A click on an open row
//! closes it.
//!
//! Ctrl+click opens one commit whole, on its own: only its column grows,
//! so the table no longer lines up there until the next row opens, which
//! closes it (or takes it in). Ctrl+click on a cell of an open row shows
//! that cell whole until the next click.
//!
//! An open row holds its cells by commit, so new commits or a reload don't
//! move it to another; each cell's height and its card's fade glide
//! together.

use super::column::{self, ROW};
use super::{GLIDE, Timelines, glided};
use gpui::Context;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Px an open row is at most, in a row opened across the table.
pub(super) const CAP: f32 = 216.0;
/// How long a row takes to open or close.
pub(super) const OPEN: Duration = Duration::from_millis(260);

/// What a cell of an open row is at.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum At {
    Commit(String),
    /// The uncommitted changes' row: it only makes room.
    Wip,
}

type Glide = Option<(f32, Instant, Duration)>;

pub(super) struct Cell {
    pub path: PathBuf,
    pub at: At,
    /// Shown whole, past the row's cap.
    whole: bool,
    /// How tall it is laid out whole, its first line and its card, once
    /// it has been.
    natural: Option<f32>,
    /// Its height as it will rest, and the glide there.
    height: f32,
    glide: Glide,
    /// Px its card is scrolled up, gliding.
    scroll: f32,
    scroll_glide: Glide,
    /// 1 while its card shows, 0 while only its first line does, gliding.
    alpha: f32,
    fade: Glide,
}

impl Cell {
    fn new(path: PathBuf, at: At, whole: bool) -> Self {
        Self {
            path,
            at,
            whole,
            natural: None,
            height: ROW,
            glide: None,
            scroll: 0.0,
            scroll_glide: None,
            alpha: 0.0,
            fade: None,
        }
    }

    /// Its height at `now`.
    pub fn shown(&self, now: Instant) -> f32 {
        glided(self.height, self.glide, now).0
    }

    /// How far its card shows at `now`: 0 to 1.
    pub fn alpha(&self, now: Instant) -> f32 {
        glided(self.alpha, self.fade, now).0.clamp(0.0, 1.0)
    }

    /// Px its card is scrolled up at `now`.
    pub fn scroll(&self, now: Instant) -> f32 {
        glided(self.scroll, self.scroll_glide, now).0
    }

    /// Whether it shows a card when open, rather than only making room.
    fn shows(&self) -> bool {
        matches!(self.at, At::Commit(_))
    }

    /// How far its card may scroll: what of it the cell's height leaves
    /// out once it rests.
    fn max_scroll(&self) -> f32 {
        self.natural.map_or(0.0, |n| (n - self.height).max(0.0))
    }

    fn moving(&self, now: Instant) -> bool {
        glided(self.height, self.glide, now).1
            || glided(self.alpha, self.fade, now).1
            || glided(self.scroll, self.scroll_glide, now).1
    }
}

pub(super) struct Open {
    pub id: u64,
    pub cells: Vec<Cell>,
    /// Opened with Ctrl: one cell, whole, on its own.
    solo: bool,
    closing: bool,
}

impl Open {
    /// Whether cell `i` is drawn as a card now: it shows one, or one
    /// still fades out.
    pub fn draws_card(&self, i: usize, now: Instant) -> bool {
        (self.cells[i].shows() && !self.closing) || self.cells[i].alpha(now) > 0.0
    }

    /// The row's height open, its cells' cards capped, once one has been
    /// laid out. A cell shown whole counts capped too, so the rest stay as
    /// they were.
    fn row_height(&self) -> Option<f32> {
        self.cells
            .iter()
            .filter(|c| c.shows())
            .filter_map(|c| c.natural)
            .map(|h| h.min(CAP))
            .reduce(f32::max)
    }

    /// Sets where its cells' heights and their cards' fades go, gliding
    /// there over `over` from wherever they show.
    fn retarget(&mut self, now: Instant, over: Duration) {
        let row = self.row_height();
        let closing = self.closing;
        for c in &mut self.cells {
            let to = if closing {
                None
            } else if c.whole {
                c.natural.map(|n| row.map_or(n, |r| n.max(r)))
            } else {
                row
            };
            let alpha = if c.shows() && to.is_some() { 1.0 } else { 0.0 };
            let to = to.unwrap_or(ROW).max(ROW);
            if (to - c.height).abs() > 0.01 {
                c.glide = Some((c.shown(now), now, over));
                c.height = to;
            }
            // The card fades with the height, starting once it is known.
            if (alpha - c.alpha).abs() > 0.01 {
                c.fade = Some((c.alpha(now), now, over));
                c.alpha = alpha;
            }
            // Scrolled no further than it can be at its new height.
            let max = c.max_scroll();
            if c.scroll > max {
                c.scroll_glide = Some((c.scroll(now), now, over));
                c.scroll = max;
            }
        }
    }

    fn moving(&self, now: Instant) -> bool {
        self.cells.iter().any(|c| c.moving(now))
    }

    fn find(&self, path: &Path, at: &At) -> Option<usize> {
        self.cells
            .iter()
            .position(|c| c.path == path && &c.at == at)
    }
}

/// What a click on a commit opens or closes.
#[derive(Clone, Copy)]
pub(super) enum Opens {
    /// Its row.
    Row,
    /// The commit alone and whole, or whole in its open row (a Ctrl+click).
    Commit,
}

/// An open row's cell as a column draws it: its position, its height
/// now, and which cell it is when it shows a card.
pub(super) struct Tall {
    pub pos: usize,
    pub height: f32,
    /// The open row's id and the cell's index, when it draws a card.
    pub card: Option<(u64, usize)>,
}

impl Timelines {
    pub(super) fn dirty_of(&self, path: &Path, cx: &gpui::App) -> bool {
        let state = self.state.read(cx);
        state
            .statuses
            .iter()
            .chain(&state.remote_statuses)
            .find(|s| s.path == path)
            .is_some_and(|s| s.dirty)
    }

    /// `path`'s open cells, by position, for its column to draw at `now`.
    pub(super) fn tall_cells(
        &self,
        path: &Path,
        g: &crate::repo_graph::RepoGraph,
        dirty: bool,
        now: Instant,
    ) -> Vec<Tall> {
        let mut out: Vec<Tall> = Vec::new();
        for o in &self.open {
            for (i, c) in o.cells.iter().enumerate() {
                if c.path != path {
                    continue;
                }
                let Some(pos) = column::pos_of(g, dirty, &c.at) else {
                    continue;
                };
                let height = c.shown(now);
                let card = o.draws_card(i, now).then_some((o.id, i));
                match out.iter_mut().find(|t| t.pos == pos) {
                    Some(t) => {
                        if height > t.height {
                            t.height = height;
                        }
                        t.card = t.card.or(card);
                    }
                    None => out.push(Tall { pos, height, card }),
                }
            }
        }
        out.sort_by_key(|t| t.pos);
        out
    }

    /// The open row `id`.
    pub(super) fn open_row(&self, id: u64) -> Option<&Open> {
        self.open.iter().find(|o| o.id == id)
    }

    /// A click on `path`'s commit `row`: opens or closes what `opens`
    /// says. With the columns scrolled together, they line up, so a row
    /// opens across the table.
    pub(super) fn toggle_open(
        &mut self,
        path: &Path,
        row: usize,
        opens: Opens,
        cx: &mut Context<Self>,
    ) {
        let together = self.state.read(cx).config.scroll_together;
        let ctrl = match opens {
            Opens::Row => false,
            Opens::Commit => true,
        };
        let Some(id) = self.commit_id(path, row) else {
            return;
        };
        let at = At::Commit(id);
        let now = crate::motion::now();
        self.unhover();

        // Any click ends a cell shown whole in an open row: back to the
        // row's cap.
        let mut was_whole = false;
        for o in self.open.iter_mut().filter(|o| !o.solo && !o.closing) {
            let mut changed = false;
            for c in o.cells.iter_mut().filter(|c| c.whole) {
                was_whole |= c.path == path && c.at == at;
                c.whole = false;
                changed = true;
            }
            if changed {
                o.retarget(now, OPEN);
            }
        }

        let found = self.open.iter().position(|o| o.find(path, &at).is_some());
        if let Some(k) = found {
            let o = &mut self.open[k];
            let i = o.find(path, &at).unwrap_or_default();
            if o.closing {
                // Opened again on its way shut.
                o.closing = false;
                o.cells[i].whole |= ctrl;
            } else if o.solo || (!was_whole && !ctrl) {
                o.closing = true;
            } else if ctrl && !was_whole {
                o.cells[i].whole = true;
            }
            o.retarget(now, OPEN);
            if o.closing {
                self.forget_closed(OPEN, cx);
            } else {
                self.request_message(path, row, cx);
                self.request_stat(path, row, cx);
            }
            cx.notify();
            return;
        }

        if ctrl {
            self.push_open(vec![Cell::new(path.to_path_buf(), at, true)], true, cx);
            return;
        }

        // A row opens: the commit, and with the columns together whatever
        // sits level with it in every other column. Cells opened alone
        // close, as the row lines the table up again; one in this row
        // goes on into it.
        let mut cells = vec![Cell::new(path.to_path_buf(), at, false)];
        if together && let Some(slot) = self.slots.get(path) {
            let Some(g) = slot.graph.clone() else { return };
            let level = column::pos_of(g.as_ref(), self.dirty_of(path, cx), &cells[0].at)
                .map_or(0.0, |p| p as f32)
                - slot.top;
            let mut level_with = Vec::new();
            for (p, s) in &self.slots {
                if p == path {
                    continue;
                }
                let Some(og) = &s.graph else { continue };
                let pos = level + s.top;
                if pos < -0.01 || (pos - pos.round()).abs() > 0.01 {
                    continue;
                }
                if let Some(at) = column::at_pos(og, self.dirty_of(p, cx), pos.round() as usize) {
                    level_with.push((p.clone(), at));
                }
            }
            for (p, at) in level_with {
                let taken = self
                    .open
                    .iter_mut()
                    .find(|o| o.solo && o.find(&p, &at).is_some())
                    .map(|o| o.cells.remove(0));
                match taken {
                    Some(mut c) => {
                        c.whole = false;
                        cells.push(c);
                    }
                    None if self
                        .open
                        .iter()
                        .any(|o| !o.closing && o.find(&p, &at).is_some()) => {}
                    None => cells.push(Cell::new(p, at, false)),
                }
            }
        }
        self.open.retain(|o| !o.cells.is_empty());
        let mut closed = false;
        for o in self.open.iter_mut().filter(|o| o.solo && !o.closing) {
            o.closing = true;
            o.retarget(now, OPEN);
            closed = true;
        }
        if closed {
            self.forget_closed(OPEN, cx);
        }
        self.push_open(cells, false, cx);
    }

    /// Opens a row of `cells`, and reads what their cards show.
    fn push_open(&mut self, cells: Vec<Cell>, solo: bool, cx: &mut Context<Self>) {
        let wanted: Vec<(PathBuf, usize)> = cells
            .iter()
            .filter_map(|c| {
                let At::Commit(id) = &c.at else { return None };
                let g = self.slots.get(&c.path)?.graph.as_ref()?;
                let row = g.commits.iter().position(|k| &k.id == id)?;
                Some((c.path.clone(), row))
            })
            .collect();
        self.open_next += 1;
        let mut o = Open {
            id: self.open_next,
            cells,
            solo,
            closing: false,
        };
        // Cells taken in from elsewhere already know their size.
        o.retarget(crate::motion::now(), OPEN);
        self.open.push(o);
        for (p, row) in wanted {
            self.request_message(&p, row, cx);
            self.request_stat(&p, row, cx);
        }
        cx.notify();
    }

    /// Cell `cell` of open row `id` is `height` px tall laid out whole.
    pub(super) fn measured(&mut self, id: u64, cell: usize, height: f32, cx: &mut Context<Self>) {
        let now = crate::motion::now();
        let Some(o) = self.open.iter_mut().find(|o| o.id == id) else {
            return;
        };
        let Some(c) = o.cells.get_mut(cell) else {
            return;
        };
        if c.natural.is_some_and(|n| (n - height).abs() < 0.5) {
            return;
        }
        c.natural = Some(height);
        if !o.closing {
            o.retarget(now, OPEN);
        }
        cx.notify();
    }

    /// Scrolls cell `cell` of open row `id` `dy` px down its card (negative:
    /// up): false when it all shows, so there is nothing to scroll.
    pub(super) fn scroll_cell(
        &mut self,
        id: u64,
        cell: usize,
        dy: f32,
        cx: &mut Context<Self>,
    ) -> bool {
        let now = crate::motion::now();
        let Some(o) = self.open.iter_mut().find(|o| o.id == id) else {
            return false;
        };
        let Some(c) = o.cells.get_mut(cell) else {
            return false;
        };
        let max = c.natural.map_or(0.0, |n| (n - c.shown(now)).max(0.0));
        if max < 0.5 {
            return false;
        }
        let to = (c.scroll + dy).clamp(0.0, max);
        if (to - c.scroll).abs() > 0.01 {
            let from = c.scroll(now);
            c.scroll_glide = Some((from, now, GLIDE));
            c.scroll = to;
            cx.notify();
        }
        true
    }

    /// How far cell `cell` of open row `id` may scroll at `now`, and how
    /// far it is.
    pub(super) fn cell_scroll(&self, id: u64, cell: usize, now: Instant) -> (f32, f32) {
        let Some(o) = self.open_row(id) else {
            return (0.0, 0.0);
        };
        let Some(c) = o.cells.get(cell) else {
            return (0.0, 0.0);
        };
        let max = c.max_scroll();
        (max, c.scroll(now).min(max))
    }

    /// Whether any open row is opening, closing or scrolling.
    pub(super) fn open_moving(&self, now: Instant) -> bool {
        self.open.iter().any(|o| o.moving(now))
    }

    /// Closes every open row over `over`, as the flip starts from rows at
    /// rest: true when any was open.
    pub(super) fn close_all(&mut self, over: Duration, cx: &mut Context<Self>) -> bool {
        let now = crate::motion::now();
        let mut any = false;
        for o in &mut self.open {
            if !o.closing || o.moving(now) {
                any = true;
            }
            o.closing = true;
            o.retarget(now, over);
        }
        if any {
            self.forget_closed(over, cx);
        }
        any
    }

    /// Drops the open rows that have closed, once `over` has passed.
    fn forget_closed(&mut self, over: Duration, cx: &mut Context<Self>) {
        let timer = cx
            .background_executor()
            .timer(over + Duration::from_millis(30));
        cx.spawn(async move |this, cx| {
            timer.await;
            this.update(cx, |this, cx| {
                let now = crate::motion::now();
                let before = this.open.len();
                this.open.retain(|o| !o.closing || o.moving(now));
                if this.open.len() != before {
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }
}
