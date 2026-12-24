//! What moves by itself in a list: rows on their way to other places,
//! new ones coming in, a row's wash as its state changes, and the health
//! bar's shares.
//!
//! The layout stays the only truth: these are offsets from it, always on
//! their way to 0, and exactly 0 at rest.

use super::{PLACE_EPS, SHIFT, Spring};
use std::collections::HashMap;
use std::hash::Hash;
use std::time::{Duration, Instant};

/// How long a row that came in takes to show, once its room is there.
const COME_IN: Duration = Duration::from_millis(100);
/// Change after change, a row that came in waits no longer than this for
/// the rest to be still: it is there at once then.
const LONGEST_WAIT: Duration = Duration::from_millis(450);

/// The things of a list by key, and how far each still is from its place.
/// Places are whole device px down the list.
pub struct Shifts<K> {
    /// Where the layout last had each, top to bottom.
    was: Vec<(K, f32)>,
    /// What the list held then, and in which order; none before the first.
    order: Option<u64>,
    offsets: HashMap<K, Spring>,
    /// What came in, when: waiting for the rest to be still, or showing
    /// since.
    coming: HashMap<K, (Instant, Option<Instant>)>,
    /// What crosses the others on its way, the one drawn last at the end.
    crossing: Vec<K>,
}

impl<K> Default for Shifts<K> {
    fn default() -> Self {
        Self {
            was: Vec::new(),
            order: None,
            offsets: HashMap::new(),
            coming: HashMap::new(),
            crossing: Vec::new(),
        }
    }
}

/// Where a thing of the list is laid out now, and how far the list jumped
/// under it besides (its scroll cut short as it got shorter).
pub struct Place<K> {
    pub key: K,
    pub at: f32,
    pub jump: f32,
}

impl<K: Clone + Eq + Hash> Shifts<K> {
    /// The list as laid out this frame. When what it holds or the `order`
    /// of it changed, each thing sets off from where it last showed; else
    /// (the panel resized, a row growing by a clock of its own) it is
    /// where it is laid out.
    pub fn settle(&mut self, order: u64, places: Vec<Place<K>>, now: Instant) {
        let changed = self.order.is_some_and(|o| o != order);
        self.order = Some(order);
        if changed {
            self.set_off(&places, now);
        }
        self.was = places.into_iter().map(|p| (p.key, p.at)).collect();
        self.offsets.retain(|_, s| s.shown(now, PLACE_EPS).1);
        if self.offsets.is_empty() {
            self.crossing.clear();
            for (_, since) in self.coming.values_mut() {
                since.get_or_insert(now);
            }
        }
        self.coming.retain(|_, (came, since)| match since {
            Some(since) => now < *since + COME_IN,
            None => now < *came + LONGEST_WAIT,
        });
    }

    fn set_off(&mut self, places: &[Place<K>], now: Instant) {
        let was: HashMap<&K, (usize, f32)> = self
            .was
            .iter()
            .enumerate()
            .map(|(i, (key, at))| (key, (i, *at)))
            .collect();
        let mut kept = Vec::new();
        for p in places {
            let Some(&(i, at)) = was.get(&p.key) else {
                self.coming.insert(p.key.clone(), (now, None));
                continue;
            };
            kept.push((i, &p.key));
            let by = at - p.at - p.jump;
            if by != 0.0 {
                self.offsets
                    .entry(p.key.clone())
                    .or_insert_with(|| Spring::at_rest(0.0))
                    .push(by, SHIFT, PLACE_EPS, now);
            }
        }
        let here = |key: &K| places.iter().any(|p| p.key == *key);
        self.offsets.retain(|key, _| here(key));
        self.coming.retain(|key, _| here(key));
        // What crossed the others before may still lie over them.
        let mut crossing = std::mem::take(&mut self.crossing);
        crossing.retain(|key| self.offsets.contains_key(key));
        for key in out_of_order(&kept) {
            crossing.retain(|k| k != key);
            crossing.push(key.clone());
        }
        self.crossing = crossing;
    }

    /// How far from its place `key` shows at `now`, whole device px.
    pub fn of(&self, key: &K, now: Instant) -> i32 {
        self.offsets
            .get(key)
            .map_or(0, |s| s.shown(now, PLACE_EPS).0.round() as i32)
    }

    /// How strongly `key` shows at `now`: 0 while its room opens, 1 at rest.
    pub fn strength(&self, key: &K, now: Instant) -> f32 {
        match self.coming.get(key) {
            None => 1.0,
            Some((_, None)) => 0.0,
            Some((_, Some(since))) => (now.saturating_duration_since(*since).as_secs_f32()
                / COME_IN.as_secs_f32())
            .min(1.0),
        }
    }

    /// What crosses the others now: drawn over them, in this order.
    pub fn crossing(&self) -> &[K] {
        &self.crossing
    }

    /// Whether every thing is at its place, if not yet showing.
    pub fn still(&self) -> bool {
        self.offsets.is_empty()
    }

