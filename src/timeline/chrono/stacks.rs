//! Stacks and the table layout: opening, folding and diving into slots.

use super::*;

impl Timelines {
    /// How far the table is laid out in time at `now`, 0 in rows to 1 in
    /// time, and whether it is on its way.
    pub fn table_shown(&self, now: Instant) -> (f32, bool) {
        self.table_chrono.shown(now)
    }

    /// Whether the table is laid out in time, or on its way there.
    pub fn table_on(&self) -> bool {
        self.table_chrono.open
    }

    /// Whether the table is to be laid out in time: on, or turned back
    /// into rows by the flip until the window opens again.
    pub fn table_chosen(&self) -> bool {
        self.table_chrono.open || self.table_parked
    }

    /// Lays the table out in time, or back in rows: the top bar's button.
    pub fn toggle_table(&mut self, cx: &mut Context<Self>) {
        let now = crate::motion::now();
        let from = self.table_chrono.linear(now);
        let open = !self.table_chrono.open;
        self.table_chrono = Chrono {
            open,
            from,
            start: now,
            over: MORPH,
        };
        self.table_parked = false;
        // Open rows push the rows under them down, which time can't: they
        // close as the table turns, either way.
        self.close_all(MORPH, cx);
        self.maxed = None;
        if open && from <= 0.0 {
            self.fit_table();
        }
        self.chrono_more(Axis::Table, cx);
        self.unhover();
        cx.notify();
    }

    /// Sets the table's ruler as it turns on: its newest commit at the
    /// top, zoomed so that a column of the usual pace shows about as many
    /// commits as it did in rows.
    pub(super) fn fit_table(&mut self) {
        let len = if self.table_len > 0.0 {
            self.table_len
        } else {
            600.0
        };
        let room = (len - 2.0 * PAD).max(STEP);
        let fit = ((room / super::super::column::ROW) as usize).max(2);
        let mut top = None::<i64>;
        let mut spps: Vec<f32> = Vec::new();
        for (_, g) in self.ruled(Axis::Table) {
            let Some(n) = newest(g) else { continue };
            top = Some(top.map_or(n, |t| t.max(n)));
            let k = g.commits.len().min(fit);
            if k < 2 {
                continue;
            }
            let oldest = g.commits[..k].iter().map(|c| c.time).min().unwrap_or(n);
            spps.push((n - oldest).max(60) as f32 / room);
        }
        let Some(top) = top else { return };
        spps.sort_by(f32::total_cmp);
        let r = &mut self.table_ruler;
        let spp = spps.get(spps.len() / 2).copied().unwrap_or(r.spp);
        *r = Ruler {
            spp: spp.clamp(r.min_spp(), MAX_SPP),
            pan: 0.0,
            anchor: top as f64,
            glide: None,
            pivot: None,
            shift: None,
            ..r.clone()
        };
        self.table_pivot = None;
    }

    /// The table turns back into rows over `over` at most, as the flip
    /// starts from them: true when it was in time. It turns back as the
    /// window next opens.
    pub fn close_table(&mut self, over: Duration) -> bool {
        if !self.table_chrono.open {
            return false;
        }
        let now = crate::motion::now();
        self.maxed = None;
        self.table_parked = true;
        self.table_chrono = Chrono {
            open: false,
            from: self.table_chrono.linear(now),
            start: now,
            over: over.min(MORPH),
        };
        true
    }

    /// The table, laid out in time, is in rows at once until the window
    /// next opens: the flip that opens it starts from rows.
    pub fn park_table(&mut self) {
        if self.table_chrono.open {
            self.table_parked = true;
            self.table_chrono = Chrono::closed();
        }
    }

    /// The table the flip turned into rows lays out in time again: as it
    /// turned (`glide`), or at once.
    pub fn resume_table(&mut self, glide: bool, cx: &mut Context<Self>) {
        if !std::mem::take(&mut self.table_parked) {
            return;
        }
        let now = crate::motion::now();
        // The first time, its ruler is still to be set.
        if self.table_ruler.anchor == 0.0 {
            self.fit_table();
        }
        self.open_month(Axis::Table, false);
        self.table_chrono = Chrono {
            open: true,
            from: if glide { 0.0 } else { 1.0 },
            start: now,
            over: MORPH,
        };
        self.table_lit = false;
        self.chrono_more(Axis::Table, cx);
        cx.notify();
    }

