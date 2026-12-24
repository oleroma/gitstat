//! What moves in the trees by itself: new commits landing, the glow on the
//! ones not seen yet, and the glide to one commit.

use super::*;
use crate::motion::{Size, landed};

/// How long a halo takes to come, or to go once its dot was rested on.
const HALO: Duration = Duration::from_millis(140);
/// How strong a halo is over the tree, and how far it reaches past its dot.
const HALO_ALPHA: f32 = 0.28;
const HALO_REACH: f32 = 2.5;
/// A landing's ring runs out from its dot this far.
const RING_REACH: f32 = 6.0;
const RING_ALPHA: f32 = 0.8;
const RING_WIDTH: f32 = 1.5;
/// New commits are looked for this far down a tree.
const NEW_ROWS: usize = 256;

/// The commits not seen yet, for the trees to put a halo on.
#[derive(Default)]
pub(super) struct Unseen {
    ids: Arc<HashSet<String>>,
    /// The ones the mouse rested on, seen since.
    rested: HashSet<String>,
    /// Halos on their way in or out.
    moving: HashMap<String, Spring>,
    /// What `ids` was read from: the fleet's state, and since when.
    of: Option<(Arc<crate::fleet::Fleet>, i64)>,
    looked_from: i64,
}

/// The halos of one tree, as strong as they are now.
#[derive(Clone, Default)]
pub(super) struct Halos {
    ids: Arc<HashSet<String>>,
    moving: Vec<(String, f32)>,
}

impl Halos {
    fn of(&self, id: &str) -> f32 {
        match self.moving.iter().find(|(m, _)| m == id) {
            Some((_, k)) => *k,
            None if self.ids.contains(id) => 1.0,
            None => 0.0,
        }
    }
}

impl Unseen {
    /// Takes in what `fleet` says is new; with `eased` the halos that
    /// differ come and go, else they are there.
    fn read(&mut self, fleet: &Arc<crate::fleet::Fleet>, eased: bool, now: Instant) {
        let current =
            |(f, from): &(Arc<_>, i64)| Arc::ptr_eq(f, fleet) && *from == self.looked_from;
        if self.of.as_ref().is_some_and(current) {
            return;
        }
        let news = &fleet.digest(self.looked_from).unseen;
        self.rested.retain(|id| news.contains(id));
        let ids: HashSet<String> = news.difference(&self.rested).cloned().collect();
        self.of = Some((fleet.clone(), self.looked_from));
        if ids == *self.ids {
            return;
        }
        let was = std::mem::replace(&mut self.ids, Arc::new(ids));
        if !eased {
            self.moving.clear();
            return;
        }
        let ids = self.ids.clone();
        for id in was.symmetric_difference(&ids) {
            self.ease(id, now);
        }
    }

    /// `id`'s halo goes to what `ids` says of it.
    fn ease(&mut self, id: &str, now: Instant) {
        let to = if self.ids.contains(id) { 1.0 } else { 0.0 };
        self.moving
            .entry(id.to_string())
            .or_insert_with(|| Spring::at_rest(1.0 - to))
            .go(to, HALO, motion::STRENGTH_EPS, now);
        self.moving
            .retain(|_, s| s.shown(now, motion::STRENGTH_EPS).1);
    }

    fn rest_on(&mut self, id: String, now: Instant) -> bool {
        if !self.ids.contains(&id) {
            return false;
        }
        Arc::make_mut(&mut self.ids).remove(&id);
        self.ease(&id, now);
        self.rested.insert(id)
    }

    fn halos(&self, now: Instant) -> (Halos, bool) {
        let shown = |s: &Spring| s.shown(now, motion::STRENGTH_EPS);
        let moving: Vec<(String, (f32, bool))> = self
            .moving
            .iter()
            .map(|(id, s)| (id.clone(), shown(s)))
            .filter(|(_, (_, moving))| *moving)
            .collect();
        let going = !moving.is_empty();
        let halos = Halos {
            ids: self.ids.clone(),
            moving: moving.into_iter().map(|(id, (k, _))| (id, k)).collect(),
        };
        (halos, going)
    }
}

