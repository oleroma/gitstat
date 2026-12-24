//! Opening the chronology, its layout, zoom, pan and drag.

use super::*;

/// Px into the past the ruler still counts as at its newest end.
const HOME_SLACK: f64 = 1.0;

/// What a ruler showed before the trees on it changed: its slots, and the
/// time in the middle of its strip.
pub(in crate::timeline) struct Before {
    slots: Option<Arc<Slots>>,
    mid: f64,
}

impl Timelines {
    /// How far `path`'s row is open into its chronology at `now`, and
    /// whether it is on its way.
    pub(in crate::timeline) fn chrono_shown(&self, path: &Path, now: Instant) -> (f32, bool) {
        self.chrono.get(path).map_or((0.0, false), |c| c.shown(now))
    }

    pub(in crate::timeline) fn chrono_moving(&self, now: Instant) -> bool {
        let ruler =
            |r: &Ruler| r.shown(now).1 || r.shift.as_ref().is_some_and(|s| s.morph.shown(now).1);
        self.chrono.values().any(|c| c.shown(now).1)
            || ruler(&self.ruler)
            || ruler(&self.table_ruler)
            || self.table_chrono.shown(now).1
    }

    pub(in crate::timeline) fn ruler_of(&self, a: Axis) -> &Ruler {
        match a {
            Axis::Panel => &self.ruler,
            Axis::Table => &self.table_ruler,
        }
    }

    pub(super) fn ruler_mut(&mut self, a: Axis) -> &mut Ruler {
        match a {
            Axis::Panel => &mut self.ruler,
            Axis::Table => &mut self.table_ruler,
        }
    }

    /// How long the ruler's strip is, logical px: the panel's rows' width,
    /// or the table's height under the columns' headers.
    pub(in crate::timeline) fn length(&self, a: Axis) -> f32 {
        match a {
            Axis::Panel => self.chrono_width,
            Axis::Table => self.table_len,
        }
    }

    /// The trees laid out on the ruler: the panel's rows open into their
    /// chronology, or every column of the table.
    pub(super) fn ruled(&self, a: Axis) -> Vec<(&PathBuf, &RepoGraph)> {
        let mut out: Vec<(&PathBuf, &RepoGraph)> = match a {
            Axis::Panel => {
                // The last rows to close keep the ruler while they do.
                let any = self.chrono.values().any(|c| c.open);
                self.chrono
                    .iter()
                    .filter(|(p, c)| c.open || (!any && self.chrono_leaving.contains(p)))
                    .filter_map(|(p, _)| Some((p, self.slots.get(p)?.graph.as_deref()?)))
                    .collect()
            }
            Axis::Table => self
                .slots
                .iter()
                .filter_map(|(p, s)| Some((p, s.graph.as_deref()?)))
                .collect(),
        };
        // In one order, for the layouts' keys.
        out.sort_by(|a, b| a.0.cmp(b.0));
        out
    }

    /// The ruler as it shows now: side by side in slots, and on
    /// its way from one layout to another.
    pub(in crate::timeline) fn scale(&self, now: Instant) -> (Scale, bool) {
        self.scale_on(Axis::Panel, now)
    }

    pub(in crate::timeline) fn scale_on(&self, a: Axis, now: Instant) -> (Scale, bool) {
        let r = self.ruler_of(a);
        let (mut s, moving) = r.shown(now);
        s.slots = r.level.map(|l| self.slots_for(a, l));
        let mut shifting = false;
        if let Some(sh) = &r.shift {
            let (e, going) = sh.morph.shown(now);
            shifting = going;
            if e < 1.0 {
                s.was = Some(Was {
                    slots: sh.from.clone(),
                    pan: sh.pan,
                    e,
                });
            }
        }
        (s, moving || shifting)
    }