    /// The stacks open on axis `a`'s ruler, and a count of their changes.
    pub(super) fn stacks_of(&self, a: Axis) -> (&HashSet<(Level, i64)>, u64) {
        match a {
            Axis::Panel => (&self.panel_stacks, self.panel_stacks_gen),
            Axis::Table => (&self.table_stacks, self.table_stacks_gen),
        }
    }

    /// Opens the newest month on axis `a`'s ruler into its days, the
    /// first time it is the newest: a month never folds or springs open by
    /// itself after that. `alone`: its first row opens, so an older month
    /// than before may be the newest.
    pub(in crate::timeline) fn open_month(&mut self, a: Axis, alone: bool) {
        let newest = self
            .ruled(a)
            .iter()
            .filter(|(_, g)| !g.commits.is_empty())
            .map(|(_, g)| moment(g, 0))
            .reduce(f64::max);
        let Some(month) = newest.map(|t| start_of(Level::Month, t) as i64) else {
            return;
        };
        let (stacks, changes, seen) = match a {
            Axis::Panel => (
                &mut self.panel_stacks,
                &mut self.panel_stacks_gen,
                &mut self.panel_month,
            ),
            Axis::Table => (
                &mut self.table_stacks,
                &mut self.table_stacks_gen,
                &mut self.table_month,
            ),
        };
        let first = match *seen {
            None => true,
            Some(m) => month > m || (alone && month != m),
        };
        if first {
            *seen = Some(month);
            stacks.insert((Level::Month, month));
            *changes += 1;
        }
    }

    /// The table's rows of stacks at `level` for `moments` (newest
    /// first, all in the interval of the row over them), the open ones
    /// followed by the rows of the level under them.
    pub(super) fn stack_rows(
        &self,
        a: Axis,
        level: Level,
        moments: &[f64],
        depth: u8,
        out: &mut Vec<SlotRow>,
    ) {
        let mut i = 0;
        while i < moments.len() {
            let start = start_of(level, moments[i]);
            let mut j = i + 1;
            while j < moments.len() && start_of(level, moments[j]) == start {
                j += 1;
            }
            let open = inner(level).is_some()
                && j - i > 1
                && self.stacks_of(a).0.contains(&(level, start as i64));
            out.push(SlotRow {
                level,
                start,
                depth,
                open,
                count: j - i,
            });
            if let (true, Some(under)) = (open, inner(level)) {
                self.stack_rows(a, under, &moments[i..j], depth + 1, out);
            }
            i = j;
        }
    }

    /// The row (the panel's slot) of stacks at `level` starting at `start`
    /// on axis `a`'s ruler opens into the stacks under it, or closes: it
    /// stays where it is, and those past it glide to make room, or close
    /// up.
    pub(in crate::timeline) fn toggle_stack(
        &mut self,
        a: Axis,
        level: Level,
        start: f64,
        cx: &mut Context<Self>,
    ) {
        self.toggle_stack_at(a, level, start, None, cx);
    }

    /// A click on `path`'s stack: opens it (or closes it) as
    /// [`Timelines::toggle_stack`] does, around the commit on its top,
    /// which stays where it was, on top of its finer stack.
    pub(in crate::timeline) fn open_stack(
        &mut self,
        a: Axis,
        path: &Path,
        level: Level,
        start: f64,
        cx: &mut Context<Self>,
    ) {
        let focus = self.top_of(path, level, start);
        if let Some((_, id, _)) = &focus {
            self.chrono_focus = Some((id.clone(), crate::motion::now()));
        }
        self.toggle_stack_at(a, level, start, focus, cx);
    }

