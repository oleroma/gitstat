//! Big mode: each repo a column of the table, headed by its checkout and
//! stats, its history running down as a vertical tree with each commit's
//! hash, subject and line stats beside its dot.
//!
//! A column shares its repo's slot with the strip, so the same graph, but
//! scrolls on its own: wheeling the panel's strips leaves the table where
//! it was. The column's top rests on the newest row rather than on HEAD, so
//! commits not yet pulled stay in sight above it.

use super::card::CardText;
use super::open::{At, Opens, Tall};
use super::{
    Axis, Colors, Dot, Draw, Grow, Hover, STEP, Timelines, TreeBy, chrono, ink, table_ruler,
};
use crate::git::RepoStatus;
use crate::graph::{self, Class, Seg};
use crate::history::{self, Ref};
use crate::motion::{self, Rolling};
use crate::repo_graph::RepoGraph;
use crate::repo_info::Checkout;
use crate::view::Palette;
use gpui::{
    AnyElement, App, Bounds, ClipboardItem, ContentMask, Context, DispatchPhase, ElementId, Entity,
    Hitbox, HitboxBehavior, Hsla, IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent,
    ParentElement, Pixels, Point, ScrollWheelEvent, Styled, Window, canvas, div, point, prelude::*,
    px,
};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};
mod paint;
use paint::{
    ColumnPaint, column_ends, column_health_body, column_wheel, paint_column, reading, row_bottoms,
};
mod geometry;
pub(in crate::timeline) use geometry::ColumnGeo;
pub(super) use geometry::bend_start;
use geometry::{Geometry, Times};
mod glance;
mod glide;
pub(in crate::timeline) use glance::Glance;

/// A column's width.
pub const COLUMN_WIDTH: f32 = 380.0;
/// Px between commits down a column.
pub(super) const ROW: f32 = 24.0;

/// A stack's card side by side: its top commit's line, and its card
/// under it at a fixed height.
pub(super) const STACK_CARD: f32 = 132.0;

/// Px a row of stacks takes down the table: a card and the plates under
/// it.
pub(super) const STACK_SLOT: f32 = STACK_CARD + 12.0;
/// Px between lanes across a column.
pub(super) const LANE: f32 = 12.0;
/// Lanes a column shows; the rest fold into a dimmed last lane.
pub(super) const LANES: usize = 8;
pub(super) const DOT: f32 = 4.0;
const DOT_HOVER: f32 = 5.5;
/// How strong the band behind the row under the mouse is, of the wash a
/// button lights with.
const ROW_LIT: f32 = 0.6;
pub(super) const STROKE: f32 = 1.75;
/// How wide the band under another worktree's line is.
pub(super) const BAND: f32 = 10.0;
/// Px from the column's left edge to lane 0.
pub(super) const PAD: f32 = 14.0;
/// Commits whose stats one git call reads.
const STATS_BATCH: usize = 64;
/// How long after a failed batch its line stats are asked for again.
pub(super) const STATS_RETRY: Duration = Duration::from_secs(10);

/// A repo's column in pieces, for the scene: the words its header shows
/// beside the name, and its elements.
pub struct Column {
    pub checkout: gpui::SharedString,
    pub status: gpui::SharedString,
    /// Over the header's name and the line under it, for the mouse.
    pub title: AnyElement,
    /// The repo at a glance, under them; none until its history is read.
    pub glance: Option<AnyElement>,
    /// The tree with its rows' words, when it was asked for.
    pub body: Option<AnyElement>,
    /// With lines between its rows (the columns scroll together, so they
    /// run across the table): where each row in view ends, logical px
    /// down from its body's top, for [`row_lines`].
    pub lines: Option<Vec<f32>>,
    /// How far it is laid out in time, 0 to 1: its body is lifted that
    /// much of the way to the table's top, where time starts.
    pub time: f32,
}

impl Timelines {
    /// The repo to bring into view when big mode next draws, once.
    pub fn take_focus(&mut self) -> Option<PathBuf> {
        self.focus.take()
    }

    /// Asks big mode to show `path`'s column.
    pub fn focus(&mut self, path: &Path) {
        self.focus = Some(path.to_path_buf());
    }

    /// The first row a column shows at `now`, fractional while between rows
    /// or gliding, and whether it is gliding.
    fn column_top(&self, path: &Path, now: Instant) -> (f32, bool) {
        self.slots
            .get(path)
            .map_or((0.0, false), |slot| slot.shown_top(now))
    }

    /// How many rows further down than its place `path`'s tree shows, as
    /// new commits land.
    fn column_slid(&self, path: &Path, now: Instant) -> f32 {
        self.slots.get(path).map_or(0.0, |s| s.landing.slid(now).1)
    }