    /// The slots of the ruled trees' commits at `level`, kept until their
    /// history changes.
    pub(super) fn slots_for(&self, a: Axis, level: Level) -> Arc<Slots> {
        let rows = self.ruled(a);
        let layouts = match a {
            Axis::Panel => &self.chrono_layouts,
            Axis::Table => &self.table_layouts,
        };
        let mut key: Vec<(usize, i64)> = rows
            .iter()
            .map(|(_, g)| (g.commits.len(), g.commits.first().map_or(0, |c| c.time)))
            .collect();
        // The stacks open change it too.
        key.push((self.stacks_of(a).1 as usize, 0));
        if let Some((k, s)) = layouts.borrow().get(&level)
            && *k == key
        {
            return s.clone();
        }
        let mut moments: Vec<f64> = rows
            .iter()
            .flat_map(|(_, g)| (0..g.commits.len()).map(|r| moment(g, r)))
            .collect();
        moments.sort_by(|a, b| b.total_cmp(a));
        let mut out = Vec::new();
        self.stack_rows(a, level, &moments, 0, &mut out);
        // The rows holding commits, oldest first.
        let mut leaves: Vec<(f64, usize)> = out
            .iter()
            .enumerate()
            .filter(|(_, r)| !r.open)
            .map(|(k, r)| (r.start, k))
            .collect();
        leaves.sort_by(|a, b| a.0.total_cmp(&b.0));
        leaves.dedup_by(|a, b| a.0 == b.0);
        // An open slot takes no place of its own: its slots lie side by
        // side in its stead, between its neighbours.
        let mut backs = Vec::with_capacity(out.len());
        let mut back = 0.0;
        for r in &out {
            backs.push(back);
            if !r.open {
                back += 1.0;
            }
        }
        let s = Arc::new(Slots {
            level,
            starts: leaves.iter().map(|l| l.0).collect(),
            at: leaves.iter().map(|l| backs[l.1]).collect(),
            opened: (0..out.len()).filter(|&k| out[k].open).collect(),
            backs,
            leaf: leaves.iter().map(|l| l.1).collect(),
            place: out
                .iter()
                .enumerate()
                .map(|(k, r)| ((r.level, r.start.to_bits()), k))
                .collect(),
            rows: out,
        });
        layouts.borrow_mut().insert(level, (key, s.clone()));
        s
    }

    /// The layout: in time (None), or in slots at a level; changed about
    /// `x` px along a strip `right` px long, where what shows stays put.
    pub(super) fn lay_out(
        &mut self,
        a: Axis,
        to: Option<Level>,
        x: f32,
        right: f32,
        cx: &mut Context<Self>,
    ) {
        if self.ruler_of(a).level == to {
            return;
        }
        let now = crate::motion::now();
        let (shown, _) = self.scale_on(a, now);
        let time = shown.time(right, x);
        let slots = to.map(|l| self.slots_for(a, l));
        let was = shown.slots.clone();
        let r = self.ruler_mut(a);
        r.settle(now);
        let from = (was, r.pan);
        r.level = to;
        if let Some(l) = to {
            r.side = l;
        }
        let mut new = r.at(r.spp, 0.0);
        new.slots = slots;
        r.pan = (x - new.x(right, time)) as f64;
        r.shift = Some(Shift {
            from: from.0,
            pan: from.1,
            morph: Chrono {
                open: true,
                from: 0.0,
                start: now,
                over: MORPH,
            },
        });
        match a {
            Axis::Panel => self.ruler_pivot = None,
            Axis::Table => {
                self.table_pivot = None;
                // A commit opened in time would lie over the stacks.
                self.close_all(MORPH, cx);
            }
        }
        self.maxed = None;
        self.chrono_more(a, cx);
        self.unhover();
        cx.notify();
    }

    /// The strip laid out in time, or side by side, at the level it had
    /// there: the ruler's toggle, about the middle of the strip.
    pub(in crate::timeline) fn toggle_side(&mut self, a: Axis, cx: &mut Context<Self>) {
        let r = self.ruler_of(a);
        let to = match r.level {
            Some(_) => None,
            None => Some(r.side),
        };
        self.set_layout(a, to, cx);
    }

    /// The strip laid out in time, or in slots at `level`, from the ruler's
    /// buttons: about the middle of the strip.
    pub(in crate::timeline) fn set_layout(
        &mut self,
        a: Axis,
        to: Option<Level>,
        cx: &mut Context<Self>,
    ) {
        let width = self.length(a);
        if width > 0.0 {
            self.lay_out(a, to, width / 2.0, width, cx);
        }
    }

    /// The layout the strip has, or goes to.
    pub(in crate::timeline) fn layout(&self, a: Axis) -> Option<Level> {
        self.ruler_of(a).level
    }

    /// Whether `path`'s row is open, or opening.
    pub(in crate::timeline) fn chrono_open(&self, path: &Path) -> bool {
        self.chrono.get(path).is_some_and(|c| c.open)
    }

    /// The newest commit among the trees on axis `a`'s ruler.
    fn newest_on(&self, a: Axis) -> Option<i64> {
        self.ruled(a)
            .into_iter()
            .filter_map(|(_, g)| newest(g))
            .max()
    }