    /// Esc: closes the level last opened on axis `a` that is still open,
    /// folding back onto the commit it was opened around. False when none
    /// is.
    pub(in crate::timeline) fn escape_level(&mut self, a: Axis, cx: &mut Context<Self>) -> bool {
        if self.layout(a).is_none() {
            return false;
        }
        let (s, _) = self.scale_on(a, crate::motion::now());
        let Some(slots) = s.slots else {
            return false;
        };
        let open = |key: &(Level, i64)| {
            slots
                .place
                .get(&(key.0, (key.1 as f64).to_bits()))
                .and_then(|&k| slots.rows.get(k))
                .is_some_and(|r| r.open)
        };
        while let Some(&(axis, key, _)) = self.stack_trail.iter().rev().find(|t| t.0 == a) {
            if open(&key) {
                self.toggle_stack_at(a, key.0, key.1 as f64, None, cx);
                return true;
            }
            self.stack_trail.retain(|t| !(t.0 == axis && t.1 == key));
        }
        // Else the deepest open row, the newest first.
        let Some(r) = slots
            .opened
            .iter()
            .map(|&o| slots.rows[o])
            .max_by_key(|r| r.depth)
        else {
            return false;
        };
        self.toggle_stack_at(a, r.level, r.start, None, cx);
        true
    }

    /// How strongly commit `id`'s card glows at `now`: the commit the
    /// last stack opened around, fading over [`FOCUS_GLOW`].
    pub(in crate::timeline) fn focus_glow(&self, id: &str, now: Instant) -> f32 {
        match &self.chrono_focus {
            Some((f, at)) if f == id => 1.0 - progress(*at, now, FOCUS_GLOW),
            _ => 0.0,
        }
    }

    /// Whether a card still glows.
    pub(in crate::timeline) fn focus_moving(&self, now: Instant) -> bool {
        self.chrono_focus
            .as_ref()
            .is_some_and(|(_, at)| now.saturating_duration_since(*at) < FOCUS_GLOW)
    }

    /// The commit on top of `path`'s stack in the interval `level` from
    /// `start`, and when it was made.
    pub(super) fn top_of(
        &self,
        path: &Path,
        level: Level,
        start: f64,
    ) -> Option<(PathBuf, String, f64)> {
        let row = SlotRow {
            level,
            start,
            depth: 0,
            open: false,
            count: 0,
        };
        let g = self.slots.get(path)?.graph.as_deref()?;
        let rows: Vec<usize> = (0..g.commits.len())
            .filter(|&r| holds(&row, moment(g, r)))
            .collect();
        let lead = &g.commits[*rows.first()?].id;
        let k = self
            .chrono_pick
            .get(lead)
            .copied()
            .unwrap_or(0)
            .min(rows.len() - 1);
        let c = rows[k];
        Some((path.to_path_buf(), g.commits[c].id.clone(), moment(g, c)))
    }

    /// A double click on `path`'s stack in the interval `level` from
    /// `start`: one that opens opens around its top commit; one that
    /// doesn't (a single commit) folds the row holding it back, onto that
    /// commit, and the next double click opens it again.
    pub(in crate::timeline) fn stack_double(
        &mut self,
        a: Axis,
        path: &Path,
        level: Level,
        start: f64,
        cx: &mut Context<Self>,
    ) {
        let (s, _) = self.scale_on(a, crate::motion::now());
        let Some(slots) = s.slots else {
            return;
        };
        let Some(row) = slots
            .place
            .get(&(level, start.to_bits()))
            .and_then(|&k| slots.rows.get(k))
            .copied()
        else {
            return;
        };
        if row.opens() {
            self.open_stack(a, path, level, start, cx);
            return;
        }
        let parent = slots
            .opened
            .iter()
            .map(|&o| slots.rows[o])
            .filter(|p| p.depth < row.depth && holds(p, row.start))
            .max_by_key(|p| p.depth);
        if let Some(p) = parent {
            let focus = self.top_of(path, level, start);
            self.toggle_stack_at(a, p.level, p.start, focus, cx);
        }
    }

