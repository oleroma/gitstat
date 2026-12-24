//! New commits landing on a tree: the tree glides from where it was, and
//! once it is still each new dot grows into its place, one ring running
//! out from the newest.

use super::Spring;
use std::time::{Duration, Instant};

/// A burst of more rows than this doesn't fly past: the tree sets off this
/// many rows away, and no more dots than this grow.
const MOST: usize = 12;
/// How many of the newest commits before the landing are looked for among
/// the new ones.
const KNOWN: usize = 128;
/// The tree's glide.
const SLIDE: Duration = Duration::from_millis(200);
/// Nearer to its place than this, in rows, a tree is at it: a quarter px of
/// the taller ones, a column's.
const EPS: f32 = 0.01;
/// A dot's growing and its ring, together.
const GROW: Duration = Duration::from_millis(420);
/// The same with a flip waiting for it.
const HURRIED: Duration = Duration::from_millis(160);
/// Of that, the share the dot grows in; the ring takes all of it.
const DOT_SHARE: f32 = 0.6;
/// The least time between two rings on one tree.
const RING_EVERY: Duration = Duration::from_millis(600);
/// How many sizes a growing dot and its ring come in: each is a picture of
/// its own.
const SIZES: f32 = 32.0;

/// What a reload of a tree brought in at its top: how many rows further
/// back what was there lies now (fewer than 0 when commits went), and the
/// new commits among them, newest first; no more than [`MOST`] of either.
/// None when nothing moved.
pub fn landed<T>(old: &[T], new: &[T], id: impl Fn(&T) -> &str) -> Option<(f32, Vec<String>)> {
    // The newest that is still there; the ones above it may be rewritten.
    let (was, at) = old.iter().take(8).enumerate().find_map(|(i, o)| {
        let at = new.iter().position(|n| id(n) == id(o))?;
        Some((i, at))
    })?;
    let known: Vec<&str> = old.iter().take(KNOWN).map(&id).collect();
    let fresh = |c: &&T| !known.contains(&id(c));
    // Under it, only up to where both are known: further down it is older
    // history that wasn't read before.
    let both = new.iter().take(KNOWN / 2).rposition(|n| !fresh(&n));
    let upto = both.map_or(at, |b| b.max(at));
    let ids: Vec<String> = new[..upto]
        .iter()
        .filter(fresh)
        .take(MOST)
        .map(|c| id(c).to_string())
        .collect();
    let rows = (at as f32 - was as f32).clamp(-(MOST as f32), MOST as f32);
    (rows != 0.0 || !ids.is_empty()).then_some((rows, ids))
}

/// Where a commit to glide to is in the history read so far.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sought {
    Row(usize),
    /// Not read yet, it may be: further back.
    Further,
    Nowhere,
}

/// How many commits in a row are older than any sought for it not to be
/// further back: they are in order of when they were committed, not made.
const PAST: usize = 64;

/// Looks in `commits`, newest first and all there are at the `end`, for the
/// one `is` tells. Made at `since` or later, it is on no branch any more
/// once all of those are read: it was amended or rebased, or its branch
/// went. Then it is the oldest that `like` tells.
pub fn seek<T>(
    commits: &[T],
    end: bool,
    (since, time): (i64, impl Fn(&T) -> i64),
    is: impl Fn(&T) -> bool,
    like: impl Fn(&T) -> bool,
) -> Sought {
    if let Some(row) = commits.iter().position(is) {
        return Sought::Row(row);
    }
    let last = &commits[commits.len().saturating_sub(PAST)..];
    let past = last.len() == PAST && last.iter().all(|c| time(c) < since);
    if !end && !past {
        return Sought::Further;
    }
    commits
        .iter()
        .rposition(like)
        .map_or(Sought::Nowhere, Sought::Row)
}

/// A new commit's dot.
#[derive(Clone, Debug)]
struct Born {
    id: String,
    /// When it starts to grow, and how long it takes.
    from: Instant,
    over: Duration,
    ring: bool,
}

/// How far a new dot has come.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Size {
    /// 0 to 1, its full size.
    pub dot: f32,
    /// How far its ring has run out, while it has one.
    pub ring: Option<f32>,
}

/// One tree's landings: how far its strip and its column still are from
/// their places, in rows, and its new dots.
#[derive(Clone, Debug)]
pub struct Landing {
    strip: Spring,
    column: Spring,
    /// Of those rows, the ones held until the next [`Landing::slide`].
    held: (f32, f32),
    dots: Vec<Born>,
    rang: Option<Instant>,
}

impl Default for Landing {
    fn default() -> Self {
        Self {
            strip: Spring::at_rest(0.0),
            column: Spring::at_rest(0.0),
            held: (0.0, 0.0),
            dots: Vec::new(),
            rang: None,
        }
    }
}