    /// Scrolls a column `rows` rows down (negative: up), loading more
    /// history near the end. With the columns scrolled together, every
    /// column moves to the same row, as far as it has rows.
    fn scroll_column(&mut self, path: &Path, rows: f32, by: ScrollBy, cx: &mut Context<Self>) {
        self.seek_commit = None;
        let together = self.state.read(cx).config.scroll_together;
        let Some(own) = self.slots.get(path).and_then(|s| {
            let g = s.graph.as_ref()?;
            Some((s.top, last_top(g)))
        }) else {
            return;
        };
        let to = if together {
            // Go on from where the columns were scrolled together, unless
            // this column shows something else (scrolled before the setting
            // was on, or moved by a reload): then the rest line up with it.
            let base = if (self.table_top.min(own.1) - own.0).abs() < 1e-3 {
                self.table_top
            } else {
                own.0
            };
            let longest = self
                .slots
                .values()
                .filter_map(|s| s.graph.as_deref().map(last_top))
                .fold(0.0, f32::max);
            (base + rows).clamp(0.0, longest)
        } else {
            (own.0 + rows).clamp(0.0, own.1)
        };
        if together {
            self.table_top = to;
        }
        let now = crate::motion::now();
        let mut more = Vec::new();
        for (p, slot) in self.slots.iter_mut() {
            if !together && p != path {
                continue;
            }
            let Some(g) = &slot.graph else { continue };
            let top = to.min(last_top(g));
            if !g.end && (g.commits.len() as f32 - top) * STEP < super::PRELOAD {
                more.push(p.clone());
            }
            match by {
                ScrollBy::Wheel(step) => slot.glide_top_to(top, step, now),
                ScrollBy::LetGo(speed) => slot.coast_top_to(top, speed, now),
                ScrollBy::Drag => {
                    slot.top = top;
                    slot.top_glide = None;
                }
            }
        }
        for p in more {
            self.load_more(&p, cx);
        }
        self.unhover();
        cx.notify();
    }

    /// Scrolls a column `dy` px down (negative: up), through its open rows
    /// as they are tall.
    fn scroll_column_px(&mut self, path: &Path, dy: f32, by: ScrollBy, cx: &mut Context<Self>) {
        let Some((g, top)) = self
            .slots
            .get(path)
            .and_then(|s| Some((s.graph.clone()?, s.top)))
        else {
            return;
        };
        let dirty = self.dirty_of(path, cx);
        let geo = self.geometry(path, &g, dirty, top, crate::motion::now());
        // Up past its own first row, for columns scrolled together: they
        // may be further down than this one goes.
        let y = geo.start(top) + dy;
        let rows = geo.pos_at(y) - top + y.min(0.0) / ROW;
        let by = match by {
            ScrollBy::LetGo(speed) => ScrollBy::LetGo(speed * rows / dy),
            ScrollBy::Wheel(_) | ScrollBy::Drag => by,
        };
        self.scroll_column(path, rows, by, cx);
    }

    /// A press on `path`'s column, on commit `row` if any: it opens the
    /// row when let go where it was, or grabs the table when it moves.
    fn press(&mut self, path: &Path, row: Option<usize>, e: &MouseDownEvent) {
        self.press = Some(Press {
            path: path.to_path_buf(),
            row,
            ctrl: e.modifiers.control,
            clicks: e.click_count,
            start: e.position,
            last: e.position,
            dragging: false,
            speed: Default::default(),
        });
    }

    /// The mouse moved to `at` with its button down: once it has gone
    /// further than a click would, the table follows it, the columns
    /// up and down here, and the px it moved sideways for the window to
    /// move the table by.
    pub fn drag(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) -> Option<f32> {
        let p = self.press.as_mut()?;
        if !p.dragging {
            let (dx, dy) = (f32::from(at.x - p.start.x), f32::from(at.y - p.start.y));
            if dx.hypot(dy) < DRAG_SLOP {
                return None;
            }
            p.dragging = true;
            // The columns are taken hold of where they show.
            for slot in self.slots.values_mut() {
                slot.hold_top(crate::motion::now());
            }
        }
        let (dx, dy) = (f32::from(at.x - p.last.x), f32::from(at.y - p.last.y));
        p.last = at;
        let (across, down) = &mut p.speed;
        across.moved(dx, crate::motion::now());
        down.moved(dy, crate::motion::now());
        let path = p.path.clone();
        self.unhover();
        if dy != 0.0 {
            if self.table_on() {
                self.table_drag(dy, cx);
            } else {
                self.scroll_column_px(&path, -dy, ScrollBy::Drag, cx);
            }
        }
        Some(dx)
    }

    /// The mouse went down anywhere: columns a drag let go stay where they
    /// are.
    pub fn stop_coasting(&mut self, cx: &mut Context<Self>) {
        let now = crate::motion::now();
        let mut stopped = false;
        for slot in self.slots.values_mut().filter(|s| s.coasting()) {
            slot.hold_top(now);
            stopped = true;
        }
        if stopped {
            cx.notify();
        }
    }

    /// The button went up: a press that didn't move was a click. The
    /// columns a drag lets go carry on; how fast it went sideways, px a
    /// second, is for the window to carry the table on by.
    pub fn release(&mut self, cx: &mut Context<Self>) -> Option<f32> {
        let p = self.press.take()?;
        if p.dragging {
            // A flip about to start brings everything home itself.
            if crate::flip::running(cx) {
                return None;
            }
            let now = crate::motion::now();
            let (across, down) = (p.speed.0.speed(now), -p.speed.1.speed(now));
            // In time it is the ruler that was dragged: it stays put.
            if !self.table_on()
                && let Some(dy) = crate::motion::coast_distance(down)
            {
                self.scroll_column_px(&p.path, dy, ScrollBy::LetGo(down), cx);
            }
            return Some(across);
        }
        self.click(&p, cx);
        None
    }

    /// A click on a column.
    fn click(&mut self, p: &Press, cx: &mut Context<Self>) {
        // Side by side a double click on a stack's card opens it into the
        // stacks under it, across the table; one holding a single commit
        // shows all it has already.
        if self.table_on() && !p.ctrl && self.layout(Axis::Table).is_some() {
            if p.clicks >= 2
                && let Some(stack) = self.stack_here(&p.path, f32::from(p.start.y))
            {
                self.stack_double(Axis::Table, &p.path, stack.level, stack.start, cx);
            }
            return;
        }
        if let Some(row) = p.row {
            // In time a row can't open across the table, whose rows no
            // longer line up: the commit opens alone, as with Ctrl.
            let opens = if p.ctrl || self.table_on() {
                Opens::Commit
            } else {
                Opens::Row
            };
            self.toggle_open(&p.path, row, opens, cx);
        }
    }