    /// A double click on commit `row` of `path`'s tree, `x` px along its
    /// strip: the row opens if it is closed, and side by side every stack
    /// holding that commit opens, down to the level where it is alone, on
    /// top of its stack, glowing, where the mouse is. In time, the ruler
    /// puts it under the mouse.
    pub(in crate::timeline) fn dive_to(
        &mut self,
        path: &Path,
        row: usize,
        x: f32,
        width: f32,
        cx: &mut Context<Self>,
    ) {
        let now = crate::motion::now();
        let Some(g) = self.slots.get(path).and_then(|s| s.graph.clone()) else {
            return;
        };
        let Some(c) = g.commits.get(row) else {
            return;
        };
        let (id, time) = (c.id.clone(), moment(&g, row));
        // Its press ends here, not as a click or a drag.
        self.chrono_press = None;
        let (shown, _) = self.scale_on(Axis::Panel, now);
        let (old, old_pan) = (shown.slots.clone(), self.ruler.pan);
        if !self.chrono_open(path) {
            self.toggle_chrono(path, width, cx);
        } else {
            self.chrono_width = width;
        }
        self.chrono_focus = Some((id.clone(), now));
        let right = self.length(Axis::Panel);
        let Some(base) = self.ruler.level else {
            // In time: the commit comes under the mouse.
            let r = &mut self.ruler;
            r.glide_from(now, MORPH);
            r.pivot = None;
            r.pan = (x - (right - PAD)) as f64 + (r.anchor - time) / r.spp as f64;
            let (lo, hi) = self.pan_bounds(Axis::Panel);
            self.ruler.pan = self.ruler.pan.clamp(lo, hi);
            self.chrono_more(Axis::Panel, cx);
            cx.notify();
            return;
        };
        // Each stack holding it opens, from the coarsest down, until it
        // is alone in its slot.
        let mut level = base;
        loop {
            let slots = self.slots_for(Axis::Panel, base);
            let start = start_of(level, time);
            let Some(r) = slots
                .place
                .get(&(level, start.to_bits()))
                .and_then(|&k| slots.rows.get(k))
                .copied()
            else {
                break;
            };
            if !r.opens() {
                break;
            }
            let key = (level, start as i64);
            if !r.open {
                self.panel_stacks.insert(key);
                self.panel_stacks_gen += 1;
            }
            if !self
                .stack_trail
                .iter()
                .any(|t| t.0 == Axis::Panel && t.1 == key)
            {
                self.stack_trail
                    .push((Axis::Panel, key, Some((path.to_path_buf(), id.clone()))));
            }
            match inner(level) {
                Some(l) => level = l,
                None => break,
            }
        }
        let new = self.slots_for(Axis::Panel, base);
        let Some(&to) = new.row_of(time) else {
            return;
        };
        // On top of its stack.
        let rows: Vec<usize> = (0..g.commits.len())
            .filter(|&r| holds(&to, moment(&g, r)))
            .collect();
        if let (Some(&lead), Some(k)) = (rows.first(), rows.iter().position(|&r| r == row)) {
            self.chrono_pick.insert(g.commits[lead].id.clone(), k);
        }
        // Its slot under the mouse.
        let r = &mut self.ruler;
        r.settle(now);
        let slot = r.slot;
        r.pivot = None;
        r.pan = (x - (right - slot / 2.0)) as f64 + slot as f64 * new.place_of(&to) as f64;
        let (lo, hi) = self.pan_bounds(Axis::Panel);
        self.ruler.pan = self.ruler.pan.clamp(lo, hi);
        self.ruler.shift = Some(Shift {
            from: old,
            pan: old_pan,
            morph: Chrono {
                open: true,
                from: 0.0,
                start: now,
                over: MORPH,
            },
        });
        self.chrono_more(Axis::Panel, cx);
        self.unhover();
        cx.notify();
    }

