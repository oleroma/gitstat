//! Big mode: each repo a column of the table, headed by its checkout and
//! stats, its history running down as a vertical tree with each commit's
//! hash, subject and line stats beside its dot.
//!
//! A column shares its repo's slot with the strip, so the same graph, but
//! scrolls on its own: wheeling the panel's strips leaves the table where
//! it was. The column's top rests on the newest row rather than on HEAD, so
//! commits not yet pulled stay in sight above it.

use super::open::{At, Tall};
use super::{Axis, Colors, Dot, Grow, STEP, Timelines, chrono, ink, table_ruler};
use crate::git::RepoStatus;
use crate::graph::{self, Class, Seg};
use crate::history::{self, Ref};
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
pub(super) const STROKE: f32 = 1.75;
/// How wide the band under another worktree's line is.
pub(super) const BAND: f32 = 10.0;
/// Px from the column's left edge to lane 0.
pub(super) const PAD: f32 = 14.0;
/// Commits whose stats one git call reads.
const STATS_BATCH: usize = 64;
/// How long after a failed batch its line stats are asked for again.
const STATS_RETRY: Duration = Duration::from_secs(10);

/// A repo's column in pieces, for the scene: the words its header shows
/// beside the name, and its elements.
pub struct Column {
    pub checkout: gpui::SharedString,
    pub status: gpui::SharedString,
    /// Over the header's name and the line under it, for the mouse.
    pub title: AnyElement,
    /// The repo at a glance, under them; none until its history is read.
    pub glance: Option<AnyElement>,
    /// The tree with its rows' words.
    pub body: AnyElement,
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