    /// What axis `a`'s ruler shows, before the trees on it change.
    pub(in crate::timeline) fn before(&self, a: Axis) -> Before {
        let (shown, _) = self.scale_on(a, crate::motion::now());
        let right = self.length(a);
        Before {
            mid: shown.time(right, right / 2.0),
            slots: shown.slots,
        }
    }

    /// The trees on axis `a`'s ruler changed (a row opened or closed, or
    /// new history came in): it goes on to them from what it showed
    /// (`was`), gliding. At its newest end it follows the newest commit;
    /// scrolled into the past, what is in the middle stays there.
    pub(in crate::timeline) fn follow(&mut self, a: Axis, was: Before) {
        let Some(top) = self.newest_on(a).map(|t| t as f64) else {
            return;
        };
        let now = crate::motion::now();
        let new = self.ruler_of(a).level.map(|l| self.slots_for(a, l));
        let r = self.ruler_mut(a);
        let pan = r.pan;
        let home = r.pan <= HOME_SLACK;
        if (top - r.anchor).abs() > 0.5 {
            match (r.level, home) {
                // Side by side nothing is placed by it.
                (Some(_), _) => r.anchor = top,
                (None, true) => {
                    r.glide_from(now, MORPH);
                    r.anchor = top;
                }
                (None, false) => r.anchor_at(top),
            }
        }
        let shifting = r.shift.as_ref().is_some_and(|s| s.morph.shown(now).1);
        if let (Some(old), Some(new)) = (was.slots, new)
            && old != new
            && !shifting
        {
            r.settle(now);
            let from = r.pan;
            if !home && let (Some(a), Some(b)) = (old.row_of(was.mid), new.row_of(was.mid)) {
                r.pan += (new.place_of(b) as f64 - old.place_of(a) as f64) * r.slot as f64;
            }
            r.shift = Some(Shift {
                from: Some(old),
                pan: from,
                morph: Chrono {
                    open: true,
                    from: 0.0,
                    start: now,
                    over: MORPH,
                },
            });
        }
        let (lo, hi) = self.pan_bounds(a);
        let r = self.ruler_mut(a);
        r.pan = r.pan.clamp(lo, hi);
        let moved = r.pan - pan;
        // A drag under way goes on from there.
        if let (Axis::Panel, Some(press)) = (a, &mut self.chrono_press) {
            press.pan += moved;
        }
    }