    pub fn moving(&self) -> bool {
        !self.offsets.is_empty() || !self.coming.is_empty()
    }
}

/// The fewest of `kept` (the index each had, in the order they have now)
/// that need to pass the others: all but the longest run still in order.
fn out_of_order<T: Copy>(kept: &[(usize, T)]) -> Vec<T> {
    // The last of the best run of each length so far, and what each comes
    // after.
    let mut ends: Vec<usize> = Vec::new();
    let mut after: Vec<Option<usize>> = Vec::with_capacity(kept.len());
    for (i, (was, _)) in kept.iter().enumerate() {
        let n = ends.partition_point(|&e| kept[e].0 < *was);
        after.push(n.checked_sub(1).map(|n| ends[n]));
        match ends.get_mut(n) {
            Some(end) => *end = i,
            None => ends.push(i),
        }
    }
    let mut stays = vec![false; kept.len()];
    let mut at = ends.last().copied();
    while let Some(i) = at {
        stays[i] = true;
        at = after[i];
    }
    kept.iter()
        .zip(stays)
        .filter(|(_, stays)| !stays)
        .map(|((_, t), _)| *t)
        .collect()
}

/// Something shown once and gone again: it comes quickly and goes slowly.
#[derive(Clone, Copy, Debug)]
pub struct Pulse {
    /// None while it waits for the list to be still.
    since: Option<Instant>,
    /// How strong it was last drawn.
    drawn: f32,
}

impl Default for Pulse {
    fn default() -> Self {
        Self {
            since: None,
            drawn: 0.0,
        }
    }
}

impl Pulse {
    const RISE: f32 = 0.09;
    const FALL: f32 = 0.51;

    /// How strong it is at `now`, 0 to 1, none once it is over; it starts
    /// as the list is `still`. Not `live` (in a flip) it stays as it was.
    pub fn at(&mut self, still: bool, live: bool, now: Instant) -> Option<f32> {
        if !live {
            return Some(self.drawn);
        }
        if still {
            self.since.get_or_insert(now);
        }
        let Some(since) = self.since else {
            return Some(0.0);
        };
        let t = now.saturating_duration_since(since).as_secs_f32();
        if t >= Self::RISE + Self::FALL {
            return None;
        }
        self.drawn = match t < Self::RISE {
            true => t / Self::RISE,
            false => (1.0 - (t - Self::RISE) / Self::FALL).powi(2),
        };
        Some(self.drawn)
    }
}

/// The health bar's two inner edges on their way to other shares.
#[derive(Clone, Copy, Debug, Default)]
pub struct Shares(Option<[Spring; 2]>);

impl Shares {
    /// Nearer to its place than this, of the bar's length, an edge is at it.
    const EPS: f32 = 0.0005;