    /// The button went up where the window doesn't see it: the press is
    /// over, a click or not.
    pub fn forget_press(&mut self) {
        self.press = None;
    }

    /// Whether the table is being dragged.
    pub fn dragging(&self) -> bool {
        self.press.as_ref().is_some_and(|p| p.dragging)
    }

    /// Where `path`'s rows sit with its top row at `top`, its open rows
    /// as tall as they are at `now`.
    fn geometry(
        &self,
        path: &Path,
        g: &RepoGraph,
        dirty: bool,
        top: f32,
        now: Instant,
    ) -> Geometry {
        let tall = self
            .tall_cells(path, g, dirty, now)
            .into_iter()
            .map(|t| (t.pos, t.height))
            .collect();
        Geometry::new(g, dirty, top).with_tall(tall)
    }

    /// Every column back to its newest commits, gliding: a double click
    /// on the health bar.
    pub fn columns_home(&mut self, cx: &mut Context<Self>) {
        if self.table_on() {
            self.table_home(cx);
            return;
        }
        self.table_top = 0.0;
        let now = crate::motion::now();
        for slot in self.slots.values_mut() {
            slot.glide_top_to(0.0, crate::motion::Step::Notch, now);
        }
        self.unhover();
        cx.notify();
    }

    /// Reads the line stats of the rows in view that haven't been read.
    pub(super) fn want_stats(&mut self, path: &Path, rows: &[usize], cx: &mut Context<Self>) {
        // No clone to ask git; GitHub's line counts aren't read.
        if crate::github::remote_slug(path).is_some() {
            return;
        }
        let Some(g) = self.slots.get(path).and_then(|s| s.graph.as_ref()) else {
            return;
        };
        let ids: Vec<String> = rows
            .iter()
            .filter_map(|&r| g.commits.get(r))
            .map(|c| c.id.clone())
            .filter(|id| !self.stats.contains_key(id) && !self.stats_pending.contains(id))
            .take(STATS_BATCH)
            .collect();
        if ids.is_empty() {
            return;
        }
        self.stats_pending.extend(ids.iter().cloned());
        let repo = path.to_path_buf();
        let asked = ids.clone();
        let task = cx.background_spawn(async move { history::stats(&repo, &asked) });
        let retry = cx.background_executor().clone();
        cx.spawn(async move |this, cx| {
            let found = match task.await {
                Ok(found) => found,
                Err(_) => {
                    // Git failed as a whole (timed out, busy): ask again a
                    // little later instead of keeping no change for good.
                    retry.timer(STATS_RETRY).await;
                    // Drawn again, the column asks for them again.
                    this.update(cx, |this, cx| {
                        for id in &ids {
                            this.stats_pending.remove(id);
                        }
                        cx.notify();
                    })
                    .ok();
                    return;
                }
            };
            Self::land(this, cx, move |this, cx| {
                for id in ids {
                    this.stats_pending.remove(&id);
                    // A commit git couldn't show counts as no change, so it
                    // isn't asked for again on every frame.
                    let stat = found.get(&id).copied().unwrap_or_default();
                    this.keep_stat(id, stat);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The rows of `path`'s column that are lit, by position from its top,
    /// and how strongly: its own under the mouse, and, `together` with the
    /// other columns, the ones level with those in them.
    fn lit_rows(&self, path: &Path, together: bool, now: Instant) -> Vec<(f32, f32)> {
        self.grown
            .iter()
            .filter(|d| d.row && (together || d.repo == path))
            .filter_map(|d| {
                let g = self.slots.get(&d.repo)?.graph.as_deref()?;
                let geo = Geometry::new(g, d.dirty, 0.0);
                let pos = match d.dot {
                    Dot::Commit(row) => geo.pos(row),
                    Dot::Wip => geo.wip_pos,
                };
                Some((pos, d.size.shown(now, motion::STRENGTH_EPS).0))
            })
            .collect()
    }

    /// One repo's column, for the scene to put together: what its header
    /// says, and its tree under it, drawn by `tree`; with none, no body is
    /// built, only what is told from one.
    pub fn column(
        this: &Entity<Timelines>,
        index: usize,
        status: &RepoStatus,
        p: &Palette,
        tree: Option<TreeBy>,
        window: &Window,
        cx: &App,
    ) -> Column {
        let t = this.read(cx);
        let together = t.state.read(cx).config.scroll_together;
        let path = status.path.clone();
        let slot = t.slots.get(&path);
        let graph = slot.and_then(|s| s.graph.clone());
        let error = slot.and_then(|s| s.error.clone());
        let now = crate::motion::now();
        let (top, gliding) = t.column_top(&path, now);
        let dirty = status.dirty;
        let grow = t.grow(&path, dirty, now);
        let (health, health_moving) = t.health_shown(&path, now);
        // Wholly the health: no commits under it.
        let only_health = health >= 1.0 && !health_moving;
        // Laid out in time, or on the way: where each commit's row goes
        // on the table's ruler, and its marks' lines across the column.
        let (time_e, turning) = t.table_shown(now);
        let (scale, ruling) = t.scale_on(Axis::Table, now);
        let len = t.length(Axis::Table);
        let moving = gliding
            || t.focus_moving(now)
            || t.maxed_moving(now)
            || grow.going()
            || t.open_moving(now)
            || health_moving
            || turning
            || (time_e > 0.0 && ruling);
        // Side by side a stack's top line heads its row, its card under.
        let slotted = scale.slotted();
        let lift = (scale.slot / 2.0 - ROW / 2.0 - (STACK_SLOT - STACK_CARD) / 2.0) * slotted;
        let times = graph.as_ref().filter(|_| time_e > 0.0).map(|g| Times {
            tops: Arc::new(gitstat_core::chrono::column_ys(&g.commits, |time| {
                chrono::table_y(&scale, len, time) - ROW / 2.0 - lift
            })),
            e: time_e,
        });
        let tall_px = f32::from(window.viewport_size().height);
        let guides: Arc<Vec<(f32, f32)>> = if time_e > 0.0 {
            t.table_guides(&scale, len, tall_px)
        } else {
            Arc::new(Vec::new())
        };
        let copied = t
            .copied
            .as_ref()
            .filter(|(p, _)| *p == path)
            .map(|&(_, row)| row);
        let colors = Colors::new(p);
        let tall: Vec<Tall> = graph
            .as_ref()
            .map(|g| t.tall_cells(&path, g, dirty, now))
            .unwrap_or_default();
        let geo = graph
            .as_ref()
            .map(|g| {
                Geometry::new(g, dirty, top)
                    .with_tall(tall.iter().map(|t| (t.pos, t.height)).collect())
                    .with_times(times.clone())
            })
            .unwrap_or_default();
        // The lines between the rows, and the fades, are at their places as
        // the tree glides to its own.
        let placed = geo.clone();
        let geo = geo.with_slid(t.column_slid(&path, now) * ROW);
        // Rows whose card shows: the mouse brings up no card over them.
        let mut quiet: Vec<usize> = tall
            .iter()
            .filter(|t| t.card.is_some())
            .map(|t| t.pos)
            .collect();

        let header = t.header(this, index, status, p, &colors, cx);

        let health_view = (health > 0.0).then(|| {
            let state = t.state.read(cx);
            let prs = state.prs.get(&path).cloned().unwrap_or_default();
            let scroll = t
                .health_scrolls
                .borrow_mut()
                .entry(path.clone())
                .or_insert_with(|| Rolling::new(gpui::Axis::Vertical))
                .clone();
            scroll.step(window);
            let clashes = state.fleet.flight.clashing(&path);
            super::health::view(
                index,
                status,
                graph.as_deref(),
                (&prs, &clashes),
                p,
                &colors,
                scroll,
            )
            .opacity(health)
        });
        // The rows' text, for the rows that fit the window; the body clips
        // the rest. An open row's cell shows its card under its first line.
        // In time rows close together run into one another: each covers
        // the older ones under it, and an open cell covers them all.
        let in_view = geo.rows_in(px(tall_px));
        let ground = (time_e > 0.0).then_some(p.surface);
        // Side by side, each row of the table is a stack in each column:
        // the commit on its top shows (the newest, or the one Ctrl+wheel
        // flipped to) with how many it holds, and the rest lie under it.
        let stacks = match (&graph, &scale.slots) {
            (Some(g), Some(slots)) if time_e > 0.0 => Some(t.stack_faces(&path, g, slots)),
            _ => None,
        };
        let faces: Option<Arc<Vec<usize>>> = stacks
            .as_ref()
            .map(|st| Arc::new(st.iter().map(|f| f.row).collect()));
        // A stack's card shows all a hover card would.
        if let Some(st) = &stacks {
            quiet.extend(st.iter().map(|f| geo.pos(f.row) as usize));
        }
        let rows = Rows {
            geo: &geo,
            tall: &tall,
            stacks: stacks.as_deref(),
            ground,
            slotted,
        };
        let draw = |g| Draw {
            g,
            path: &path,
            colors: &colors,
            p,
        };
        // Where each row in view ends, for the lines between them.
        let bottoms = match &graph {
            Some(g) if together => row_bottoms(&placed, g, &in_view, top, tall_px),
            _ => Vec::new(),
        };
        let mut column = Column {
            checkout: header.checkout.into(),
            status: header.label.into(),
            title: header.title,
            glance: header.glance,
            body: None,
            // Rows scrolled together line up across the table, so they
            // get lines like the columns'.
            lines: (together && health <= 0.0).then_some(bottoms),
            time: time_e,
        };
        let Some(tree) = tree else {
            return column;
        };
        let texts = match graph.as_deref() {
            Some(g) => t.column_texts(this, draw(g), &rows, in_view.clone(), now),
            None => Vec::new(),
        };

        // The commit opened whole, over the column's cards beside its
        // tree, from top to foot.
        let maxed = graph.as_deref().and_then(|g| {
            let view = t.maxed_view(this, draw(g))?;
            Some(
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left(px(geo.text_left() - 4.0))
                    .right(px(4.0))
                    .child(view),
            )
        });
        let loaded = graph.is_some();
        // How far down the column's last row ends, and whether it is the
        // oldest commit: for the fades at its ends.
        let span = graph.as_ref().map(|g| {
            let last = geo.pos(g.commits.len().saturating_sub(1));
            (placed.row_top(last) + placed.height(last as usize), g.end)
        });
        // Where its first row starts: above the body's top, scrolled.
        let first_top = placed.row_top(0.0);
        // In time each row lies on a ground of its own, over any band.
        let lit = match time_e > 0.0 {
            true => Vec::new(),
            false => t.lit_rows(&path, together, now),
        };
        let painter = ColumnPaint {
            lit,
            lit_color: p.hover.opacity(ROW_LIT),
            graph,
            moving,
            tree,
            guides,
            time_e,
            colors,
            geo,
            grow,
            copied,
            entity: this.clone(),
            path: path.clone(),
            quiet,
            dirty,
        }
        .into_canvas(this.clone(), faces);
        let ends = column_ends(span, first_top, p.surface);

        let body = if only_health {
            column_health_body(index, this.clone(), path.clone(), health_view)
        } else {
            let wheel = column_wheel(this.clone(), path.clone());
            div()
                .id(("column-body", index))
                .relative()
                .size_full()
                .overflow_hidden()
                .on_scroll_wheel(wheel)
                .child(painter)
                .children(texts)
                .child(ends)
                .children(maxed)
                .when(!loaded, |b| b.child(reading(error.is_some(), p)))
                .children(health_view)
        };

        column.body = Some(body.into_any_element());
        column
    }

    /// The rows' text for the rows of `g` in `in_view`, newest on top, a
    /// stack's top over all of them, then the open rows' cells. `stacks`,
    /// laid out side by side: the stacks' faces.
    fn column_texts(
        &self,
        this: &Entity<Timelines>,
        d: Draw,
        rows: &Rows,
        in_view: std::ops::Range<usize>,
        now: Instant,
    ) -> Vec<AnyElement> {
        let (g, colors) = (d.g, d.colors);
        let Rows {
            geo,
            tall,
            stacks,
            ground,
            slotted,
        } = *rows;
        let left = geo.text_left();
        let mut texts = Vec::new();
        let mut cells = Vec::new();
        let mut tops = Vec::new();
        let first = in_view.start.saturating_sub(1);
        for row in first..in_view.end.min(g.commits.len()) {
            let pos = geo.pos(row);
            let cell = tall
                .iter()
                .find(|c| c.pos == pos as usize)
                .filter(|c| c.card.is_some());
            if let Some(cell) = cell {
                cells.push(self.open_cell(this, d, rows, row, cell, now));
                continue;
            }
            if let Some(f) = stacks.and_then(|st| st.iter().find(|f| f.row == row)) {
                tops.push(self.stack_cell(d, rows, f));
                continue;
            }
            // Side by side, the rest of a stack lies under its card.
            if stacks.is_some() && slotted >= 1.0 {
                continue;
            }
            let parts = self.row_parts(d, row, 1.0, None);
            texts.push(
                row_box(geo.y(pos), left, ground)
                    .children(parts)
                    .into_any_element(),
            );
        }
        // The newest on top; a stack's top over all of them.
        texts.reverse();
        tops.reverse();
        texts.extend(tops);
        if geo.dirty {
            texts.push(
                row_box(geo.y(geo.wip_pos), left, ground)
                    .text_color(colors.unpushed)
                    .child("Uncommitted changes")
                    .into_any_element(),
            );
        }
        texts.extend(cells);
        texts
    }

    /// A row's text beside its dot: hash, refs, subject, stats, age. The
    /// subject shows at `subject` alpha, as an open cell's card takes its
    /// place; with `copy`, a click on the hash copies it.
    fn row_parts(
        &self,
        d: Draw,
        row: usize,
        subject: f32,
        copy: Option<&Entity<Timelines>>,
    ) -> Vec<AnyElement> {
        let Draw { g, colors, p, .. } = d;
        let c = &g.commits[row];
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs() as i64);
        let head = g.ctx.refs.is_head(&c.id);
        let pills = g
            .ctx
            .refs
            .at(&c.id)
            .iter()
            .map(|r| match r {
                Ref::Tag(t) => (format!("◆ {t}"), colors.node(g, row)),
                Ref::Local(n) => (n.clone(), colors.node(g, row)),
                Ref::Remote(n) => (n.clone(), p.muted),
            })
            .chain(g.stashes_at(row).map(|s| (s.name.clone(), colors.stash)))
            .chain(
                g.bands_at(row)
                    .map(|b| (format!("⌂ {}", b.name), colors.node(g, row))),
            )
            .map(|(text, color)| pill(text, color));
        let stat = self.stats.get(&c.id);
        let hash = div()
            .flex_none()
            .font_family("Consolas")
            .text_color(colors.node(g, row))
            .when(head, |d| d.font_weight(gpui::FontWeight::BOLD))
            .child(c.short().to_string());
        let hash = match copy {
            Some(this) => {
                let (this, path) = (this.clone(), d.path.to_path_buf());
                let id = c.id.clone();
                hash.id(ElementId::Name(format!("hash-{id}").into()))
                    .cursor_pointer()
                    .hover(|d| d.underline())
                    // The row under it doesn't close on a click here.
                    .occlude()
                    .on_click(move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(id.clone()));
                        this.update(cx, |t, cx| t.flash_copied(&path, row, cx));
                    })
                    .into_any_element()
            }
            None => hash.into_any_element(),
        };
        let mut out = vec![hash];
        out.extend(pills);
        out.push(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_color(p.text)
                .opacity(subject)
                .child(c.subject.clone())
                .into_any_element(),
        );
        if let Some(s) = stat.filter(|s| s.files > 0) {
            out.push(
                div()
                    .flex_none()
                    .flex()
                    .gap_1()
                    .child(
                        div()
                            .text_color(colors.added)
                            .child(format!("+{}", s.added)),
                    )
                    .child(
                        div()
                            .text_color(colors.removed)
                            .child(format!("−{}", s.removed)),
                    )
                    .into_any_element(),
            );
        }
        out.push(
            div()
                .flex_none()
                .w(px(30.))
                .text_right()
                .text_color(p.muted)
                .child(history::ago(now, c.time))
                .into_any_element(),
        );
        out
    }

    /// A stack's card side by side: its top commit's line (with how many
    /// it holds), that commit's card under it at a fixed height (no lines
    /// of other commits), and plates under it for the commits under its
    /// top. Ctrl+wheel flips it; a click opens it.
    fn stack_cell(&self, d: Draw, rows: &Rows, f: &chrono::Face) -> AnyElement {
        let Draw { g, colors, p, .. } = d;
        let Rows {
            geo,
            ground,
            slotted,
            ..
        } = *rows;
        let top = geo.y(geo.pos(f.row)) - ROW / 2.0;
        let h = ROW + (STACK_CARD - ROW) * slotted;
        let left = geo.text_left();
        let mut parts = self.row_parts(d, f.row, 1.0, None);
        if f.count > 1 {
            let more = if f.whole { "" } else { "+" };
            parts.insert(1, pill(format!("{}{more} commits", f.count), p.muted));
        }
        let lines = self
            .commit_card(d, f.row, CardText::Short(1))
            .unwrap_or_default();
        let glow = self.focus_glow(&g.commits[f.row].id, crate::motion::now());
        div()
            .absolute()
            .top(px(top))
            .left(px(left))
            .right(px(8.))
            .h(px(h))
            .when(glow > 0.0, |d| {
                d.child(
                    div()
                        .absolute()
                        .top(px(-2.0))
                        .bottom(px(-2.0))
                        .left(px(-6.0))
                        .right(px(-10.0))
                        .rounded_md()
                        .border_2()
                        .border_color(colors.node(g, f.row).opacity(glow)),
                )
            })
            .when_some(ground, |d, ground| {
                d.child(
                    div()
                        .absolute()
                        .top(px(1.0))
                        .bottom_0()
                        .left(px(-4.0))
                        .right(px(-8.0))
                        .bg(ground),
                )
            })
            .when(f.count > 1, |d| d.children(plates(p.border, h)))
            .child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .right_0()
                    .h(px(ROW))
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_xs()
                    .children(parts),
            )
            .child(
                div()
                    .absolute()
                    .top(px(ROW))
                    .left_0()
                    .right_0()
                    .bottom_0()
                    .overflow_hidden()
                    .opacity(slotted)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .text_xs()
                            .text_color(p.text)
                            .children(lines),
                    ),
            )
            .into_any_element()
    }

    /// An open row's cell: the row's first line, its subject giving way to
    /// the commit's card under it, all its card would say. Clipped to the
    /// row's height now; Ctrl+wheel scrolls the card when it is taller.
    fn open_cell(
        &self,
        this: &Entity<Timelines>,
        d: Draw,
        rows: &Rows,
        row: usize,
        tall: &Tall,
        now: Instant,
    ) -> AnyElement {
        let Draw { g, colors, p, .. } = d;
        let (geo, ground) = (rows.geo, rows.ground);
        let Some((id, cell)) = tall.card else {
            return div().into_any_element();
        };
        let Some(o) = self.open_row(id) else {
            return div().into_any_element();
        };
        let (top, h, left) = (geo.row_top(geo.pos(row)), tall.height, geo.text_left());
        let web = g.info.web.as_deref();
        let alpha = o.cells[cell].alpha(now);
        let (max, scroll) = self.cell_scroll(id, cell, now);
        let mut lines = self.commit_card(d, row, CardText::Cell).unwrap_or_default();
        if let Some(web) = web {
            let url = format!("{web}/commit/{}", g.commits[row].id);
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
                            .id(ElementId::Name(format!("open-web-{id}-{cell}").into()))
                            .text_color(colors.trunk)
                            .cursor_pointer()
                            .hover(|d| d.underline())
                            .occlude()
                            .on_click(move |_, _, cx| cx.open_url(&url))
                            .child(words),
                    )
                    .into_any_element(),
            );
        }
        let (measure, scroller) = (this.clone(), this.clone());
        let card = div()
            .absolute()
            .top(px(-scroll))
            .left_0()
            .right_0()
            .flex()
            .flex_col()
            .gap_1()
            .pb(px(CELL_PAD))
            .text_xs()
            .text_color(p.text)
            .children(lines)
            // Its whole height, for the row to open to.
            .child(
                canvas(
                    move |b, _, cx| {
                        let whole = ROW + f32::from(b.size.height);
                        measure.update(cx, |t, cx| t.measured(id, cell, whole, cx));
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            );
        // Fades where the card runs on past the cell, above or below.
        let surface = p.surface;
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
        div()
            .id(ElementId::Name(format!("open-cell-{id}-{cell}").into()))
            .absolute()
            .top(px(top))
            .left(px(left))
            .right(px(8.))
            .h(px(h))
            .overflow_hidden()
            // In time it opens over the rows under it.
            .when_some(ground, |d, ground| d.bg(ground))
            .on_scroll_wheel(move |e: &ScrollWheelEvent, _, cx| {
                if !e.modifiers.control {
                    return;
                }
                let dy = -f32::from(e.delta.pixel_delta(px(ROW)).y);
                if scroller.update(cx, |t, cx| t.scroll_cell(id, cell, dy, cx)) {
                    cx.stop_propagation();
                }
            })
            .child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .right_0()
                    .h(px(ROW))
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_xs()
                    .children(self.row_parts(d, row, 1.0 - alpha, Some(this))),
            )
            .child(
                div()
                    .absolute()
                    .top(px(ROW))
                    .left_0()
                    .right_0()
                    .bottom_0()
                    .overflow_hidden()
                    .opacity(alpha)
                    .child(card)
                    .child(ends),
            )
            .into_any_element()
    }
}