    pub(super) fn toggle_stack_at(
        &mut self,
        a: Axis,
        level: Level,
        start: f64,
        focus: Option<(PathBuf, String, f64)>,
        cx: &mut Context<Self>,
    ) {
        let Some(base) = self.ruler_of(a).level else {
            return;
        };
        if inner(level).is_none() {
            return;
        }
        let now = crate::motion::now();
        let (shown, _) = self.scale_on(a, now);
        let Some(old) = shown.slots.clone() else {
            return;
        };
        let key = (level, start as i64);
        let Some(row) = old
            .place
            .get(&(level, start.to_bits()))
            .and_then(|&k| old.rows.get(k))
            .copied()
            .filter(SlotRow::opens)
        else {
            return;
        };
        // Opened around a commit, it is kept to fold back onto it; closed,
        // it folds back onto the commit it was opened around, and what
        // was opened inside it is forgotten.
        let mut focus = focus;
        if row.open {
            if focus.is_none() {
                focus = self
                    .stack_trail
                    .iter()
                    .rev()
                    .find(|t| t.0 == a && t.1 == key)
                    .and_then(|t| {
                        let (path, id) = t.2.clone()?;
                        let g = self.slots.get(&path)?.graph.as_deref()?;
                        let r = g.commits.iter().position(|c| c.id == id)?;
                        Some((path, id, moment(g, r)))
                    });
            }
            self.stack_trail.retain(|t| {
                !(t.0 == a
                    && (t.1 == key || ((t.1.0 as u8) < (level as u8) && holds(&row, t.1.1 as f64))))
            });
        } else {
            self.stack_trail.push((
                a,
                key,
                focus.as_ref().map(|(p, id, _)| (p.clone(), id.clone())),
            ));
        }
        if row.open
            && let Some((_, id, _)) = &focus
        {
            self.chrono_focus = Some((id.clone(), now));
        }
        let (stacks, changes) = match a {
            Axis::Panel => (&mut self.panel_stacks, &mut self.panel_stacks_gen),
            Axis::Table => (&mut self.table_stacks, &mut self.table_stacks_gen),
        };
        if !row.open {
            stacks.insert(key);
        } else {
            stacks.remove(&key);
            // What was open inside it closes with it.
            stacks.retain(|&(l, t)| !((l as u8) < (level as u8) && holds(&row, t as f64)));
        }
        *changes += 1;
        let new = self.slots_for(a, base);
        let r = self.ruler_mut(a);
        let slot = r.slot;
        r.settle(now);
        let pan = r.pan;
        // The commit it opens around (or folds back onto) stays exactly
        // where it is: opening, the finer row that holds it takes the
        // row's place; closing, the row takes the place of the finer one
        // that held it.
        let (from, to) = match focus.as_ref().map(|f| f.2) {
            Some(time) if row.open => (old.row_of(time).copied().unwrap_or(row), row),
            Some(time) => (row, new.row_of(time).copied().unwrap_or(row)),
            None => (row, row),
        };
        if new.place.contains_key(&(to.level, to.start.to_bits())) {
            let (i, j) = (old.place_of(&from), new.place_of(&to));
            r.pan += (j as f64 - i as f64) * slot as f64;
        }
        // And that commit is on top of its stack.
        if let Some((path, id, _)) = focus.filter(|_| from != to)
            && let Some(g) = self.slots.get(&path).and_then(|s| s.graph.clone())
        {
            let rows: Vec<usize> = (0..g.commits.len())
                .filter(|&r| holds(&to, moment(&g, r)))
                .collect();
            if let (Some(&lead), Some(k)) = (
                rows.first(),
                rows.iter().position(|&r| g.commits[r].id == id),
            ) {
                self.chrono_pick.insert(g.commits[lead].id.clone(), k);
            }
        }
        let r = self.ruler_mut(a);
        r.shift = Some(Shift {
            from: Some(old),
            pan,
            morph: Chrono {
                open: true,
                from: 0.0,
                start: now,
                over: MORPH,
            },
        });
        // Folded, the strip may end short of where it was scrolled to.
        let (lo, hi) = self.pan_bounds(a);
        let r = self.ruler_mut(a);
        r.pan = r.pan.clamp(lo, hi);
        self.chrono_more(a, cx);
        self.unhover();
        cx.notify();
    }

    /// The row of stacks (the panel's slot) at `back` slots from the newest
    /// end of axis `a`'s ruler, side by side.
    pub(in crate::timeline) fn stack_back(&self, a: Axis, back: f64) -> Option<SlotRow> {
        let (s, _) = self.scale_on(a, crate::motion::now());
        let slots = s.slots.as_ref()?;
        slots.row_at(back.round() as f32).copied()
    }

