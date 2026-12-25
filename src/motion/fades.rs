//! Many things that come and go: what changes at once goes on one clock, so
//! thousands cost what one does.

use super::{STRENGTH_EPS, Spring};
use std::borrow::Borrow;
use std::collections::HashSet;
use std::hash::Hash;
use std::time::{Duration, Instant};

/// The things on their way in or out, by what set off together. No thing is
/// in two of them.
#[derive(Clone, Debug)]
pub struct Fades<K>(Vec<(HashSet<K>, Spring)>);

impl<K> Default for Fades<K> {
    fn default() -> Self {
        Self(Vec::new())
    }
}

impl<K: Eq + Hash> Fades<K> {
    /// `things` come (`to` 1) or go (`to` 0): from the strength they have,
    /// or, at rest, all the way.
    pub fn go(&mut self, mut things: HashSet<K>, to: f32, over: Duration, now: Instant) {
        self.0.retain(|(_, s)| s.shown(now, STRENGTH_EPS).1);
        let mut set_off = Vec::new();
        for (on_way, spring) in &mut self.0 {
            let (turned, rest): (HashSet<K>, HashSet<K>) = std::mem::take(on_way)
                .into_iter()
                .partition(|k| things.contains(k));
            *on_way = rest;
            if !turned.is_empty() {
                things.retain(|k| !turned.contains(k));
                set_off.push((turned, *spring));
            }
        }
        if !things.is_empty() {
            set_off.push((things, Spring::at_rest(1.0 - to)));
        }
        for (_, spring) in &mut set_off {
            spring.go(to, over, STRENGTH_EPS, now);
        }
        self.0.append(&mut set_off);
        self.0.retain(|(k, _)| !k.is_empty());
    }

    /// How strong `thing` is at `now`; none once it is at rest.
    pub fn of<Q: Eq + Hash + ?Sized>(&self, thing: &Q, now: Instant) -> Option<f32>
    where
        K: Borrow<Q>,
    {
        let (_, spring) = self.0.iter().find(|(on_way, _)| on_way.contains(thing))?;
        let (strength, moving) = spring.shown(now, STRENGTH_EPS);
        moving.then_some(strength)
    }

    pub fn moving(&self, now: Instant) -> bool {
        self.0.iter().any(|(_, s)| s.shown(now, STRENGTH_EPS).1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OVER: Duration = Duration::from_millis(140);

    fn set(keys: &[&str]) -> HashSet<String> {
        keys.iter().map(|k| k.to_string()).collect()
    }

    #[test]
    fn thousands_at_once_are_one_clock() {
        let t0 = Instant::now();
        let mut f = Fades::default();
        f.go((0..50_000).collect(), 0.0, OVER, t0);
        assert_eq!(f.0.len(), 1);
        assert!(f.of(&49_999, t0).is_some_and(|k| k < 1.0) && f.moving(t0));
        let t = t0 + OVER * 2;
        assert_eq!(f.of(&7, t), None);
        assert!(!f.moving(t));
        f.go(HashSet::new(), 1.0, OVER, t);
        assert!(f.0.is_empty());
    }

    #[test]
    fn turned_on_its_way_a_thing_goes_on_from_there() {
        let t0 = Instant::now();
        let mut f = Fades::default();
        f.go(set(&["a", "b"]), 1.0, OVER, t0);
        let t = t0 + OVER / 4;
        let was = f.of("a", t).unwrap();
        f.go(set(&["a", "c"]), 0.0, OVER, t);
        assert_eq!((f.of("a", t), f.of("b", t)), (Some(was), Some(was)));
        assert!(f.of("c", t).unwrap() > was);
        let later = t + OVER / 2;
        assert!(f.of("a", later).unwrap() < was && f.of("b", later).is_none_or(|k| k > was));
        assert!(!f.moving(t + OVER * 2));
    }
}