impl Landing {
    /// What the strip and the column show moved that many `rows` back: they
    /// glide there from where they were, on from a glide under way.
    pub fn slide(&mut self, rows: (f32, f32), now: Instant) {
        let held = std::mem::take(&mut self.held);
        for (spring, by) in [
            (&mut self.strip, rows.0 + held.0),
            (&mut self.column, rows.1 + held.1),
        ] {
            if by != 0.0 {
                spring.push(by, SLIDE, EPS, now);
            }
        }
    }

    /// What they show moved, as in [`Landing::slide`], and is about to move
    /// again: they stay where they were until then.
    pub fn hold(&mut self, rows: (f32, f32)) {
        self.held.0 += rows.0;
        self.held.1 += rows.1;
    }

    /// The commits `ids`, newest first, are new: their dots grow once the
    /// tree is still, and not before `wait` is over.
    pub fn grow(&mut self, ids: Vec<String>, wait: Duration, now: Instant) {
        let still = self.strip.rests_at(EPS, now);
        let still = still.max(self.column.rests_at(EPS, now)).max(now + wait);
        self.dots.retain(|d| now < d.from + d.over);
        // The ones yet to grow wait for the tree again, and leave the ring
        // to the newest.
        for d in self.dots.iter_mut().filter(|d| d.from > now) {
            d.from = still;
            d.ring = false;
        }
        if self.rang.is_some_and(|r| r > now) {
            self.rang = None;
        }
        let rings = !ids.is_empty() && self.rang.is_none_or(|r| still >= r + RING_EVERY);
        if rings {
            self.rang = Some(still);
        }
        let born = ids.into_iter().take(MOST).enumerate().map(|(i, id)| Born {
            id,
            from: still,
            over: GROW,
            ring: rings && i == 0,
        });
        self.dots.extend(born);
    }

    /// How far, in rows, the strip and the column are from their places at
    /// `now`: 0 at rest.
    pub fn slid(&self, now: Instant) -> (f32, f32) {
        (
            self.strip.shown(now, EPS).0 + self.held.0,
            self.column.shown(now, EPS).0 + self.held.1,
        )
    }

    /// The new dots not yet grown at `now`.
    pub fn born(&self, now: Instant) -> impl Iterator<Item = (&str, Size)> {
        self.dots
            .iter()
            .filter(move |d| now < d.from + d.over)
            .map(move |d| {
                let t = now.saturating_duration_since(d.from).as_secs_f32() / d.over.as_secs_f32();
                let out = |t: f32| 1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(3);
                let step = |v: f32| (v * SIZES).round() / SIZES;
                let size = Size {
                    dot: step(out(t / DOT_SHARE)),
                    ring: (d.ring && t > 0.0).then(|| step(out(t))),
                };
                (d.id.as_str(), size)
            })
    }

    pub fn moving(&self, now: Instant) -> bool {
        self.strip.shown(now, EPS).1
            || self.column.shown(now, EPS).1
            || self.dots.iter().any(|d| now < d.from + d.over)
    }