    /// The tops of the stacks `g` makes in a column side by side on
    /// `slots`: one for each row it has commits in.
    pub(in crate::timeline) fn stack_faces(
        &self,
        path: &Path,
        g: &RepoGraph,
        slots: &Arc<Slots>,
    ) -> Vec<Face> {
        if slots.starts.is_empty() {
            return Vec::new();
        }
        // Which commits each stack holds, newest first, kept until the
        // slots or the history change: drawn every frame, read once.
        let key = (
            Arc::as_ptr(slots) as usize,
            g.commits.len(),
            g.commits.first().map_or(0, |c| c.time),
        );
        let cached = self
            .stack_groups
            .borrow()
            .get(path)
            .filter(|(k, _)| *k == key)
            .map(|(_, v)| v.clone());
        let groups = cached.unwrap_or_else(|| {
            let mut groups: Vec<(usize, Vec<usize>)> = Vec::new();
            let mut at: HashMap<usize, usize> = HashMap::new();
            for r in 0..g.commits.len() {
                let i = slots.index(moment(g, r));
                match at.get(&i) {
                    Some(&k) => groups[k].1.push(r),
                    None => {
                        at.insert(i, groups.len());
                        groups.push((i, vec![r]));
                    }
                }
            }
            let oldest = g.commits.iter().map(|c| c.time).min();
            let groups = Arc::new((groups, oldest));
            self.stack_groups
                .borrow_mut()
                .insert(path.to_path_buf(), (key, groups.clone()));
            groups
        });
        let (groups, oldest) = &*groups;
        groups
            .iter()
            .map(|(i, rows)| {
                let lead = &g.commits[rows[0]].id;
                let k = self
                    .chrono_pick
                    .get(lead)
                    .copied()
                    .unwrap_or(0)
                    .min(rows.len() - 1);
                // Whole once its history is read past the row's start.
                let start = slots.starts.get(*i).copied().unwrap_or(f64::MIN);
                let whole = g.end || oldest.is_some_and(|o| (o as f64) < start);
                Face {
                    row: rows[k],
                    count: rows.len(),
                    whole,
                }
            })
            .collect()
    }

    /// Ctrl+wheel on a column side by side: flips the stack at window y
    /// `y` by `dy` px of wheel, a commit a notch.
    pub(in crate::timeline) fn flip_stack(
        &mut self,
        path: &Path,
        y: Pixels,
        dy: f32,
        cx: &mut Context<Self>,
    ) {
        let (Some(row), Some(level)) = (self.stack_at(f32::from(y)), self.table_ruler.level) else {
            return;
        };
        let Some(g) = self.slots.get(path).and_then(|s| s.graph.clone()) else {
            return;
        };
        let slots = self.slots_for(Axis::Table, level);
        let rows: Vec<usize> = (0..g.commits.len())
            .filter(|&r| slots.row_of(moment(&g, r)).is_some_and(|x| same(x, &row)))
            .collect();
        if rows.len() < 2 {
            return;
        }
        let lead = g.commits[rows[0]].id.clone();
        self.flip(&lead, rows.len(), dy, cx);
    }

    /// The table's row of stacks at window y `y`, side by side.
    pub(in crate::timeline) fn stack_at(&self, y: f32) -> Option<SlotRow> {
        let (s, _) = self.scale_on(Axis::Table, crate::motion::now());
        let back = (y - self.table_at - TABLE_HEAD - s.slot / 2.0) as f64 + s.pan;
        self.stack_back(Axis::Table, back / s.slot as f64)
    }