/// How a scroll moves a column.
#[derive(Clone, Copy)]
enum ScrollBy {
    /// It glides there, on from the speed it has.
    Wheel(crate::motion::Step),
    /// It is there at once, as under a dragging mouse.
    Drag,
    /// It carries on there from the speed a drag let it go at: rows a
    /// second, or px for a scroll in px.
    LetGo(f32),
}

/// Px a press may move and still be a click.
const DRAG_SLOP: f32 = 4.0;

/// A press on a column, until the button goes up.
pub(super) struct Press {
    path: PathBuf,
    row: Option<usize>,
    ctrl: bool,
    /// Which click of a run it is: a double click opens a stack.
    clicks: usize,
    start: Point<Pixels>,
    last: Point<Pixels>,
    dragging: bool,
    /// How fast it goes, across and down.
    speed: (crate::motion::DragSpeed, crate::motion::DragSpeed),
}

/// Px under an open cell's card.
const CELL_PAD: f32 = 6.0;

/// Where `at` sits in a column: its position.
pub(super) fn pos_of(g: &RepoGraph, dirty: bool, at: &At) -> Option<usize> {
    let geo = Geometry::new(g, dirty, 0.0);
    match at {
        At::Wip => dirty.then_some(geo.wip_pos as usize),
        At::Commit(id) => {
            let row = g.commits.iter().position(|c| &c.id == id)?;
            Some(geo.pos(row) as usize)
        }
    }
}

