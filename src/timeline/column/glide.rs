//! Glides to one commit, or to a moment of the day: what a click on a repo's line under the top
//! bar, on a branch in flight or on a bar of the day asks for.

use super::super::chrono::moment;
use super::super::{PAD, STEP, scroll_max};
use super::{At, Axis, ScrollBy, Timelines, last_top, pos_of};
use crate::motion::{self, Step};
use gpui::Context;
use std::path::{Path, PathBuf};

/// Rows of the column left over the one it glides to.
const OVER: f32 = 2.0;

impl Timelines {
    /// Glides `path`'s strip and column to the commit `id`, or as near as they go. A commit
    /// further back than what is loaded moves nothing.
    pub fn glide_to_commit(&mut self, path: &Path, id: &str, cx: &mut Context<Self>) {
        let graph = self.slots.get(path).and_then(|s| s.graph.clone());
        let Some((g, row)) = graph.and_then(|g| {
            let row = g.commits.iter().position(|c| c.id == id)?;
            Some((g, row))
        }) else {
            return;
        };
        self.strip_to(path, row, cx);
        let time = moment(&g, row);
        if self.chrono_open(path) {
            self.pan_to_time(Axis::Panel, time, cx);
        }
        if self.table_on() {
            self.pan_to_time(Axis::Table, time, cx);
            return;
        }
        let dirty = self.dirty_of(path, cx);
        let pos = pos_of(&g, dirty, &At::Commit(id.to_string())).unwrap_or(0) as f32;
        let to = (pos - OVER).clamp(0.0, last_top(&g));
        let at = self.slots.get(path).map_or(0.0, |s| s.top);
        // From where this one is, whatever the others were scrolled to.
        self.table_top = at;
        self.scroll_column(path, to - at, ScrollBy::Wheel(Step::Notch), cx);
    }

    /// Glides every strip and column to its last commit up to `time`, Unix seconds.
    pub fn glide_to_time(&mut self, time: i64, cx: &mut Context<Self>) {
        let rows: Vec<(PathBuf, usize)> = self
            .slots
            .iter()
            .filter_map(|(path, s)| {
                let g = s.graph.as_deref()?;
                let row = g.commits.iter().position(|c| c.time <= time)?;
                Some((path.clone(), row))
            })
            .collect();
        let now = motion::now();
        for (path, row) in &rows {
            self.strip_to(path, *row, cx);
            if let Some(slot) = self.slots.get_mut(path)
                && let Some(last) = slot.graph.as_deref().map(last_top)
            {
                slot.glide_top_to((*row as f32 - OVER).clamp(0.0, last), Step::Notch, now);
            }
        }
        if rows.iter().any(|(path, _)| self.chrono_open(path)) {
            self.pan_to_time(Axis::Panel, time as f64, cx);
        }
        if self.table_on() {
            self.pan_to_time(Axis::Table, time as f64, cx);
        }
        self.unhover();
        cx.notify();
    }

    /// Glides `path`'s strip until `row`'s dot is in its middle, as far as it goes.
    fn strip_to(&mut self, path: &Path, row: usize, cx: &mut Context<Self>) {
        let (width, dirty) = (self.chrono_width, self.dirty_of(path, cx));
        let Some(slot) = self.slots.get_mut(path) else {
            return;
        };
        let Some(g) = slot.graph.as_deref() else {
            return;
        };
        let wip = if dirty { STEP } else { 0.0 };
        let to = row as f32 * STEP + wip + PAD - width / 2.0;
        let to = to.clamp(0.0, scroll_max(g, width, dirty));
        slot.glide_to(to, Step::Notch, motion::now());
        self.unhover();
        cx.notify();
    }
}