    /// Opens `path`'s row into its chronology, or closes it. `width` is
    /// its strip's, logical px: opened alone, its newest commits fill it.
    pub(in crate::timeline) fn toggle_chrono(
        &mut self,
        path: &Path,
        width: f32,
        cx: &mut Context<Self>,
    ) {
        let now = crate::motion::now();
        self.chrono_width = width;
        let was = self.before(Axis::Panel);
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
        if !open && !self.chrono.values().any(|c| c.open) {
            self.chrono_leaving = vec![path.to_path_buf()];
        }
        if self.maxed.as_ref().is_some_and(|m| m.path == path) {
            self.maxed = None;
        }
        // Opened again on its way shut, it goes back the way it came.
        if open && was_alone && from <= 0.0 {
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
                    spp: (span / room).clamp(self.ruler.min_spp(), MAX_SPP),
                    pan: 0.0,
                    anchor: top as f64,
                    glide: None,
                    pivot: None,
                    shift: None,
                    ..self.ruler.clone()
                };
            }
            self.open_month(Axis::Panel, true);
        } else {
            self.open_month(Axis::Panel, false);
            self.follow(Axis::Panel, was);
        }
        if open {
            self.chrono_more(Axis::Panel, cx);
        }
        self.unhover();
        cx.notify();
    }

    /// The rows left open, and the ones the flip closed, open as the panel
    /// opens: at once, as they were.
    pub(in crate::timeline) fn chrono_resume(&mut self) {
        let now = crate::motion::now();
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
    }

    /// Every open row closes, the way a double click closes it, all the
    /// way in `over` at most: true when any was open. They open again
    /// when the panel next opens.
    pub(in crate::timeline) fn close_chrono(&mut self, over: Duration) -> bool {
        let now = crate::motion::now();
        let mut any = false;
        if self.chrono.values().any(|c| c.open) {
            self.maxed = None;
            self.chrono_leaving.clear();
        }
        for (p, c) in self.chrono.iter_mut().filter(|(_, c)| c.open) {
            self.chrono_parked.push(p.clone());
            self.chrono_leaving.push(p.clone());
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
        self.zoom(Axis::Panel, notches, x, width, cx);
    }

    /// Zooms the ruler by `notches` about the commit made at `time` (the
    /// wheel on a tree: the one its nearest stack's card shows), which
    /// stays exactly where it is. Off the strip, the point at its card,
    /// `home` px from the strip's left end, stays put instead: zoomed out,
    /// the commit comes in towards its card, and from where it shows on,
    /// stays put itself.
    pub(in crate::timeline) fn zoom_about(
        &mut self,
        notches: f32,
        time: f64,
        home: f32,
        cx: &mut Context<Self>,
    ) {
        let width = self.chrono_width;
        if width <= 0.0 {
            return;
        }
        let now = crate::motion::now();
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
        self.zoom(Axis::Panel, notches, x, width, cx);
    }

    /// Ctrl+wheel on a dot: zooms about its commit, at `time` (its
    /// moment), which stays exactly where it is; held while the wheel
    /// turns.
    pub(in crate::timeline) fn zoom_on(&mut self, notches: f32, time: f64, cx: &mut Context<Self>) {
        let width = self.chrono_width;
        if width <= 0.0 {
            return;
        }
        let now = crate::motion::now();
        self.ruler_pivot = Some((time, now));
        let (at, _) = self.scale(now);
        self.zoom(Axis::Panel, notches, at.x(width, time), width, cx);
    }

    /// Zooms the ruler by `notches` of the wheel (up zooms in), keeping the
    /// time at `x` (px from the left end of a strip `right` px long) put.
    pub(in crate::timeline) fn zoom(
        &mut self,
        a: Axis,
        notches: f32,
        x: f32,
        right: f32,
        cx: &mut Context<Self>,
    ) {
        let now = crate::motion::now();
        match a {
            Axis::Panel => self.chrono_width = right,
            Axis::Table => self.table_len = right,
        }
        let r = self.ruler_of(a).clone();
        // Not while the layout changes: one notch, one step.
        if r.shift.as_ref().is_some_and(|s| s.morph.shown(now).1) {
            return;
        }
        if r.level.is_some() {
            // Side by side the wheel only scrolls: the level changes by its
            // buttons alone.
            let by = match a {
                Axis::Panel => notches * STEP * 3.0,
                Axis::Table => -notches * super::super::column::ROW,
            };
            self.pan_by(a, by, cx);
            return;
        }
        let to = (r.spp / ZOOM_STEP.powf(notches)).clamp(r.min_spp(), MAX_SPP);
        let mut to = snap(r.spp, to, (right - 2.0 * PAD).max(STEP));
        if to > r.spp {
            // Zoomed out no further than the whole history across the strip.
            to = to.min(self.max_spp(a, right).max(r.spp));
        }
        if (to - r.spp).abs() < f32::EPSILON {
            // The deepest zoom (a second a slot) or the widest: it stays.
            return;
        }
        // The time shown at `x` now stays there, through the glide and
        // after: past the newest end too, rather than move.
        let (shown, _) = self.scale_on(a, now);
        let time = shown.time(right, x);
        let new = r.at(to, 0.0);
        {
            let r = self.ruler_mut(a);
            r.glide_from(now, ZOOM_GLIDE);
            r.pivot = Some(Pivot { time, x, right });
            r.spp = to;
            r.pan = (x - new.x(right, time)) as f64;
        }
        let (_, hi) = self.pan_bounds(a);
        let r = self.ruler_mut(a);
        if r.pan > hi {
            // Kept from going past the first commit: the pan glides there
            // with the zoom, rather than the pivot holding still and the
            // strip jumping back when it lands.
            r.pan = hi;
            r.pivot = None;
        }
        self.chrono_more(a, cx);
        self.unhover();
        cx.notify();
    }

    /// The pan the ruler may have: the ruled trees' newest commit kept in
    /// view on its left, and their oldest commit read so far on its right,
    /// so the strip never shows time before a repo's first commit (older
    /// history loads as that end comes near, and the bound moves with it).
    /// Past the newest end only as far as a zoom has already left it.
    pub(super) fn pan_bounds(&self, a: Axis) -> (f64, f64) {
        let right = self.length(a);
        let mut top = None::<f64>;
        let mut oldest = None::<f64>;
        for (_, g) in self.ruled(a) {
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
        let r = self.ruler_of(a);
        let mut at = r.at(r.spp, 0.0);
        at.slots = r.level.map(|l| self.slots_for(a, l));
        let floor = r.pan.min(0.0);
        let lo = top.map_or(floor, |n| floor.max((PAD - at.x(right, n)) as f64));
        let hi = oldest.map_or(f64::INFINITY, |o| {
            ((right - PAD - at.x(right, o)) as f64).max(lo)
        });
        (lo, hi)
    }

    /// The widest zoom, seconds per px, on a strip `right` px long: once
    /// the ruled trees' whole history is loaded, all of it from their
    /// first commit to their newest fits the strip, and no wider.
    pub(super) fn max_spp(&self, a: Axis, right: f32) -> f32 {
        let min = self.ruler_of(a).min_spp();
        let mut span = None::<(i64, i64)>;
        for (_, g) in self.ruled(a) {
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
            ((hi - lo) as f32 / (right - 2.0 * PAD).max(STEP)).clamp(min, MAX_SPP)
        })
    }

    /// Pans the ruler to `pan` px into the past, at once (a drag).
    pub(in crate::timeline) fn pan_to(&mut self, a: Axis, pan: f64, cx: &mut Context<Self>) {
        self.seek_oldest = None;
        let now = crate::motion::now();
        let (lo, hi) = self.pan_bounds(a);
        let r = self.ruler_mut(a);
        let (shown, gliding) = r.shown(now);
        if gliding {
            // Whatever glides finishes where it shows now.
            r.spp = shown.spp;
            r.anchor = shown.anchor;
            r.glide = None;
        }
        r.pan = pan.clamp(lo, hi);
        // Not held by a zoom's pivot any more.
        r.pivot = None;
        self.chrono_more(a, cx);
        self.unhover();
        cx.notify();
    }

    /// The panel ruler's lanes that have a button, side by side: each
    /// lane's depth, its level, and whether every slot on it is open.
    pub(in crate::timeline) fn lane_buttons(&self, now: Instant) -> Vec<(u8, Level, bool)> {
        let (s, _) = self.scale_on(Axis::Panel, now);
        let Some(slots) = s.slots.as_deref() else {
            return Vec::new();
        };
        let mut out: Vec<(u8, Level, bool)> = Vec::new();
        for r in slots.rows.iter().filter(|r| r.opens()) {
            match out.iter_mut().find(|o| o.0 == r.depth) {
                Some(o) => o.2 &= r.open,
                None => out.push((r.depth, r.level, r.open)),
            }
        }
        out.sort_by_key(|o| o.0);
        out
    }

    /// A lane's button: every slot at `level` that opens opens, or, when
    /// all are open, every one folds back. What is in the middle of the
    /// strip stays there.
    pub(in crate::timeline) fn toggle_lane(
        &mut self,
        a: Axis,
        level: Level,
        cx: &mut Context<Self>,
    ) {
        let Some(base) = self.ruler_of(a).level else {
            return;
        };
        let now = crate::motion::now();
        let (shown, _) = self.scale_on(a, now);
        let Some(old) = shown.slots.clone() else {
            return;
        };
        let rows: Vec<SlotRow> = old
            .rows
            .iter()
            .filter(|r| r.level == level && r.opens())
            .copied()
            .collect();
        if rows.is_empty() {
            return;
        }
        let open = rows.iter().any(|r| !r.open);
        let right = self.length(a);
        let mid = shown.time(right, right / 2.0);
        let (stacks, changes) = match a {
            Axis::Panel => (&mut self.panel_stacks, &mut self.panel_stacks_gen),
            Axis::Table => (&mut self.table_stacks, &mut self.table_stacks_gen),
        };
        for r in rows.iter().filter(|r| r.open != open) {
            let key = (r.level, r.start as i64);
            if open {
                stacks.insert(key);
            } else {
                stacks.remove(&key);
                stacks.retain(|&(l, t)| !((l as u8) < (level as u8) && holds(r, t as f64)));
            }
        }
        *changes += 1;
        if !open {
            self.stack_trail
                .retain(|t| !(t.0 == a && (t.1.0 as u8) <= (level as u8)));
        }
        let new = self.slots_for(a, base);
        let r = self.ruler_mut(a);
        r.settle(now);
        let pan = r.pan;
        // The slot in the middle keeps its place, or the one it went into.
        if let (Some(from), Some(to)) = (old.row_of(mid).copied(), new.row_of(mid).copied()) {
            let (i, j) = (old.place_of(&from), new.place_of(&to));
            r.pan += (j as f64 - i as f64) * r.slot as f64;
        }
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
        let (lo, hi) = self.pan_bounds(a);
        let r = self.ruler_mut(a);
        r.pan = r.pan.clamp(lo, hi);
        self.chrono_more(a, cx);
        self.unhover();
        cx.notify();
    }

    /// Glides axis `a`'s ruler to its newest end, or to its oldest: then
    /// the trees' history loads to its first commit, the ruler following
    /// each page in, until a pan or a scroll takes over.
    pub(in crate::timeline) fn seek_end(&mut self, a: Axis, oldest: bool, cx: &mut Context<Self>) {
        let now = crate::motion::now();
        let (lo, hi) = self.pan_bounds(a);
        let r = self.ruler_mut(a);
        r.glide_from(now, MORPH);
        r.pivot = None;
        r.pan = if oldest { hi } else { lo };
        self.seek_oldest = None;
        if oldest {
            let more: Vec<PathBuf> = self
                .ruled(a)
                .into_iter()
                .filter(|(_, g)| !g.end)
                .map(|(p, _)| p.clone())
                .collect();
            if !more.is_empty() {
                self.seek_oldest = Some(a);
            }
            for p in more {
                self.load_more(&p, cx);
            }
        }
        self.unhover();
        cx.notify();
    }

    /// Glides axis `a`'s ruler until `time` is at the middle of what it
    /// shows.
    pub(in crate::timeline) fn pan_to_time(&mut self, a: Axis, time: f64, cx: &mut Context<Self>) {
        self.seek_oldest = None;
        let now = crate::motion::now();
        let (lo, hi) = self.pan_bounds(a);
        let right = self.length(a);
        let r = self.ruler_of(a);
        let mut at = r.at(r.spp, 0.0);
        at.slots = r.level.map(|l| self.slots_for(a, l));
        let pan = f64::from(right / 2.0 - at.x(right, time));
        let r = self.ruler_mut(a);
        r.glide_from(now, MORPH);
        r.pivot = None;
        r.pan = pan.clamp(lo, hi);
        self.chrono_more(a, cx);
    }

    /// Pans the ruler by `dx` px into the past, gliding (the wheel).
    pub(in crate::timeline) fn pan_by(&mut self, a: Axis, dx: f32, cx: &mut Context<Self>) {
        self.seek_oldest = None;
        let now = crate::motion::now();
        let (lo, hi) = self.pan_bounds(a);
        let r = self.ruler_mut(a);
        r.glide_from(now, ZOOM_GLIDE);
        r.pan = (r.pan + dx as f64).clamp(lo, hi);
        self.chrono_more(a, cx);
        self.unhover();
        cx.notify();
    }

    /// Loads older history for ruled trees whose loaded commits end within
    /// reach of the strip's left end.
    pub(super) fn chrono_more(&mut self, a: Axis, cx: &mut Context<Self>) {
        let (s, _) = self.scale_on(a, crate::motion::now());
        let width = self.length(a);
        let more: Vec<PathBuf> = self
            .ruled(a)
            .into_iter()
            .filter_map(|(p, g)| {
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
    pub(in crate::timeline) fn chrono_press(&mut self, path: &Path, x: f32) {
        self.chrono_dragged = false;
        self.chrono_press = Some(Press {
            path: path.to_path_buf(),
            x,
            pan: self.ruler.pan,
            moved: false,
        });
    }

    /// The mouse moved to `x` with the button down: past the slop, the
    /// ruler pans with it. True while a drag goes on.
    pub(in crate::timeline) fn chrono_drag(&mut self, x: f32, cx: &mut Context<Self>) -> bool {
        let Some(press) = &mut self.chrono_press else {
            return false;
        };
        if !press.moved && (x - press.x).abs() < SLOP {
            return false;
        }
        press.moved = true;
        let pan = press.pan + (x - press.x) as f64;
        self.pan_to(Axis::Panel, pan, cx);
        true
    }

    /// The button went up: whether the press was a click (it didn't drag).
    pub(in crate::timeline) fn chrono_release(&mut self) -> Option<bool> {
        let p = self.chrono_press.take()?;
        self.chrono_dragged = p.moved;
        Some(!p.moved)
    }

    /// Whether the press going up now dragged the ruler: then it is no
    /// click on what it went down on.
    pub(in crate::timeline) fn chrono_was_drag(&self) -> bool {
        self.chrono_dragging() || self.chrono_dragged
    }

    pub(in crate::timeline) fn chrono_dragging(&self) -> bool {
        self.chrono_press.as_ref().is_some_and(|p| p.moved)
    }
}