/// What sits at position `pos` in a column, if anything.
pub(super) fn at_pos(g: &RepoGraph, dirty: bool, pos: usize) -> Option<At> {
    let geo = Geometry::new(g, dirty, 0.0);
    if dirty && pos == geo.wip_pos as usize {
        return Some(At::Wip);
    }
    let row = if dirty && geo.head.is_none_or(|h| pos > h) {
        pos.checked_sub(1)?
    } else {
        pos
    };
    g.commits.get(row).map(|c| At::Commit(c.id.clone()))
}

/// A row's text box, centred on `y` in the body, right of the graph. On
/// `ground` it covers what is under it, all but its top px, where the
/// line over it runs.
/// How a column's rows are laid out, for their words: where each goes,
/// how tall the open ones are, and the stacks side by side.
#[derive(Clone, Copy)]
struct Rows<'a> {
    geo: &'a Geometry,
    tall: &'a [Tall],
    /// Side by side: the stacks' faces.
    stacks: Option<&'a [chrono::Face]>,
    /// What the words lie on in time, where they cover the rows under them.
    ground: Option<Hsla>,
    /// How far side by side, 0 to 1.
    slotted: f32,
}

fn row_box(y: f32, left: f32, ground: Option<Hsla>) -> gpui::Div {
    div()
        .absolute()
        .top(px(y - ROW / 2.0))
        .left(px(left))
        .right(px(8.))
        .h(px(ROW))
        .flex()
        .items_center()
        .gap_2()
        .text_xs()
        .when_some(ground, |d, ground| {
            d.child(
                div()
                    .absolute()
                    .top(px(1.0))
                    .bottom_0()
                    .left(px(-4.0))
                    .right(px(-8.0))
                    .bg(ground),
            )
        })
}