    /// Scrolls a column `rows` rows down (negative: up), loading more
    /// history near the end. With `together`, every column moves to the
    /// same row, as far as it has rows.
    /// `glide`, it glides there; else it is there at once, as under a
    /// dragging mouse.
    fn scroll_column(
        &mut self,
        path: &Path,
        rows: f32,
        together: bool,
        glide: bool,
        cx: &mut Context<Self>,
    ) {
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
        let now = Instant::now();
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
            if glide {
                slot.glide_top_to(top, now);
            } else {
                slot.top = top;
                slot.top_glide = None;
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
    fn scroll_column_px(
        &mut self,
        path: &Path,
        dy: f32,
        together: bool,
        glide: bool,
        cx: &mut Context<Self>,
    ) {
        let Some((g, top)) = self
            .slots
            .get(path)
            .and_then(|s| Some((s.graph.clone()?, s.top)))
        else {
            return;
        };
        let dirty = self.dirty_of(path, cx);
        let geo = self.geometry(path, &g, dirty, top, Instant::now());
        let rows = geo.pos_at(geo.start(top) + dy) - top;
        self.scroll_column(path, rows, together, glide, cx);
    }

    /// A press on `path`'s column, on commit `row` if any: it opens the
    /// row when let go where it was, or grabs the table when it moves.
    fn press(
        &mut self,
        path: &Path,
        row: Option<usize>,
        (ctrl, clicks): (bool, usize),
        at: Point<Pixels>,
    ) {
        self.press = Some(Press {
            path: path.to_path_buf(),
            row,
            ctrl,
            clicks,
            start: at,
            last: at,
            dragging: false,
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
        }
        let (dx, dy) = (f32::from(at.x - p.last.x), f32::from(at.y - p.last.y));
        p.last = at;
        let path = p.path.clone();
        self.unhover();
        if dy != 0.0 {
            if self.table_on() {
                self.table_drag(dy, cx);
            } else {
                let together = self.state.read(cx).config.scroll_together;
                self.scroll_column_px(&path, -dy, together, false, cx);
            }
        }
        Some(dx)
    }

    /// The button went up: a press that didn't move was a click.
    pub fn release(&mut self, cx: &mut Context<Self>) {
        let Some(p) = self.press.take() else { return };
        if p.dragging {
            return;
        }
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
            let together = self.state.read(cx).config.scroll_together;
            // In time a row can't open across the table, whose rows no
            // longer line up: the commit opens alone, as with Ctrl.
            let ctrl = p.ctrl || self.table_on();
            self.toggle_open(&p.path, row, ctrl, together, cx);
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
        let now = Instant::now();
        for slot in self.slots.values_mut() {
            slot.glide_top_to(0.0, now);
        }
        self.unhover();
        cx.notify();
    }

    /// Reads the line stats of the rows in view that haven't been read.
    fn want_stats(&mut self, path: &Path, rows: &[usize], cx: &mut Context<Self>) {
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
            this.update(cx, |this, cx| {
                for id in ids {
                    this.stats_pending.remove(&id);
                    // A commit git couldn't show counts as no change, so it
                    // isn't asked for again on every frame.
                    let stat = found.get(&id).copied().unwrap_or_default();
                    this.keep_stat(id, stat);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// One repo's column, for the scene to put together: what its header
    /// says, and its tree under it. Without `tree` the body draws its
    /// rows' lines and words alone, for the flip, which draws the tree.
    #[allow(clippy::too_many_arguments)]
    pub fn column(
        this: &Entity<Timelines>,
        index: usize,
        status: &RepoStatus,
        p: &Palette,
        dark: bool,
        tree: bool,
        window: &Window,
        cx: &App,
    ) -> Column {
        let t = this.read(cx);
        let together = t.state.read(cx).config.scroll_together;
        let path = status.path.clone();
        let slot = t.slots.get(&path);
        let graph = slot.and_then(|s| s.graph.clone());
        let error = slot.and_then(|s| s.error.clone());
        let now = Instant::now();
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
        let colors = Colors::new(dark, p);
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
        // Rows whose card shows: the mouse brings up no card over them.
        let mut quiet: Vec<usize> = tall
            .iter()
            .filter(|t| t.card.is_some())
            .map(|t| t.pos)
            .collect();

        let header = header(
            index,
            status,
            graph.as_deref(),
            error.as_deref(),
            p,
            &colors,
            &path,
            (t.header_open(&path), this.clone()),
        );

        let health_view = (health > 0.0).then(|| {
            let state = t.state.read(cx);
            let prs = state.prs.get(&path).cloned().unwrap_or_default();
            super::health::view(index, status, graph.as_deref(), &prs, p, &colors).opacity(health)
        });
        // The rows' text, for the rows that fit the window; the body clips
        // the rest. An open row's cell shows its card under its first line.
        // In time rows close together run into one another: each covers
        // the older ones under it, and an open cell covers them all.
        let in_view = geo.rows_in(px(tall_px));
        let web = graph.as_ref().and_then(|g| g.info.web.clone());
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
        let texts = match &graph {
            Some(g) => t.column_texts(
                this,
                g,
                &path,
                &geo,
                in_view.clone(),
                &tall,
                stacks.as_deref(),
                (web.as_deref(), ground, slotted, dirty),
                &colors,
                p,
                now,
            ),
            None => Vec::new(),
        };
        // Where each row in view ends, for the lines between them.
        let bottoms = match &graph {
            Some(g) if together => row_bottoms(&geo, g, &in_view, top, tall_px),
            _ => Vec::new(),
        };

        // The commit opened whole, over the column's cards beside its
        // tree, from top to foot.
        let maxed = graph.as_ref().and_then(|g| {
            let view = t.maxed_view(this, g, &path, &colors, p)?;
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
            (geo.row_top(last) + geo.height(last as usize), g.end)
        });
        // Where its first row starts: above the body's top, scrolled.
        let first_top = geo.row_top(0.0);
        let painter = ColumnPaint {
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

        let shown = (this.clone(), path.clone());
        let body = if only_health {
            column_health_body(index, shown, health_view)
        } else {
            let wheel = column_wheel(this.clone(), path.clone(), together);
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

        Column {
            checkout: header.checkout.into(),
            status: header.label.into(),
            title: header.title,
            glance: header.glance,
            body: body.into_any_element(),
            // Rows scrolled together line up across the table, so they
            // get lines like the columns'.
            lines: (together && health <= 0.0).then_some(bottoms),
            time: time_e,
        }
    }

    /// The rows' text for the rows of `g` in `in_view`, newest on top, a
    /// stack's top over all of them, then the open rows' cells. `stacks`,
    /// laid out side by side: the stacks' faces.
    #[allow(clippy::too_many_arguments)]
    fn column_texts(
        &self,
        this: &Entity<Timelines>,
        g: &RepoGraph,
        path: &Path,
        geo: &Geometry,
        in_view: std::ops::Range<usize>,
        tall: &[Tall],
        stacks: Option<&[chrono::Face]>,
        (web, ground, slotted, dirty): (Option<&str>, Option<Hsla>, f32, bool),
        colors: &Colors,
        p: &Palette,
        now: Instant,
    ) -> Vec<AnyElement> {
        let left = geo.text_left();
        let mut texts = Vec::new();
        let mut cells = Vec::new();
        let mut tops = Vec::new();
        let first = in_view.start.saturating_sub(1);
        for row in first..in_view.end.min(g.commits.len()) {
            let pos = geo.pos(row);
            let card = tall
                .iter()
                .find(|c| c.pos == pos as usize)
                .and_then(|c| c.card.map(|k| (k, c.height)));
            if let Some(((id, cell), h)) = card {
                cells.push(self.open_cell(
                    this,
                    g,
                    row,
                    path,
                    (id, cell),
                    (geo.row_top(pos), h, left),
                    (web, ground),
                    colors,
                    p,
                    now,
                ));
                continue;
            }
            if let Some(f) = stacks.and_then(|st| st.iter().find(|f| f.row == row)) {
                let h = ROW + (STACK_CARD - ROW) * slotted;
                tops.push(self.stack_cell(
                    g,
                    f,
                    path,
                    (geo.y(pos) - ROW / 2.0, h, left),
                    (ground, slotted),
                    colors,
                    p,
                ));
                continue;
            }
            // Side by side, the rest of a stack lies under its card.
            if stacks.is_some() && slotted >= 1.0 {
                continue;
            }
            let parts = self.row_parts(g, row, colors, p, 1.0, None);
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
        if dirty {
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
    /// place; `copy`, a click on the hash copies it.
    fn row_parts(
        &self,
        g: &RepoGraph,
        row: usize,
        colors: &Colors,
        p: &Palette,
        subject: f32,
        copy: Option<(Entity<Timelines>, PathBuf)>,
    ) -> Vec<AnyElement> {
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
            Some((this, path)) => {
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

    /// An open row's cell: the row's first line, its subject giving way to
    /// the commit's card under it, all its card would say. Clipped to the
    /// row's height `h`; Ctrl+wheel scrolls the card when it is taller.
    #[allow(clippy::too_many_arguments)]
    /// A stack's card side by side: its top commit's line (with how many
    /// it holds), that commit's card under it at a fixed height (no lines
    /// of other commits), and plates under it for the commits under its
    /// top. Ctrl+wheel flips it; a click opens it.
    #[allow(clippy::too_many_arguments)]
    fn stack_cell(
        &self,
        g: &RepoGraph,
        f: &chrono::Face,
        path: &Path,
        (top, h, left): (f32, f32, f32),
        (ground, slotted): (Option<Hsla>, f32),
        colors: &Colors,
        p: &Palette,
    ) -> AnyElement {
        let mut parts = self.row_parts(g, f.row, colors, p, 1.0, None);
        if f.count > 1 {
            let more = if f.whole { "" } else { "+" };
            parts.insert(1, pill(format!("{}{more} commits", f.count), p.muted));
        }
        let lines = self.short_card(g, f.row, path, colors, p, 1);
        let glow = self.focus_glow(&g.commits[f.row].id, Instant::now());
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

    #[allow(clippy::too_many_arguments)]
    fn open_cell(
        &self,
        this: &Entity<Timelines>,
        g: &RepoGraph,
        row: usize,
        path: &Path,
        (id, cell): (u64, usize),
        (top, h, left): (f32, f32, f32),
        (web, ground): (Option<&str>, Option<Hsla>),
        colors: &Colors,
        p: &Palette,
        now: Instant,
    ) -> AnyElement {
        let Some(o) = self.open_row(id) else {
            return div().into_any_element();
        };
        let alpha = o.cells[cell].alpha(now);
        let (max, scroll) = self.cell_scroll(id, cell, now);
        let mut lines = self
            .commit_card(g, row, path, colors, p, true)
            .unwrap_or_default();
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
                    .children(self.row_parts(
                        g,
                        row,
                        colors,
                        p,
                        1.0 - alpha,
                        Some((this.clone(), path.to_path_buf())),
                    )),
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

#[allow(clippy::too_many_arguments)]
fn header(
    index: usize,
    status: &RepoStatus,
    g: Option<&RepoGraph>,
    error: Option<&str>,
    p: &Palette,
    colors: &Colors,
    path: &Path,
    (open, timelines): (bool, Entity<Timelines>),
) -> Head {
    let checkout = match g.map(|g| &g.info.checkout) {
        Some(Checkout::Branch(b)) => b.clone(),
        Some(Checkout::Unborn(b)) => format!("{b} (no commits)"),
        Some(Checkout::Detached(h)) => format!("detached at {h}"),
        None => String::new(),
    };
    let label = match error {
        Some(_) if status.error.is_none() => "history unreadable".to_string(),
        _ => status.label(),
    };
    let repo = path.to_path_buf();
    let mut tip_lines = vec![
        (status.name.clone(), p.text),
        (label.clone(), crate::view::status_color(status, p)),
    ];
    tip_lines.extend(crate::view::status_details(status, p));
    let title = div()
        .id(("column-title", index))
        .size_full()
        .tooltip(crate::view::tip(tip_lines, p))
        .cursor_pointer()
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
            .hover(|s| s.bg(p.hover))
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

/// What a column header shows about a repo beyond its status.
pub(super) struct Glance {
    branches: crate::repo_info::BranchSummary,
    /// The default branch's short name, for the words: `main`.
    trunk: String,
    local: usize,
    remote: usize,
    /// Other worktrees than the main one, as their lines.
    worktrees: Vec<String>,
    /// How long ago the last merge into the default branch was, and its line.
    merge: Option<(String, String)>,
    /// The PR state per branch, for the names in the details.
    prs: Arc<graph::PrColors>,
}

impl Glance {
    pub(super) fn new(g: &RepoGraph) -> Self {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs() as i64);
        let i = &g.info;
        let trunk = i
            .default_branch
            .as_deref()
            .map(|d| d.split_once('/').map_or(d, |(_, n)| n).to_string())
            .unwrap_or_else(|| "the default branch".to_string());
        let worktrees = i
            .worktrees
            .iter()
            .skip(1)
            .map(|w| {
                let name = w.path.file_name().map_or_else(
                    || w.path.display().to_string(),
                    |n| n.to_string_lossy().into(),
                );
                match &w.branch {
                    Some(b) => format!("{name} on {b}"),
                    None => format!("{name}, detached"),
                }
            })
            .collect();
        let merge = match (&i.last_merge, &i.default_branch) {
            (Some(m), Some(b)) => {
                let ago = history::ago(now, m.time);
                Some((
                    ago.clone(),
                    format!("Last merge into {b}, {ago} ago: {}", m.subject),
                ))
            }
            _ => None,
        };
        Self {
            branches: crate::repo_info::summarize(&i.branches, |name| g.prs.of(name)),
            trunk,
            local: i.local_branches,
            remote: i.remote_branches,
            worktrees,
            merge,
            prs: g.prs.clone(),
        }
    }

    /// (count, colour, words) for merged, in review and hanging.
    fn fates(&self, colors: &Colors) -> [(usize, Hsla, String); 3] {
        let b = &self.branches;
        [
            (
                b.merged.len(),
                colors.merged,
                format!("merged into {}", self.trunk),
            ),
            (
                b.in_review.len(),
                colors.pr_open,
                "in open pull requests".to_string(),
            ),
            (
                b.hanging.len(),
                colors.unpushed,
                "hanging: not merged, no open PR".to_string(),
            ),
        ]
    }

    /// The folded view: a small bar of the fates, the branch count, each
    /// fate's count, worktrees and the last merge's age, as icons with
    /// numbers that never wrap. Each part says what it is on hover.
    fn summary_row(
        &self,
        index: usize,
        open: bool,
        p: &Palette,
        colors: &Colors,
    ) -> gpui::Stateful<gpui::Div> {
        let total = self.branches.total();
        let fates = self.fates(colors);
        let mut tip_lines = vec![(
            format!(
                "{total} branch{} besides {} ({} local, {} remote)",
                if total == 1 { "" } else { "es" },
                self.trunk,
                self.local,
                self.remote
            ),
            p.text,
        )];
        tip_lines.extend(
            fates
                .iter()
                .map(|(n, c, words)| (format!("{n} {words}"), *c)),
        );
        if !self.worktrees.is_empty() {
            tip_lines.push((
                format!("{} more worktree(s)", self.worktrees.len()),
                p.muted,
            ));
        }
        if let Some((_, line)) = &self.merge {
            tip_lines.push((line.clone(), p.muted));
        }
        tip_lines.push((
            if open {
                "Click for the commits"
            } else {
                "Click for the repo's health"
            }
            .to_string(),
            p.muted,
        ));
        let count = |glyph: &'static str, n: String, c: Hsla, dim: bool| {
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(3.))
                .when(dim, |d| d.opacity(0.45))
                .child(div().text_color(c).child(glyph))
                .child(div().text_color(p.text).child(n))
        };
        div()
            .id(("column-glance", index))
            .flex()
            .items_center()
            .gap(px(10.))
            .px_1()
            .py(px(2.))
            .overflow_hidden()
            .text_xs()
            .tooltip(crate::view::tip(tip_lines, p))
            .child(fate_bar(&fates, total, px(36.).into(), p).flex_none())
            .child(
                div()
                    .flex_none()
                    .text_color(p.muted)
                    .child(format!("{total}")),
            )
            .children(
                fates
                    .iter()
                    .map(|(n, c, _)| count("●", n.to_string(), *c, *n == 0)),
            )
            .when(!self.worktrees.is_empty(), |d| {
                d.child(count(
                    "⧉",
                    (self.worktrees.len() + 1).to_string(),
                    p.muted,
                    false,
                ))
            })
            .when_some(self.merge.as_ref(), |d, (ago, _)| {
                d.child(count("◷", ago.clone(), p.muted, false))
            })
            .child(div().flex_1())
            .child(
                div()
                    .flex_none()
                    .text_color(p.muted)
                    .child(if open { "▾" } else { "▸" }),
            )
    }

    /// The open view: a full-width bar, a legend line per fate with the
    /// branch names behind it, then worktrees and the last merge.
    pub(super) fn details(&self, p: &Palette, colors: &Colors) -> gpui::Div {
        /// Names listed under a fate before "and N more".
        const NAMES: usize = 5;
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs() as i64);
        let total = self.branches.total();
        let fates = self.fates(colors);
        let lists = [
            &self.branches.merged,
            &self.branches.in_review,
            &self.branches.hanging,
        ];
        let line = |text: String, c: Hsla| div().truncate().text_color(c).child(text);
        let mut out = div()
            .flex()
            .flex_col()
            .gap(px(3.))
            .px_1()
            .text_xs()
            .child(fate_bar(&fates, total, gpui::relative(1.), p).mb_1());
        for (i, ((n, c, words), list)) in fates.iter().zip(lists).enumerate() {
            out = out.child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().flex_none().size(px(8.)).rounded_full().bg(*c))
                    .child(line(format!("{n} {words}"), p.text)),
            );
            // Merged ones (the first) are done with: their names matter least.
            let shown = if i == 0 { 0 } else { NAMES };
            for b in list.iter().take(shown) {
                let mut text = format!("{} · {}", b.name, history::ago(now, b.time));
                match (b.local, b.remote) {
                    (true, false) => text.push_str(" · local only"),
                    (false, true) => text.push_str(" · remote only"),
                    _ => {}
                }
                if let Some(pr) = self.prs.of(&b.name) {
                    text.push_str(&format!(" · {}", pr.label()));
                }
                out = out.child(div().pl(px(16.)).child(line(text, p.muted)));
            }
            if shown > 0 && list.len() > shown {
                out = out.child(
                    div()
                        .pl(px(16.))
                        .child(line(format!("and {} more", list.len() - shown), p.muted)),
                );
            }
        }
        out = out.child(line(
            format!(
                "{} local · {} remote branch{}",
                self.local,
                self.remote,
                if self.remote == 1 { "" } else { "es" }
            ),
            p.muted,
        ));
        for w in &self.worktrees {
            out = out.child(line(format!("↳ worktree {w}"), p.muted));
        }
        out.child(line(
            match &self.merge {
                Some((_, l)) => l.clone(),
                None => format!("No merges into {}", self.trunk),
            },
            p.muted,
        ))
    }
}

/// A rounded bar cut into the fates, each part as long as its share; an
/// empty track when there are no branches.
fn fate_bar(
    fates: &[(usize, Hsla, String); 3],
    total: usize,
    width: gpui::DefiniteLength,
    p: &Palette,
) -> gpui::Div {
    div()
        .flex()
        .w(width)
        .h(px(6.))
        .rounded_full()
        .overflow_hidden()
        .bg(p.border)
        .children(fates.iter().filter(|(n, _, _)| *n > 0).map(|(n, c, _)| {
            div()
                .h_full()
                .w(gpui::relative(*n as f32 / total.max(1) as f32))
                .bg(*c)
        }))
}

/// Where a column's rows and lanes sit. Rows are counted in "positions":
/// with uncommitted changes, HEAD and everything below it move down one, and
/// the work-in-progress dot takes the position HEAD left. A position is
/// `ROW` tall unless its row is open ([`Open`]): then as tall as `tall`
/// says, its dot on its first line.
#[derive(Clone, Default)]
struct Geometry {
    top: f32,
    dirty: bool,
    head: Option<usize>,
    wip_pos: f32,
    wip_lane: usize,
    lanes: usize,
    /// The positions taller than `ROW`, in order, and how tall.
    tall: Arc<Vec<(usize, f32)>>,
    /// Laid out in time ([`Times`]), or on the way there.
    time: Option<Times>,
}

/// A column laid out in time: each commit's row's top, logical px from
/// the top of the table (which the body is lifted to while it shows
/// time), and how far from its rows to there it is, 0 to 1.
#[derive(Clone)]
pub(super) struct Times {
    pub tops: Arc<Vec<f32>>,
    pub e: f32,
}

impl Geometry {
    fn new(g: &RepoGraph, dirty: bool, top: f32) -> Self {
        let rows = g.layout.nodes.len();
        let head = g.head_row.filter(|&r| r < rows);
        Geometry {
            top,
            dirty,
            head,
            wip_pos: head.map_or(0.0, |h| h as f32),
            wip_lane: head.map_or(0, |h| g.layout.free_lane_above(h)),
            lanes: g.layout.width.clamp(1, LANES),
            tall: Arc::default(),
            time: None,
        }
    }

    fn with_tall(mut self, tall: Vec<(usize, f32)>) -> Self {
        self.tall = Arc::new(tall);
        self
    }

    fn with_times(mut self, time: Option<Times>) -> Self {
        self.time = time.filter(|t| t.e > 0.0 && !t.tops.is_empty());
        self
    }

    /// The commit row at position `pos`, or none for the
    /// work-in-progress dot's.
    fn row_at(&self, pos: usize) -> Option<usize> {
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
    fn time_top(&self, t: &Times, pos: f32) -> f32 {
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

    fn pos(&self, row: usize) -> f32 {
        let shifted = self.dirty && self.head.is_none_or(|h| row >= h);
        row as f32 + if shifted { 1.0 } else { 0.0 }
    }

    /// How tall position `pos` is: in time, a row whatever opens it,
    /// as its rows' tops stay where their times are.
    fn height(&self, pos: usize) -> f32 {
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
    fn bottom(&self, pos: usize) -> f32 {
        let foot = self.row_top(pos as f32) + self.height(pos);
        if self.time.is_some() {
            foot.min(self.row_top(pos as f32 + 1.0))
        } else {
            foot
        }
    }

    /// How far down from position 0 position `pos` starts; part way into
    /// it for a fractional one.
    fn start(&self, pos: f32) -> f32 {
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
    fn pos_at(&self, y: f32) -> f32 {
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
    fn row_top(&self, pos: f32) -> f32 {
        let rows = self.start(pos) - self.start(self.top);
        match &self.time {
            Some(t) => rows + (self.time_top(t, pos) - rows) * t.e,
            None => rows,
        }
    }

    /// y of a position's dot, from the body's top: on its first line.
    fn y(&self, pos: f32) -> f32 {
        self.row_top(pos) + ROW / 2.0
    }

    fn x(&self, lane: usize) -> f32 {
        PAD + lane.min(LANES - 1) as f32 * LANE
    }

    fn text_left(&self) -> f32 {
        self.x(self.lanes.max(1) - 1) + PAD
    }

    /// Where `row` on `lane` is drawn in a body whose corner is at `o`,
    /// in a window of scale `s`, of a tree `rows` rows long: on the device
    /// pixel grid, so runs are crisp and bends meet them exactly.
    fn at(&self, s: f32, o: (f32, f32), rows: usize, row: f32, lane: f32) -> (f32, f32) {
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
    fn rows_in(&self, height: Pixels) -> std::ops::Range<usize> {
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
        let first = self.top.floor().max(0.0) as usize;
        let last = self
            .pos_at(self.start(self.top) + f32::from(height))
            .floor() as usize;
        first..last + 2
    }
}

/// How many of `0..n` come before the first for which `pred` fails, as
/// `pred` holds for a run from 0 and then never again.
fn partition(n: usize, pred: impl Fn(usize) -> bool) -> usize {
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
pub(super) struct ColumnGeo {
    geo: Geometry,
    s: f32,
    o: (f32, f32),
    bottom: f32,
    rows: usize,
}

impl ColumnGeo {
    pub(super) fn new(bounds: Bounds<Pixels>, g: &RepoGraph, dirty: bool, s: f32) -> Self {
        Self {
            geo: Geometry::new(g, dirty, 0.0),
            s,
            o: (f32::from(bounds.left()), f32::from(bounds.top())),
            bottom: f32::from(bounds.bottom()),
            rows: g.layout.nodes.len(),
        }
    }

    pub(super) fn at(&self, row: f32, lane: f32) -> (f32, f32) {
        self.geo.at(self.s, self.o, self.rows, row, lane)
    }

    /// The body's bottom edge.
    pub(super) fn bottom(&self) -> f32 {
        self.bottom
    }

    /// The rows it draws, a row of slack each side.
    pub(super) fn rows(&self) -> (usize, usize) {
        let span = self.geo.rows_in(px(self.bottom - self.o.1));
        (span.start.saturating_sub(1), (span.end + 1).min(self.rows))
    }

    /// The work-in-progress dot's centre, and the ends of the dashed
    /// noodle that joins it to HEAD (at HEAD, at the dot) when there is a
    /// HEAD commit. `r` is the dot's radius.
    pub(super) fn wip(&self, g: &RepoGraph, r: f32) -> super::Wip {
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
fn last_top(g: &RepoGraph) -> f32 {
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

/// A column that is wholly its health: still read again when its repo
/// changes, for the health's branches and activity.
fn column_health_body(
    index: usize,
    (shown, shown_path): (Entity<Timelines>, PathBuf),
    health_view: Option<impl IntoElement>,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(("column-body", index))
        .relative()
        .size_full()
        .overflow_hidden()
        .child(
            canvas(
                move |_, _, cx| shown.update(cx, |t, cx| t.shown(&shown_path, cx)),
                |_, _, _, _| {},
            )
            .absolute()
            .inset_0(),
        )
        .children(health_view)
}

/// What a column says while its history is not read: being read, or
/// unreadable.
fn reading(unreadable: bool, p: &Palette) -> gpui::Div {
    div()
        .p_4()
        .text_sm()
        .text_color(p.muted)
        .child(if unreadable {
            "History unreadable"
        } else {
            "Reading history…"
        })
}

/// Where each row of `g` in view ends, for the lines between them: in
/// time, the rows in `in_view`; in rows, from `top` down to `tall_px`.
fn row_bottoms(
    geo: &Geometry,
    g: &RepoGraph,
    in_view: &std::ops::Range<usize>,
    top: f32,
    tall_px: f32,
) -> Vec<f32> {
    if geo.time.is_some() {
        let last = geo.pos(g.commits.len().saturating_sub(1)) as usize;
        let from = (geo.pos(in_view.start.min(g.commits.len().saturating_sub(1))) as usize)
            .saturating_sub(1);
        let to =
            (geo.pos(in_view.end.min(g.commits.len()).saturating_sub(1)) as usize + 1).min(last);
        return (from..=to).map(|pos| geo.bottom(pos)).collect();
    }
    let mut bottoms = Vec::new();
    let mut pos = top.floor().max(0.0) as usize;
    loop {
        let y = geo.bottom(pos);
        if y > tall_px {
            return bottoms;
        }
        bottoms.push(y);
        pos += 1;
    }
}

/// Over the rows and their words, a fade at each end the column runs on
/// past: none at an end it shows whole. `span`: how far down its last row
/// ends, and whether that is the oldest commit; `first_top`, where its
/// first row starts.
fn column_ends(span: Option<(f32, bool)>, first_top: f32, surface: Hsla) -> AnyElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let Some((bottom, end)) = span else {
                return;
            };
            // What shows of the body: laid out in time, it is lifted
            // behind the column's header, which cuts it off.
            let seen = bounds.intersect(&window.content_mask().bounds);
            if seen.is_empty() {
                return;
            }
            let top = f32::from(seen.top() - bounds.top());
            let h = f32::from(seen.bottom() - bounds.top());
            let above = ((top - first_top) / super::FADE).clamp(0.0, 1.0);
            let below = if end {
                ((bottom - h) / super::FADE).clamp(0.0, 1.0)
            } else {
                1.0
            };
            super::fade_ends(seen, surface, (above, below), true, window);
        },
    )
    .absolute()
    .inset_0()
    .into_any_element()
}

/// The wheel on a column's body. Sideways and Shift+wheel move the table;
/// up and down the column. In time every column goes through time
/// together; Ctrl+wheel zooms about the mouse.
fn column_wheel(
    entity: Entity<Timelines>,
    path: PathBuf,
    together: bool,
) -> impl Fn(&ScrollWheelEvent, &mut Window, &mut App) + 'static {
    move |e: &ScrollWheelEvent, _: &mut Window, cx: &mut App| {
        let d = e.delta.pixel_delta(px(ROW));
        let (x, y) = (f32::from(d.x), f32::from(d.y));
        if e.modifiers.shift || x.abs() > y.abs() {
            return;
        }
        cx.stop_propagation();
        entity.update(cx, |t, cx| {
            if !t.table_on() {
                t.scroll_column_px(&path, -y, together, true, cx)
            } else if e.modifiers.control && t.layout(Axis::Table).is_some() {
                t.flip_stack(&path, e.position.y, y, cx)
            } else if e.modifiers.control {
                t.table_zoom(y / ROW, e.position.y, cx)
            } else {
                t.table_scroll(-y, cx)
            }
        });
    }
}

/// The dot nearest the mouse of those whose rows it is on: a column's rows
/// are hit across their whole width and height, text too, and in time
/// rows run into one another.
fn row_at(dots: &[RowHit], pos: Point<Pixels>) -> Option<(Point<Pixels>, Dot)> {
    let y = f32::from(pos.y);
    dots.iter()
        .filter(|&&(_, _, top, bottom)| y >= top && y < bottom)
        .min_by(|a, b| {
            let d = |h: &&RowHit| (f32::from(h.0.y) - y).abs();
            d(a).total_cmp(&d(b))
        })
        .map(|&(at, dot, _, _)| (at, dot))
}

/// The commit row under the mouse, if any.
fn commit_at(dots: &[RowHit], pos: Point<Pixels>) -> Option<usize> {
    match row_at(dots, pos) {
        Some((_, Dot::Commit(row))) => Some(row),
        _ => None,
    }
}

/// What a column's canvas paints, and what its mouse handlers need.
struct ColumnPaint {
    graph: Option<Arc<RepoGraph>>,
    moving: bool,
    tree: bool,
    guides: Arc<Vec<(f32, f32)>>,
    time_e: f32,
    colors: Colors,
    geo: Geometry,
    grow: Grow,
    copied: Option<usize>,
    entity: Entity<Timelines>,
    path: PathBuf,
    /// Rows whose card shows: the mouse brings up no card over them.
    quiet: Vec<usize>,
    dirty: bool,
}

impl ColumnPaint {
    /// The canvas that paints it; while it shows, its rows' stats load
    /// (side by side, only those on the stacks' tops, `faces`).
    fn into_canvas(self, shown: Entity<Timelines>, faces: Option<Arc<Vec<usize>>>) -> AnyElement {
        let paint_geo = self.geo.clone();
        let shown_path = self.path.clone();
        canvas(
            move |bounds, window, cx| {
                if window.content_mask().bounds.intersects(&bounds) {
                    let rows = paint_geo.rows_in(bounds.size.height);
                    shown.update(cx, |t, cx| {
                        t.shown(&shown_path, cx);
                        // Side by side only what shows on the stacks' tops
                        // is read, not all they hold.
                        let rows: Vec<usize> = match &faces {
                            Some(f) => f.iter().copied().filter(|r| rows.contains(r)).collect(),
                            None => rows.collect(),
                        };
                        t.want_stats(&shown_path, &rows, cx);
                    });
                }
                window.insert_hitbox(bounds, HitboxBehavior::Normal)
            },
            move |bounds, hitbox, window, _cx| self.paint(bounds, hitbox, window),
        )
        .absolute()
        .inset_0()
        .into_any_element()
    }

    fn paint(self, bounds: Bounds<Pixels>, hitbox: Hitbox, window: &mut Window) {
        let Some(g) = self.graph else { return };
        if self.moving {
            window.request_animation_frame();
        }
        if !self.tree {
            return;
        }
        let dots = window.with_content_mask(Some(ContentMask { bounds }), |window| {
            table_ruler::paint_guides(bounds, &self.guides, self.time_e, &self.colors, window);
            paint_column(
                bounds,
                &g,
                &self.geo,
                self.grow,
                self.copied,
                &self.colors,
                window,
            )
        });
        let pointer = Rc::new(ColumnPointer {
            entity: self.entity,
            path: self.path,
            dots,
            hitbox,
            geo: self.geo,
            quiet: self.quiet,
            dirty: self.dirty,
        });
        let on_right = pointer.clone();
        window.on_mouse_event(move |e: &MouseDownEvent, phase, window, cx| {
            if phase == DispatchPhase::Bubble && e.button == MouseButton::Right {
                on_right.right_down(e, window, cx);
            }
        });
        let on_move = pointer.clone();
        window.on_mouse_event(move |e: &MouseMoveEvent, phase, window, cx| {
            if phase == DispatchPhase::Bubble {
                on_move.moved(e, window, cx);
            }
        });
        window.on_mouse_event(move |e: &MouseDownEvent, phase, window, cx| {
            if phase == DispatchPhase::Bubble && e.button == MouseButton::Left {
                pointer.left_down(e, window, cx);
            }
        });
    }
}

/// A painted column's mouse handlers.
struct ColumnPointer {
    entity: Entity<Timelines>,
    path: PathBuf,
    dots: Vec<RowHit>,
    hitbox: Hitbox,
    geo: Geometry,
    quiet: Vec<usize>,
    dirty: bool,
}

impl ColumnPointer {
    /// A right click opens a stack's top commit whole over the column (in
    /// rows or in time, the commit under the mouse), or closes the one
    /// open.
    fn right_down(&self, e: &MouseDownEvent, window: &mut Window, cx: &mut App) {
        if !self.hitbox.is_hovered(window) {
            return;
        }
        let row = commit_at(&self.dots, e.position);
        let y = f32::from(e.position.y);
        let path = &self.path;
        self.entity.update(cx, |t, cx| {
            let ids = if t.layout(Axis::Table).is_some() {
                t.stack_ids(path, y)
            } else {
                row.and_then(|r| t.commit_id(path, r)).map(|id| vec![id])
            };
            if let Some(ids) = ids {
                t.toggle_maxed(path, ids, cx);
            }
        });
    }

    /// Hovers the dot whose row is under the mouse. Rows open to show all
    /// a card would: no card here.
    fn moved(&self, e: &MouseMoveEvent, window: &mut Window, cx: &mut App) {
        let found = self
            .hitbox
            .is_hovered(window)
            .then(|| row_at(&self.dots, e.position))
            .flatten()
            // An open cell shows all its card would.
            .filter(|&(_, dot)| match dot {
                Dot::Commit(row) => !self.quiet.contains(&(self.geo.pos(row) as usize)),
                Dot::Wip => true,
            })
            .map(|(at, dot)| {
                let above = at.y > window.viewport_size().height / 2.0;
                (dot, at, above, self.dirty)
            });
        let win = crate::win::hwnd(window);
        self.entity.update(cx, |t, cx| {
            t.hover_at(&self.path, e.position, found, win, false, cx)
        });
    }

    /// A click opens or closes the row (with Ctrl, the one commit, whole)
    /// as the button goes up where it went down; a press that moves grabs
    /// the table. Each click of a double click is a click of its own.
    fn left_down(&self, e: &MouseDownEvent, window: &mut Window, cx: &mut App) {
        if !self.hitbox.is_hovered(window) {
            return;
        }
        let row = commit_at(&self.dots, e.position);
        let (ctrl, clicks) = (e.modifiers.control, e.click_count);
        self.entity.update(cx, |t, _| {
            t.press(&self.path, row, (ctrl, clicks), e.position)
        });
    }
}

/// A painted dot: its centre, and the top and bottom of its row, window px.
type RowHit = (Point<Pixels>, Dot, f32, f32);

/// Paints the visible part of a column; returns each painted dot's centre
/// and its row's span.
fn paint_column(
    bounds: Bounds<Pixels>,
    g: &RepoGraph,
    geo: &Geometry,
    grow: Grow,
    copied: Option<usize>,
    colors: &Colors,
    window: &mut Window,
) -> Vec<RowHit> {
    let rows = g.layout.nodes.len();
    let s = window.scale_factor();
    let (ox, oy) = (f32::from(bounds.left()), f32::from(bounds.top()));
    let at = |row: f32, lane: f32| {
        let (x, y) = geo.at(s, (ox, oy), rows, row, lane);
        point(px(x), px(y))
    };
    let folded = |lane: f32| lane.round() as usize >= LANES;
    let span = geo.rows_in(bounds.size.height);
    let (lo, hi) = (span.start.saturating_sub(1), (span.end + 1).min(rows));

    // Under everything, a soft band along each other worktree's line.
    let bottom = oy + f32::from(bounds.size.height);
    for b in g.bands.iter().filter(|b| b.top < hi && b.bottom + 1 >= lo) {
        let color = colors.band(g, b, b.lane >= LANES);
        let r = BAND / 2.0;
        let top = at(b.top as f32, b.lane as f32);
        let (xb, y0) = (f32::from(top.x), f32::from(top.y));
        let y1 = if b.open {
            bottom + r
        } else {
            f32::from(at(b.bottom as f32, b.lane as f32).y)
        };
        let y1 = y1.min(bottom + r);
        ink::line(window, (xb, y0), (xb, y1), BAND, color, None);
        ink::circle(window, (xb, y0), r, Some(color), None);
        if !b.open {
            ink::circle(window, (xb, y1), r, Some(color), None);
        }
    }

    let mut dots = Vec::new();
    for e in g.layout.visible_edges(lo, hi) {
        let base = if e.first {
            colors.node(g, e.child.0)
        } else {
            match e.parent {
                Some((row, _)) => colors.node(g, row),
                None => colors.node(g, e.child.0),
            }
        };
        for seg in e.segments(rows) {
            let (a, b, curve) = match seg {
                Seg::Straight(a, b) => (a, b, false),
                Seg::Curve(a, b) => (a, b, true),
            };
            let alpha = if folded(a.lane) || folded(b.lane) {
                0.35
            } else {
                0.85
            };
            let color = ink::over(base.opacity(alpha), colors.bg);
            let (pa, pb) = (at(a.row, a.lane), at(b.row, b.lane));
            let (pa, pb) = (
                (f32::from(pa.x), f32::from(pa.y)),
                (f32::from(pb.x), f32::from(pb.y)),
            );
            if curve {
                // Across an open row, the bend keeps a plain row's height
                // and comes last, next to the lower dot it leads into; a
                // straight run on the upper lane leads to it.
                let bend = (ROW * s).round() / s;
                let pa = if pb.1 - pa.1 > bend + 0.5 {
                    let turn = (pa.0, pb.1 - bend);
                    ink::line(window, pa, turn, STROKE, color, None);
                    turn
                } else {
                    pa
                };
                let c = graph::noodle(pa, pb, (0.0, 1.0));
                ink::cubic(window, c, STROKE, color, None);
            } else {
                ink::line(window, pa, pb, STROKE, color, None);
            }
        }
    }

    if geo.dirty {
        let center = point(
            px(ink::pos(s, ox + geo.x(geo.wip_lane), STROKE)),
            px(ink::pos(s, oy + geo.y(geo.wip_pos), STROKE)),
        );
        let top = oy + geo.row_top(geo.wip_pos);
        dots.push((
            center,
            Dot::Wip,
            top,
            top + geo.height(geo.wip_pos as usize),
        ));
        let r = grow.radius(Dot::Wip, DOT, DOT_HOVER);
        if let Some(h) = geo.head {
            let to = at(h as f32, g.layout.nodes[h].lane as f32);
            let from = (f32::from(center.x), f32::from(center.y) + r);
            let to = (f32::from(to.x), f32::from(to.y) - DOT);
            ink::cubic(
                window,
                graph::noodle(from, to, (0.0, 1.0)),
                1.0,
                ink::over(colors.unpushed.opacity(0.8), colors.bg),
                Some(ink::Dash { on: 2.0, off: 2.0 }),
            );
        }
        let c = (f32::from(center.x), f32::from(center.y));
        ink::circle(
            window,
            c,
            r,
            Some(colors.bg),
            Some((1.0, colors.unpushed, true)),
        );
    }

    for row in lo..hi {
        let node = &g.layout.nodes[row];
        let center = at(row as f32, node.lane as f32);
        let pos = geo.pos(row);
        let top = oy + geo.row_top(pos);
        dots.push((
            center,
            Dot::Commit(row),
            top,
            top + geo.height(pos as usize),
        ));
        let color = colors.node(g, row);
        let color = if node.lane >= LANES {
            color.opacity(0.5)
        } else {
            color
        };
        let head = g.ctx.refs.is_head(&g.commits[row].id);
        let r = grow.radius(Dot::Commit(row), DOT, DOT_HOVER);
        let c = (f32::from(center.x), f32::from(center.y));
        if copied == Some(row) {
            let ring = r + 3.0;
            ink::circle(window, c, ring, None, Some((1.0, colors.head, false)));
        }
        if head {
            ink::circle(window, c, r + 3.5, Some(colors.head.opacity(0.22)), None);
            ink::circle(window, c, r, Some(colors.head), None);
        } else if node.class == Class::Unpulled || node.merge {
            let r = if node.merge { r - 0.5 } else { r };
            ink::circle(window, c, r, Some(colors.bg), Some((1.75, color, false)));
        } else {
            ink::circle(window, c, r, Some(color), None);
        }
    }
    dots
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