    /// Where the edges are at `now`, of the bar's length, on their way to
    /// the shares of `counts`; none at rest, where the counts say it.
    pub fn at(&mut self, counts: [usize; 3], now: Instant) -> Option<[f32; 2]> {
        let total = counts.iter().sum::<usize>();
        if total == 0 {
            self.0 = None;
            return None;
        }
        let to = [counts[0], counts[0] + counts[1]].map(|n| n as f32 / total as f32);
        let edges = self.0.get_or_insert(to.map(Spring::at_rest));
        for (edge, to) in edges.iter_mut().zip(to) {
            edge.go(to, SHIFT, Self::EPS, now);
        }
        let shown = edges.map(|e| e.shown(now, Self::EPS));
        shown
            .iter()
            .any(|(_, moving)| *moving)
            .then(|| shown.map(|(at, _)| at))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    /// Rows 40 px high.
    fn list(keys: &str) -> (u64, Vec<Place<char>>) {
        let order = keys.chars().fold(7, |h, c| h * 31 + c as u64);
        let places = keys.chars().enumerate().map(|(i, key)| Place {
            key,
            at: i as f32 * 40.0,
            jump: 0.0,
        });
        (order, places.collect())
    }

    fn shown(s: &Shifts<char>, keys: &str, now: Instant) -> Vec<i32> {
        let at = |(i, key): (usize, char)| i as i32 * 40 + s.of(&key, now);
        keys.chars().enumerate().map(at).collect()
    }

    fn settle(s: &mut Shifts<char>, keys: &str, now: Instant) {
        let (order, places) = list(keys);
        s.settle(order, places, now);
    }

    #[test]
    fn the_first_list_is_there_at_once() {
        let mut s = Shifts::default();
        settle(&mut s, "abc", Instant::now());
        assert!(!s.moving());
    }

    #[test]
    fn rows_set_off_from_where_they_were_and_end_where_they_belong() {
        let t0 = Instant::now();
        let mut s = Shifts::default();
        settle(&mut s, "abcd", t0);
        settle(&mut s, "dabc", t0);
        assert_eq!(s.crossing(), ['d']);
        let first = shown(&s, "dabc", t0);
        assert!(first[0] > 60 && first[0] <= 120, "{first:?}");
        for i in 0..100 {
            let t = t0 + ms(i * 4);
            settle(&mut s, "dabc", t);
            let at = shown(&s, "dabc", t);
            // The ones that keep their order never lie over one another.
            assert!(at[2] - at[1] >= 40 && at[3] - at[2] >= 40, "{at:?}");
        }
        assert!(!s.moving());
        assert!(s.crossing().is_empty());
        assert_eq!(shown(&s, "dabc", t0 + ms(400)), [0, 40, 80, 120]);
    }

    #[test]
    fn a_change_on_the_way_goes_on_from_there() {
        let t0 = Instant::now();
        let mut s = Shifts::default();
        settle(&mut s, "abcd", t0);
        settle(&mut s, "dabc", t0);
        let t = t0 + ms(40);
        let before = shown(&s, "dabc", t);
        settle(&mut s, "abcd", t);
        let after = shown(&s, "abcd", t);
        assert_eq!([after[3], after[0], after[1], after[2]], *before);
    }

    #[test]
    fn a_row_comes_in_once_its_room_is_there() {
        let t0 = Instant::now();
        let mut s = Shifts::default();
        settle(&mut s, "abc", t0);
        settle(&mut s, "axbc", t0);
        assert_eq!(s.strength(&'x', t0), 0.0);
        let mut showed = None;
        for i in 0..500 {
            let t = t0 + ms(i);
            settle(&mut s, "axbc", t);
            let k = s.strength(&'x', t);
            if k > 0.0 {
                assert!(s.still());
                showed.get_or_insert(i);
            }
        }
        assert!(showed.is_some_and(|ms| ms < 300), "{showed:?}");
        assert_eq!(s.strength(&'x', t0 + ms(500)), 1.0);
        assert!(!s.moving());
    }

    #[test]
    fn a_row_shows_however_often_the_list_changes() {
        let t0 = Instant::now();
        let mut s = Shifts::default();
        settle(&mut s, "abc", t0);
        for i in 1..20 {
            let keys = if i % 2 == 0 { "xabc" } else { "xcab" };
            settle(&mut s, keys, t0 + ms(i * 50));
        }
        assert!(!s.still());
        assert_eq!(s.strength(&'x', t0 + ms(950)), 1.0);
    }

    #[test]
    fn a_row_that_goes_leaves_nothing_behind() {
        let t0 = Instant::now();
        let mut s = Shifts::default();
        settle(&mut s, "abc", t0);
        settle(&mut s, "bca", t0);
        settle(&mut s, "bc", t0 + ms(10));
        assert_eq!(s.of(&'a', t0 + ms(10)), 0);
        assert!(!s.crossing().contains(&'a'));
        // Back while the rest still moves: it comes in like any other.
        settle(&mut s, "abc", t0 + ms(20));
        assert_eq!(s.strength(&'a', t0 + ms(20)), 0.0);
    }

    #[test]
    fn a_scroll_cut_short_is_no_jump() {
        let t0 = Instant::now();
        let mut s = Shifts::default();
        settle(&mut s, "abcd", t0);
        // Scrolled 40 px, the end of the list; `a` goes, and with it the
        // room to scroll: what stays is on the screen where it was.
        let (order, mut places) = list("bcd");
        places.iter_mut().for_each(|p| p.jump = 40.0);
        s.settle(order, places, t0);
        assert!(s.still());
    }

    #[test]
    fn only_what_passes_others_lies_over_them() {
        let kept = |order: &[usize]| {
            let kept: Vec<(usize, usize)> = order.iter().map(|&i| (i, i)).collect();
            out_of_order(&kept)
        };
        assert!(kept(&[0, 1, 2, 5, 9]).is_empty());
        assert_eq!(kept(&[4, 0, 1, 2, 3]), [4]);
        assert_eq!(kept(&[1, 2, 3, 4, 0]), [0]);
        assert_eq!(kept(&[3, 2, 1, 0]).len(), 3);
        assert!(kept(&[]).is_empty());
    }

    #[test]
    fn a_pulse_waits_for_the_list_and_is_held_in_a_flip() {
        let t0 = Instant::now();
        let mut p = Pulse::default();
        assert_eq!(p.at(false, true, t0), Some(0.0));
        assert_eq!(p.at(true, true, t0 + ms(100)), Some(0.0));
        let up = p.at(true, true, t0 + ms(190)).unwrap();
        assert!(up > 0.95, "{up}");
        assert_eq!(p.at(true, false, t0 + ms(900)), Some(up));
        assert_eq!(p.at(true, true, t0 + ms(900)), None);
    }

    #[test]
    fn the_shares_glide_and_rest_on_the_counts() {
        let t0 = Instant::now();
        let mut s = Shares::default();
        assert_eq!(s.at([3, 1, 0], t0), None);
        let [a, b] = s.at([2, 1, 1], t0).unwrap();
        assert!(a < 0.75 && a > 0.5 && b < 1.0 && b > 0.75);
        assert_eq!(s.at([2, 1, 1], t0 + ms(400)), None);
        assert_eq!(s.at([0, 0, 0], t0 + ms(400)), None);
    }
}