/// The plates under a stack's top `at` px tall: the commits under it.
fn plates(color: Hsla, at: f32) -> [gpui::Div; 2] {
    [(2.0, 1.0, 0.7), (5.0, 3.0, 0.45)].map(|(down, inset, alpha)| {
        div()
            .absolute()
            .top(px(at - 1.0 + down))
            .h(px(2.0))
            .left(px(-4.0 + inset))
            .right(px(-8.0 + inset))
            .bg(color.opacity(alpha))
    })
}

/// A branch, tag or stash name beside a hash.
fn pill(text: String, color: Hsla) -> AnyElement {
    div()
        .flex_none()
        .max_w(px(110.))
        .truncate()
        .px_1()
        .rounded_sm()
        .border_1()
        .border_color(color.opacity(0.6))
        .text_color(color)
        .child(text)
        .into_any_element()
}

/// What a column's header is made of. The scene paints its icon, name,
/// checkout and status where `scene::window::head` puts them; these are
/// the rest.
struct Head {
    checkout: String,
    label: String,
    /// Over the name and the line under it: a click opens the repo, a
    /// right click its menu, and resting there says how it stands.
    title: AnyElement,
    /// The repo at a glance: its branches by fate (merged, in review,
    /// hanging), worktrees and last merge. Folded, one row of coloured
    /// counts; open, a bar, a legend and the names behind the counts. A
    /// click on the counts folds or opens the details.
    glance: Option<AnyElement>,
}