    /// The panel's slot of stacks whose words on the ruler are at `x` px
    /// along its strips, side by side: they start at the slot's middle.
    /// The deepest open slot whose shade on the panel's ruler covers
    /// `x`, from the ruler's left: its head there closes it.
    pub(in crate::timeline) fn band_at(&self, x: f32, depth: Option<u8>) -> Option<SlotRow> {
        let (s, _) = self.scale_on(Axis::Panel, crate::motion::now());
        let slots = s.slots.as_deref()?;
        let (strip, half) = (self.chrono_width, SLOT / 2.0);
        slots
            .opened
            .iter()
            .filter_map(|&o| {
                let newest = slots.rows.get(o + 1)?;
                let oldest = slots.rows.get(slots.last_under(o))?;
                let a = s.row_x(strip, oldest) - half;
                let b = s.row_x(strip, newest) + half;
                (x >= a && x <= b).then_some(slots.rows[o])
            })
            .filter(|r| depth.is_none_or(|d| r.depth == d))
            .max_by_key(|r| r.depth)
    }

    /// The ids of the commits of `path`'s stack at window y `y`, side by
    /// side, newest first.
    pub(in crate::timeline) fn stack_ids(&self, path: &Path, y: f32) -> Option<Vec<String>> {
        let row = self.stack_at(y)?;
        let g = self.slots.get(path)?.graph.as_deref()?;
        let ids: Vec<String> = (0..g.commits.len())
            .filter(|&r| holds(&row, moment(g, r)))
            .map(|r| g.commits[r].id.clone())
            .collect();
        (!ids.is_empty()).then_some(ids)
    }

    /// The table's row of stacks at window y `y`, side by side, when
    /// `path`'s column has a stack in it.
    pub(in crate::timeline) fn stack_here(&self, path: &Path, y: f32) -> Option<SlotRow> {
        let row = self.stack_at(y)?;
        let g = self.slots.get(path)?.graph.as_deref()?;
        (0..g.commits.len())
            .any(|r| holds(&row, moment(g, r)))
            .then_some(row)
    }

    /// The ruler's strip coordinate at window y `y`, logical px.
    pub(super) fn table_x(&self, y: f32) -> f32 {
        self.table_len - (y - self.table_at - TABLE_HEAD)
    }

    /// The wheel on the table's ruler, or Ctrl+wheel on a column: zooms
    /// by `notches` (up zooms in) about the mouse at window y `y`, whose
    /// time stays put.
    pub fn table_zoom(&mut self, notches: f32, y: Pixels, cx: &mut Context<Self>) {
        let len = self.table_len;
        if len <= 0.0 {
            return;
        }
        let x = self.table_x(f32::from(y)).clamp(0.0, len);
        let (s, _) = self.scale_on(Axis::Table, crate::motion::now());
        self.table_pivot = Some((s.time(len, x), crate::motion::now()));
        self.zoom(Axis::Table, notches, x, len, cx);
    }

    /// The wheel on a column: every column scrolls `dy` px through time,
    /// down into the past, gliding.
    pub fn table_scroll(&mut self, dy: f32, cx: &mut Context<Self>) {
        self.seek_oldest = None;
        self.pan_by(Axis::Table, dy, cx);
    }

    /// A drag on a column: every column follows the mouse `dy` px down,
    /// at once.
    pub fn table_drag(&mut self, dy: f32, cx: &mut Context<Self>) {
        self.seek_oldest = None;
        let pan = self.table_ruler.pan - dy as f64;
        self.pan_to(Axis::Table, pan, cx);
    }

    /// Back to the newest commits, gliding: a double click on the health
    /// bar.
    pub fn table_home(&mut self, cx: &mut Context<Self>) {
        let (lo, hi) = self.pan_bounds(Axis::Table);
        let r = &mut self.table_ruler;
        r.glide_from(crate::motion::now(), MORPH);
        r.pan = 0.0f64.clamp(lo, hi);
        self.unhover();
        cx.notify();
    }

