//! Glides the trees to a moment of the day, what a click on a bar of the day asks for, and one
//! to a commit.

use super::super::{PAD, STEP, scroll_max};
use super::{At, Axis, ScrollBy, Timelines, last_top, pos_of};
use crate::motion::{self, Step};
use crate::repo_graph::RepoGraph;
use gpui::Context;
use std::path::{Path, PathBuf};

/// Rows of the column left over the one it glides to.
const OVER: f32 = 2.0;

impl Timelines {
    /// Glides every strip and column to its last commit up to `time`, Unix seconds.
    pub fn glide_to_time(&mut self, time: i64, cx: &mut Context<Self>) {
        self.seek_commit = None;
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

    /// Glides `path`'s column until the commit `id` is near its top, as far as it goes.
    pub(in crate::timeline) fn column_to(
        &mut self,
        path: &Path,
        g: &RepoGraph,
        id: &str,
        cx: &mut Context<Self>,
    ) {
        let dirty = self.dirty_of(path, cx);
        let pos = pos_of(g, dirty, &At::Commit(id.to_string())).unwrap_or(0) as f32;
        let to = (pos - OVER).clamp(0.0, last_top(g));
        let at = self.slots.get(path).map_or(0.0, |s| s.top);
        // From where this one is, whatever the others were scrolled to.
        self.table_top = at;
        self.scroll_column(path, to - at, ScrollBy::Wheel(Step::Notch), cx);
    }

    /// Glides `path`'s strip until `row`'s dot is in its middle, as far as it goes.
    pub(in crate::timeline) fn strip_to(
        &mut self,
        path: &Path,
        row: usize,
        cx: &mut Context<Self>,
    ) {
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