impl Timelines {
    /// A column's header: its title, checkout and status, and its glance.
    fn header(
        &self,
        this: &Entity<Timelines>,
        index: usize,
        status: &RepoStatus,
        p: &Palette,
        colors: &Colors,
        cx: &App,
    ) -> Head {
        let path = &status.path;
        let slot = self.slots.get(path);
        let g = slot.and_then(|s| s.graph.as_deref());
        let error = slot.and_then(|s| s.error.as_deref());
        let open = self.header_open(path);
        let timelines = this.clone();
        let checkout = match g.map(|g| &g.info.checkout) {
            Some(Checkout::Branch(b)) => b.clone(),
            Some(Checkout::Unborn(b)) => format!("{b} (no commits)"),
            Some(Checkout::Detached(h)) => format!("detached at {h}"),
            None => String::new(),
        };
        let label = match error {
            Some(_) if status.error.is_none() => "history unreadable".to_string(),
            _ => self.standing(status, cx),
        };
        let repo = path.to_path_buf();
        let mut tip_lines = vec![
            (status.name.clone(), p.text),
            (label.clone(), crate::view::status_color(status, p)),
        ];
        tip_lines.extend(self.main_failing(status, cx).map(|words| (words, p.red)));
        tip_lines.extend(crate::view::status_details(status, p));
        let title = div()
            .id(("column-title", index))
            .size_full()
            .tooltip(crate::view::tip(tip_lines, p))
            .cursor_pointer()
            .child(motion::lit(p.wash(0.0), true))
            .on_click(move |_, _, cx| crate::view::open_repo(&repo, cx))
            .on_mouse_down(gpui::MouseButton::Right, {
                let status = status.clone();
                move |_, window, cx| {
                    cx.stop_propagation();
                    crate::repo_menu::show(&status, window, cx);
                }
            })
            .into_any_element();
        let glance = g.map(|g| {
            let glance = Glance::new(g);
            let toggle_path = path.to_path_buf();
            let summary = glance
                .summary_row(index, open, p, colors)
                .cursor_pointer()
                .rounded_sm()
                .on_click(move |_, _, cx| {
                    timelines.update(cx, |t, cx| t.toggle_header(&toggle_path, cx));
                });
            // Open, the column shows the repo's health in place of its commits.
            summary.into_any_element()
        });
        Head {
            checkout,
            label,
            title,
            glance,
        }
    }
}