    /// Where the table's ruler is in its window: its top, and how tall it
    /// is, logical px.
    /// What is at `x`, `y` px from the panel ruler's left and top, side by
    /// side: a slot's dot on its lane (false), or an open slot's pill
    /// (true), each a button.
    pub(in crate::timeline) fn panel_ruler_hit(&self, x: f32, y: f32) -> Option<(SlotRow, bool)> {
        self.layout(Axis::Panel)?;
        // On a lane, not between two.
        let lane = ((y - LANE_TOP) / LANE).round().max(0.0);
        if (y - (LANE_TOP + lane * LANE)).abs() > PILL / 2.0 + 1.0 {
            return None;
        }
        let lane = lane as u8;
        // A closed row's pill, as the ruler draws it: over its slot.
        let (s, _) = self.scale_on(Axis::Panel, crate::motion::now());
        let slots = s.slots.as_deref()?;
        let (strip, half) = (self.chrono_width, s.slot / 2.0);
        let near = s.rows_near(slots, strip, x - s.slot, x + s.slot);
        if let Some(r) = slots.rows[near].iter().find(|r| {
            let mid = s.row_x(strip, r);
            // One that opens, or one with nothing under it in an open
            // row, whose press folds that row back.
            !r.open
                && (r.opens() || r.depth > 0)
                && r.depth == lane
                && (x - mid).abs() <= half - PILL_IN
        }) {
            return Some((*r, false));
        }
        self.band_at(x, Some(lane)).map(|r| (r, true))
    }

    /// What is at `x` px from the table ruler's left and window y `y`,
    /// side by side: an open row's pill (true), or a row's dot (false).
    pub(in crate::timeline) fn table_ruler_hit(&self, x: f32, y: f32) -> Option<(SlotRow, bool)> {
        self.layout(Axis::Table)?;
        if let Some(r) = self.table_band_at(x, y) {
            return Some((r, true));
        }
        self.stack_at(y)
            .filter(|r| r.opens() || r.depth > 0)
            .map(|r| (r, false))
    }

    /// A press on a ruler's row with nothing under it (one commit, or a
    /// slot that doesn't open): the open row holding it folds back onto
    /// its commit, as a double click on a single commit's card does.
    pub(in crate::timeline) fn fold_parent(
        &mut self,
        a: Axis,
        row: SlotRow,
        cx: &mut Context<Self>,
    ) {
        let (s, _) = self.scale_on(a, crate::motion::now());
        let Some(slots) = s.slots else {
            return;
        };
        let Some(parent) = slots
            .opened
            .iter()
            .map(|&o| slots.rows[o])
            .filter(|p| p.depth < row.depth && holds(p, row.start))
            .max_by_key(|p| p.depth)
        else {
            return;
        };
        // Its commit, newest first across the trees on the ruler.
        let focus = self
            .ruled(a)
            .into_iter()
            .filter_map(|(path, g)| {
                let r = (0..g.commits.len()).find(|&r| holds(&row, moment(g, r)))?;
                Some((path.clone(), g.commits[r].id.clone(), moment(g, r)))
            })
            .max_by(|a, b| a.2.total_cmp(&b.2));
        self.toggle_stack_at(a, parent.level, parent.start, focus, cx);
    }

    /// The open row of stacks whose band on the table's ruler is at `x` px
    /// from the ruler's left and window y `y`: on its bar, or its name at
    /// its head. A click there closes it.
    pub(in crate::timeline) fn table_band_at(&self, x: f32, y: f32) -> Option<SlotRow> {
        let (s, _) = self.scale_on(Axis::Table, crate::motion::now());
        let slots = s.slots.as_deref()?;
        let (len, half) = (self.table_len, s.slot / 2.0);
        let y = y - self.table_at;
        slots
            .opened
            .iter()
            .filter_map(|&o| {
                let r = slots.rows[o];
                let newest = slots.rows.get(o + 1)?;
                let oldest = slots.rows.get(slots.last_under(o))?;
                let (top, bottom) = (s.row_y(len, newest) - half, s.row_y(len, oldest) + half);
                if !(top..bottom).contains(&y) {
                    return None;
                }
                let d = r.depth as f32;
                let bar =
                    (BAND_LEFT + d * BAND_INDENT..BAND_LEFT + (d + 1.0) * BAND_INDENT).contains(&x);
                let name = (y - band_name_y(top, r.depth)).abs() < 8.0;
                (bar || name).then_some(r)
            })
            .max_by_key(|r| r.depth)
    }

    pub(in crate::timeline) fn place_table(&mut self, top: f32, height: f32) {
        self.table_at = top;
        self.table_len = (height - TABLE_HEAD).max(0.0);
    }
}