/// How a dot is drawn besides its own shape: its halo, and the ring that
/// runs out from it as it lands. Over the tree, so a flip that draws the
/// tree itself can leave them to the views.
pub(super) fn glow(
    window: &mut Window,
    center: (f32, f32),
    r: f32,
    color: Hsla,
    (halo, ring): (f32, Option<f32>),
) {
    if halo > 0.0 {
        let color = color.opacity(HALO_ALPHA * halo);
        let edge = (HALO_REACH, color, false);
        ink::circle(window, center, r + HALO_REACH, None, Some(edge));
    }
    if let Some(t) = ring.filter(|t| *t < 1.0) {
        let out = r + RING_REACH * t;
        let color = color.opacity(RING_ALPHA * (1.0 - t));
        ink::circle(window, center, out, None, Some((RING_WIDTH, color, false)));
    }
}

impl Grow {
    /// How far a new commit's dot has come: 1 for every other.
    pub(super) fn born(&self, row: usize) -> f32 {
        self.size(row).map_or(1.0, |s| s.dot)
    }

    fn size(&self, row: usize) -> Option<Size> {
        self.born.iter().find(|(r, _)| *r == row).map(|(_, s)| *s)
    }

    /// The halo and the landing's ring of the commit `id` at `row`.
    pub(super) fn glow(&self, row: usize, id: &str) -> (f32, Option<f32>) {
        let size = self.size(row);
        let born = size.map_or(1.0, |s| s.dot);
        (self.halos.of(id) * born, size.and_then(|s| s.ring))
    }

    /// Without the landings' rings.
    pub(super) fn quiet(mut self) -> Self {
        self.born.iter_mut().for_each(|(_, s)| s.ring = None);
        self
    }
}

impl Timelines {
    /// What a tree's dots add to their hover size: the new ones' growing,
    /// and halos.
    pub(super) fn liven(&self, path: &Path, grow: &mut Grow, now: Instant) {
        let (halos, fading) = self.unseen.halos(now);
        grow.halos = halos;
        grow.going |= fading;
        let Some(slot) = self.slots.get(path) else {
            return;
        };
        grow.going |= slot.landing.moving(now);
        let Some(g) = &slot.graph else { return };
        let row = |id: &str| g.commits.iter().take(NEW_ROWS).position(|c| c.id == id);
        grow.born = slot
            .landing
            .born(now)
            .filter_map(|(id, size)| Some((row(id)?, size)))
            .collect();
    }

    /// What is moving by itself in the trees.
    pub(super) fn alive(&self, now: Instant) -> bool {
        self.slots.values().any(|s| s.landing.moving(now)) || self.unseen.halos(now).1
    }

    /// `new` is about to take the place of `path`'s tree: what is new lands.
    pub(super) fn land_new(&mut self, path: &Path, new: &RepoGraph, now: Instant) {
        if self.dragging() {
            return;
        }
        // Opened into time, its commits glide to their times instead.
        let timed = self.chrono_open(path) || self.chrono_shown(path, now).0 > 0.0;
        let table_timed = self.table_on() || self.table_shown(now).0 > 0.0;
        let Some(slot) = self.slots.get_mut(path) else {
            return;
        };
        let Some(old) = &slot.graph else { return };
        let home = !timed && (slot.scroll / STEP - old.home()).abs() < 1e-3;
        let top_home = !table_timed && slot.top < 1e-3;
        let (rows, ids) = landed(&old.commits, &new.commits, |c| &c.id).unwrap_or_default();
        // The reload ends a glide under way: what is left of it goes on in
        // the landing.
        let left = (slot.shown_scroll(now).0 - slot.scroll) / STEP;
        let top_left = slot.shown_top(now).0 - slot.top;
        let by = |timed: bool, home: bool, left: f32| match (timed, home) {
            (true, _) => 0.0,
            (false, true) => left + rows,
            (false, false) => left,
        };
        slot.landing.slide(
            (by(timed, home, left), by(table_timed, top_home, top_left)),
            now,
        );
        if home || top_home || timed || table_timed {
            let wait = match timed || table_timed {
                true => chrono::MORPH,
                false => Duration::ZERO,
            };
            slot.landing.grow(ids, wait, now);
        }
    }