/// A column's tree at rest, for the flip: exactly as the big window
/// draws it at its newest commits with nothing hovered. `bounds` are the
/// column's body, logical px.
pub(super) fn paint_column_tree(
    bounds: Bounds<Pixels>,
    g: &RepoGraph,
    dirty: bool,
    colors: &Colors,
    window: &mut Window,
) {
    let geo = Geometry::new(g, dirty, 0.0);
    window.with_content_mask(Some(ContentMask { bounds }), |window| {
        paint_column(bounds, g, &geo, Grow::default(), None, colors, window);
    });
}

/// Where the rows' thin lines cross a column's body `height` logical px
/// tall, given each row's bottom down from the body's top (`ys`, logical
/// px): device px down from the body's top, each a crisp px there.
pub fn row_lines(ys: &[f32], height: f32, s: f32) -> Vec<i32> {
    ys.iter()
        .filter(|&&y| y > 0.0 && y < height)
        .map(|&y| (y * s).floor() as i32)
        .collect()
}

/// A column's highest top: its last row.
pub(super) fn last_top(g: &RepoGraph) -> f32 {
    (g.commits.len() as f32 - 1.0).max(0.0)
}

/// Where a column whose top was `top` in `old` goes in this reload of it:
/// still the newest row if it was there, else the same commit, so new
/// commits don't slide what was being looked at.
pub(super) fn carry_top(g: &RepoGraph, old: &RepoGraph, top: f32) -> f32 {
    if top < 1e-3 || old.commits.is_empty() {
        return 0.0;
    }
    let row = (top.round() as usize).min(old.commits.len() - 1);
    let id = &old.commits[row].id;
    let at = match g.commits.iter().position(|c| &c.id == id) {
        Some(n) => n as f32 + top - row as f32,
        None => top,
    };
    at.clamp(0.0, last_top(g))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn geo(top: f32, tall: Vec<(usize, f32)>) -> Geometry {
        Geometry {
            top,
            ..Geometry::default()
        }
        .with_tall(tall)
    }

    #[test]
    fn a_bend_across_a_tall_gap_comes_last() {
        // Plain rows: all the way.
        assert_eq!(bend_start(1.0, (10.0, 0.0), (30.0, ROW)), (10.0, 0.0));
        // The uncommitted changes' dot in between: a plain row's height.
        let lower = (30.0, 2.0 * ROW);
        assert_eq!(bend_start(1.0, (10.0, 0.0), lower), (10.0, ROW));
    }

    #[test]
    fn open_rows_push_the_rows_under_them_down() {
        let g = geo(0.0, vec![(2, 100.0), (5, 50.0)]);
        assert_eq!(g.start(2.0), 2.0 * ROW);
        assert_eq!(g.start(3.0), 2.0 * ROW + 100.0);
        assert_eq!(g.start(2.5), 2.0 * ROW + 50.0);
        assert_eq!(g.start(6.0), 4.0 * ROW + 150.0);
        assert_eq!(g.y(3.0), 2.0 * ROW + 100.0 + ROW / 2.0);
    }

    #[test]
    fn pos_at_undoes_start() {
        let g = geo(0.0, vec![(2, 100.0), (5, 50.0)]);
        for pos in [0.0, 1.5, 2.0, 2.25, 3.0, 4.9, 5.0, 5.5, 6.0, 9.75] {
            assert!((g.pos_at(g.start(pos)) - pos).abs() < 1e-4, "{pos}");
        }
    }

    #[test]
    fn rows_scrolled_past_an_open_row_stay_put() {
        let g = geo(4.0, vec![(2, 100.0)]);
        assert_eq!(g.row_top(4.0), 0.0);
        assert_eq!(g.row_top(5.0), ROW);
        assert_eq!(g.row_top(2.0), -(ROW + 100.0));
    }

    #[test]
    fn row_lines_skip_the_edges() {
        assert_eq!(
            row_lines(&[0.0, 24.0, 124.0, 500.0], 300.0, 1.25),
            vec![30, 155]
        );
    }
}