    /// A flip waits: what is held goes home too, and the dots yet to grow, or growing, are quicker about it.
    pub fn hurry(&mut self, now: Instant) {
        self.slide((0.0, 0.0), now);
        for d in self.dots.iter_mut().filter(|d| d.over > HURRIED) {
            let t = now.saturating_duration_since(d.from).as_secs_f32() / d.over.as_secs_f32();
            if (0.0..1.0).contains(&t) && now > d.from {
                d.from = now.checked_sub(HURRIED.mul_f32(t)).unwrap_or(now);
            }
            d.over = HURRIED;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    fn what(old: &[&str], new: &[&str]) -> Option<(f32, Vec<String>)> {
        landed(old, new, |s| s)
    }

    #[test]
    fn a_rewritten_commit_isnt_sought_through_all_of_history() {
        // Commits by when they were made, newest first.
        let times = |n: i64| (0..n).map(|i| 1_000 - i).collect::<Vec<i64>>();
        let find = |commits: &[i64], end, id| {
            seek(
                commits,
                end,
                (900, |c: &i64| *c),
                |c| *c == id,
                |c| *c > 950,
            )
        };
        assert_eq!(find(&times(50), false, 960), Sought::Row(40));
        assert_eq!(find(&times(50), false, 910), Sought::Further);
        // One made long ago among them is no end of what is new.
        let mut rebased = times(80);
        rebased.push(5);
        assert_eq!(find(&rebased, false, -1), Sought::Further);
        // All that is new is read: the oldest new one that is there.
        assert_eq!(find(&times(200), false, -1), Sought::Row(49));
        assert_eq!(find(&[5, 4], true, -1), Sought::Nowhere);
        assert_eq!(find(&[], false, 1), Sought::Further);
    }

    #[test]
    fn what_landed_is_told_from_the_newest_still_there() {
        assert_eq!(what(&["b", "a"], &["b", "a"]), None);
        assert_eq!(
            what(&["b", "a"], &["d", "c", "b", "a"]),
            Some((2.0, vec!["d".into(), "c".into()]))
        );
        // Amended: one new, nothing further back than it was.
        assert_eq!(
            what(&["b", "a"], &["x", "a"]),
            Some((0.0, vec!["x".into()]))
        );
        // Undone.
        assert_eq!(what(&["b", "a"], &["a"]), Some((-1.0, vec![])));
        // On an older branch, under the newest.
        assert_eq!(
            what(&["b", "a"], &["b", "x", "a"]),
            Some((0.0, vec!["x".into()]))
        );
        // Older history read for the first time isn't new, nor is a tree
        // with nothing in common.
        assert_eq!(what(&["b", "a"], &["b", "a", "0"]), None);
        assert_eq!(what(&["b", "a"], &["y", "z"]), None);
        assert_eq!(what(&[], &["a"]), None);
    }

    #[test]
    fn a_burst_is_capped() {
        let names: Vec<String> = (0..300).map(|i| format!("c{i}")).collect();
        let new: Vec<&str> = names.iter().map(String::as_str).collect();
        let (rows, ids) = what(&["c299"], &new).unwrap();
        assert_eq!((rows, ids.len()), (MOST as f32, MOST));
        assert_eq!(ids[0], "c0");
        let t0 = Instant::now();
        let mut l = Landing::default();
        l.slide((rows, 0.0), t0);
        let (strip, column) = l.slid(t0);
        assert!(strip > 9.0 && strip <= MOST as f32);
        assert_eq!(column, 0.0);
    }

    #[test]
    fn dots_grow_only_once_the_tree_is_still() {
        let t0 = Instant::now();
        let mut l = Landing::default();
        l.slide((1.0, 1.0), t0);
        l.grow(vec!["b".into(), "a".into()], ms(0), t0);
        let mut last = 0.0;
        for i in 0..1000 {
            let t = t0 + ms(i);
            for (id, size) in l.born(t) {
                if l.slid(t) != (0.0, 0.0) {
                    assert_eq!(size.dot, 0.0);
                    assert_eq!(size.ring, None);
                }
                if id == "b" {
                    assert!(size.dot >= last);
                    last = size.dot;
                } else {
                    assert_eq!(size.ring, None);
                }
            }
        }
        assert_eq!(last, 1.0);
        assert!(!l.moving(t0 + ms(1000)));
        assert_eq!(l.born(t0 + ms(1000)).count(), 0);
    }

    #[test]
    fn a_landing_during_one_joins_it() {
        let t0 = Instant::now();
        let mut l = Landing::default();
        l.slide((1.0, 1.0), t0);
        l.grow(vec!["a".into()], ms(0), t0);
        let t = t0 + ms(40);
        let was = l.slid(t).0;
        l.slide((1.0, 1.0), t);
        l.grow(vec!["b".into()], ms(0), t);
        assert!((l.slid(t).0 - was - 1.0).abs() < 1e-3);
        // Both still to grow, the newest alone with a ring.
        let still = t + ms(400);
        let born: Vec<(String, bool)> = l
            .born(still)
            .map(|(id, s)| (id.to_string(), s.ring.is_some()))
            .collect();
        assert_eq!(born, [("a".to_string(), false), ("b".to_string(), true)]);
        // The next right after grows without one.
        l.grow(vec!["c".into()], ms(0), still);
        assert!(
            l.born(still + ms(100))
                .all(|(id, s)| id != "c" || s.ring.is_none())
        );
    }

    #[test]
    fn a_commit_lands_where_the_changes_were() {
        let t0 = Instant::now();
        let mut l = Landing::default();
        // The changes are gone: the tree would be a step further right.
        l.hold((-1.0, -1.0));
        assert_eq!(l.slid(t0), (-1.0, -1.0));
        // Their commit takes that step.
        l.slide((1.0, 1.0), t0);
        assert_eq!(l.slid(t0), (0.0, 0.0));
        assert!(!l.moving(t0));
        // Thrown away instead, it glides there.
        l.hold((-1.0, 0.0));
        l.slide((0.0, 0.0), t0);
        assert!(l.moving(t0));
        assert_eq!(l.slid(t0).1, 0.0);
    }

    #[test]
    fn a_flip_waits_no_longer_than_it_does() {
        let t0 = Instant::now();
        for after in [0, 100, 300, 450] {
            let mut l = Landing::default();
            l.slide((12.0, 12.0), t0);
            l.grow(vec!["a".into()], ms(0), t0);
            let t = t0 + ms(after);
            let size = |l: &Landing| l.born(t).next().map(|(_, s)| s.dot);
            let was = size(&l);
            l.hurry(t);
            // On from the size it has.
            let (a, b) = (was.unwrap_or(1.0), size(&l).unwrap_or(1.0));
            assert!((a - b).abs() < 0.05, "{after}: {a} {b}");
            assert!(!l.moving(t + ms(520)), "{after}");
        }
    }
}
