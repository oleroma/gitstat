//! Big mode's open rows. A click on a commit opens its row across the
//! table: each commit in it grows to show its card, as tall as that is up
//! to `CAP`, and scrolls inside with Ctrl+wheel. Ctrl+click opens that one
//! commit alone, whole; the other columns' rows grow with it, empty, so
//! the rows still line up across the table. A click on an open row closes
//! it.
//!
//! An open row holds its cells by commit, so new commits or a reload don't
//! move it to another; its height and each card's fade glide together.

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
    /// How tall it is laid out whole, its first line and its card, once
    /// it has been.
    natural: Option<f32>,
    /// Px its card is scrolled up, gliding.
    scroll: f32,
    scroll_glide: Glide,
    /// 1 while its card shows, 0 while only its first line does, gliding.
    alpha: f32,
    fade: Glide,
}

impl Cell {
    fn new(path: PathBuf, at: At) -> Self {
        Self {
            path,
            at,
            natural: None,
            scroll: 0.0,
            scroll_glide: None,
            alpha: 0.0,
            fade: None,
        }
    }

    /// How far its card shows at `now`: 0 to 1.
    pub fn alpha(&self, now: Instant) -> f32 {
        glided(self.alpha, self.fade, now).0.clamp(0.0, 1.0)
    }

    /// Px its card is scrolled up at `now`.
    pub fn scroll(&self, now: Instant) -> f32 {
        glided(self.scroll, self.scroll_glide, now).0
    }

    fn moving(&self, now: Instant) -> bool {
        glided(self.alpha, self.fade, now).1 || glided(self.scroll, self.scroll_glide, now).1
    }
}

pub(super) struct Open {
    pub id: u64,
    pub cells: Vec<Cell>,
    /// Opened with Ctrl: the one cell shown whole; the rest make room.
    full: Option<usize>,
    closing: bool,
    /// Its height as it will rest, and the glide there.
    height: f32,
    glide: Glide,
}

impl Open {
    /// Its height at `now`, and whether it is gliding.
    pub fn shown(&self, now: Instant) -> (f32, bool) {
        glided(self.height, self.glide, now)
    }

    /// Whether cell `i` shows its card when open, rather than only making
    /// room.
    fn shows(&self, i: usize) -> bool {
        matches!(self.cells[i].at, At::Commit(_)) && self.full.is_none_or(|f| f == i)
    }

    /// Whether cell `i` is drawn as a card now: it shows one, or one
    /// still fades out.
    pub fn draws_card(&self, i: usize, now: Instant) -> bool {
        (self.shows(i) && !self.closing) || self.cells[i].alpha(now) > 0.0
    }

    /// Its height open, once its cards have been laid out.
    fn open_height(&self) -> Option<f32> {
        let shown = (0..self.cells.len()).filter(|&i| self.shows(i));
        let h = match self.full {
            Some(f) => self.cells[f].natural,
            None => shown
                .filter_map(|i| self.cells[i].natural)
                .map(|h| h.min(CAP))
                .reduce(f32::max),
        };
        h.map(|h| h.max(ROW))
    }

    /// Sets where its height and its cards' fades go, gliding there over
    /// `over` from wherever they show.
    fn retarget(&mut self, now: Instant, over: Duration) {
        let open = self.open_height();
        let to = match open {
            Some(h) if !self.closing => h,
            _ => ROW,
        };
        if (to - self.height).abs() > 0.01 {
            let (shown, _) = self.shown(now);
            self.glide = Some((shown, now, over));
            self.height = to;
        }
        // The cards fade with the height, starting once it is known.
        for i in 0..self.cells.len() {
            let want = if self.shows(i) && !self.closing && open.is_some() {
                1.0
            } else {
                0.0
            };
            let c = &mut self.cells[i];
            if (want - c.alpha).abs() > 0.01 {
                let shown = c.alpha(now);
                c.fade = Some((shown, now, over));
                c.alpha = want;
            }
        }
    }

    fn moving(&self, now: Instant) -> bool {
        self.shown(now).1 || self.cells.iter().any(|c| c.moving(now))
    }