    /// `path` has uncommitted changes now, or none any more: the tree at
    /// home is a step from where it was. It stays there while its history
    /// is read again (a commit lands right where the changes were), and
    /// glides home from there.
    pub(super) fn note_dirty(&mut self, statuses: &[RepoStatus], cx: &App) {
        let now = motion::now();
        // Never under a drag, nor a flip.
        let still = !crate::flip::running(cx) && !self.dragging();
        let table_timed = self.table_on() || self.table_shown(now).0 > 0.0;
        for s in statuses {
            let timed = self.chrono_shown(&s.path, now).0 > 0.0;
            let Some(slot) = self.slots.get_mut(&s.path) else {
                continue;
            };
            let was = slot.dirty.replace(s.dirty);
            let first = slot.graph.as_ref().is_some_and(|g| g.head_row == Some(0));
            if first && still && was.is_some_and(|was| was != s.dirty) {
                let step = if s.dirty { 1.0 } else { -1.0 };
                let by = |home: bool| if home { step } else { 0.0 };
                slot.landing.hold((
                    by(!timed && slot.scroll == 0.0),
                    by(!table_timed && slot.top < 1e-3),
                ));
            }
            if !slot.loading {
                slot.landing.slide((0.0, 0.0), now);
            }
        }
    }

    /// The commits that came since the last look, as the fleet knows them
    /// now. Not during a flip, whose two windows are to agree: after.
    pub(super) fn read_unseen(&mut self, state: &Entity<AppState>, cx: &mut Context<Self>) {
        if !crate::flip::running(cx) {
            let fleet = state.read(cx).fleet.clone();
            self.unseen.read(&fleet, true, motion::now());
            return;
        }
        if std::mem::replace(&mut self.unseen_waits, true) {
            return;
        }
        let (this, state) = (cx.weak_entity(), state.clone());
        cx.defer(move |cx| {
            crate::flip::when_still(cx, move |cx| {
                this.update(cx, |this, cx| {
                    this.unseen_waits = false;
                    this.read_unseen(&state, cx);
                    cx.notify();
                })
                .ok();
            });
        });
    }

    /// A view opened, at `at`, with none open before: what came since the
    /// look before it is what glows.
    pub fn looked_from(&mut self, at: i64, cx: &mut Context<Self>) {
        self.unseen.looked_from = at;
        let fleet = self.state.read(cx).fleet.clone();
        self.unseen.read(&fleet, false, motion::now());
        cx.notify();
    }

    /// The mouse rested on the hovered dot: its commit is seen. True when
    /// it wasn't.
    pub(super) fn rested(&mut self) -> bool {
        let Some(Hover {
            repo,
            dot: Dot::Commit(row),
            ..
        }) = &self.hover
        else {
            return false;
        };
        self.commit_id(repo, *row)
            .is_some_and(|id| self.unseen.rest_on(id, motion::now()))
    }

    /// Glides `path`'s tree to the commit `id`, in the panel and in the big
    /// window: to the middle of its strip, near the top of its column, and
    /// in time to where its ruler shows it. History not read yet is read
    /// up to there first.
    pub fn glide_to_commit(&mut self, path: &Path, id: &str, cx: &mut Context<Self>) {
        self.seek_commit = None;
        let Some(slot) = self.slots.get(path) else {
            return;
        };
        let row = slot
            .graph
            .as_ref()
            .and_then(|g| g.commits.iter().position(|c| c.id == id));
        let Some((g, row)) = slot.graph.clone().zip(row) else {
            if slot.graph.as_ref().is_none_or(|g| !g.end) {
                self.seek_commit = Some((path.to_path_buf(), id.to_string()));
                self.load_more(path, cx);
            }
            return;
        };
        self.strip_to(path, row, cx);
        let time = chrono::moment(&g, row);
        if self.chrono_open(path) {
            self.pan_to_time(Axis::Panel, time, cx);
        }
        if self.table_on() {
            self.pan_to_time(Axis::Table, time, cx);
            return;
        }
        self.column_to(path, &g, id, cx);
    }

    /// Opens `path`'s row into its chronology, or closes it.
    pub fn unfold(&mut self, path: &Path, open: bool, cx: &mut Context<Self>) {
        if self.chrono_open(path) != open {
            self.toggle_chrono(path, self.chrono_width, cx);
        }
    }

    /// `path`'s tree has more of its history: on to the commit it was asked
    /// to glide to, if it was.
    pub(super) fn go_on_seeking(&mut self, path: &Path, cx: &mut Context<Self>) {
        if let Some((repo, id)) = self.seek_commit.clone()
            && repo == path
        {
            self.glide_to_commit(&repo, &id, cx);
        }
    }
}