    fn find(&self, path: &Path, at: &At) -> Option<usize> {
        self.cells
            .iter()
            .position(|c| c.path == path && &c.at == at)
    }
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
            let (height, _) = o.shown(now);
            for (i, c) in o.cells.iter().enumerate() {
                if c.path != path {
                    continue;
                }
                let Some(pos) = column::pos_of(g, dirty, &c.at) else {
                    continue;
                };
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

    /// Opens or closes the row of `path`'s commit `row`: `whole`, that
    /// commit alone and whole. With `together`, the columns line up, so a
    /// row opens across the table.
    pub(super) fn toggle_open(
        &mut self,
        path: &Path,
        row: usize,
        whole: bool,
        together: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(id) = self.commit_id(path, row) else {
            return;
        };
        let at = At::Commit(id);
        let now = Instant::now();
        self.unhover();
        if let Some(o) = self.open.iter_mut().find(|o| o.find(path, &at).is_some()) {
            let i = o.find(path, &at).unwrap_or_default();
            if o.closing {
                // Opened again on its way shut.
                o.closing = false;
                o.full = whole.then_some(i);
            } else if whole && o.full != Some(i) {
                // From the row to this cell whole, or from another cell.
                o.full = Some(i);
            } else {
                o.closing = true;
            }
            o.retarget(now, OPEN);
            let closing = o.closing;
            if closing {
                self.forget_closed(OPEN, cx);
            } else {
                self.request_message(path, row, cx);
                self.request_stat(path, row, cx);
            }
            cx.notify();
            return;
        }

        // The cells: the commit, and with the columns together whatever
        // sits level with it in every other column.
        let mut cells = vec![Cell::new(path.to_path_buf(), at)];
        if together && let Some(slot) = self.slots.get(path) {
            let Some(g) = slot.graph.clone() else { return };
            let level = column::pos_of(g.as_ref(), self.dirty_of(path, cx), &cells[0].at)
                .map_or(0.0, |p| p as f32)
                - slot.top;
            for (p, s) in &self.slots {
                if p == path {
                    continue;
                }
                let Some(og) = &s.graph else { continue };
                let pos = level + s.top;
                if pos < -0.01 || (pos - pos.round()).abs() > 0.01 {
                    continue;
                }
                let Some(at) = column::at_pos(og, self.dirty_of(p, cx), pos.round() as usize)
                else {
                    continue;
                };
                if self.open.iter().any(|o| o.find(p, &at).is_some()) {
                    continue;
                }
                cells.push(Cell::new(p.clone(), at));
            }
        }
        self.open_next += 1;
        self.open.push(Open {
            id: self.open_next,
            cells,
            full: whole.then_some(0),
            closing: false,
            height: ROW,
            glide: None,
        });
        // What the cards show: read now, for each commit they show.
        let wanted: Vec<(PathBuf, usize)> = self
            .open
            .last()
            .map(|o| {
                (0..o.cells.len())
                    .filter(|&i| o.shows(i))
                    .filter_map(|i| {
                        let c = &o.cells[i];
                        let At::Commit(id) = &c.at else { return None };
                        let g = self.slots.get(&c.path)?.graph.as_ref()?;
                        let row = g.commits.iter().position(|k| &k.id == id)?;
                        Some((c.path.clone(), row))
                    })
                    .collect()
            })
            .unwrap_or_default();
        for (p, row) in wanted {
            self.request_message(&p, row, cx);
            self.request_stat(&p, row, cx);
        }
        cx.notify();
    }

    /// Cell `cell` of open row `id` is `height` px tall laid out whole.
    pub(super) fn measured(&mut self, id: u64, cell: usize, height: f32, cx: &mut Context<Self>) {
        let now = Instant::now();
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
        let now = Instant::now();
        let Some(o) = self.open.iter_mut().find(|o| o.id == id) else {
            return false;
        };
        let (shown, _) = o.shown(now);
        let Some(c) = o.cells.get_mut(cell) else {
            return false;
        };
        let max = c.natural.map_or(0.0, |n| (n - shown).max(0.0));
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
        let max = c.natural.map_or(0.0, |n| (n - o.height).max(0.0));
        (max, c.scroll(now).min(max))
    }

    /// Whether any open row is opening, closing or scrolling.
    pub(super) fn open_moving(&self, now: Instant) -> bool {
        self.open.iter().any(|o| o.moving(now))
    }

    /// Closes every open row over `over`, as the flip starts from rows at
    /// rest: true when any was open.
    pub(super) fn close_all(&mut self, over: Duration, cx: &mut Context<Self>) -> bool {
        let now = Instant::now();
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
                let now = Instant::now();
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
