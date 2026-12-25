//! A mark that turns while something runs, and comes to rest upright.

use std::time::Instant;

/// Turns a second.
const SPEED: f32 = 0.9;
/// How much of a turn it slows down over.
const SLOWS: f32 = 0.5;

/// Angles are in turns.
#[derive(Clone, Copy, Debug, Default)]
pub struct Turn {
    /// Turning, or coming to rest at `to`: from which angle, since when.
    going: Option<(f32, Instant, Option<f32>)>,
    shown: f32,
    /// A flip has it held: it goes on from there after.
    held: bool,
}

impl Turn {
    /// Its angle at `now`, 0 to 1 of a turn, and whether it still turns: as
    /// long as it is `on`, then on to upright. Not `live` (in a flip) it
    /// stays as it was.
    pub fn at(&mut self, on: bool, live: bool, now: Instant) -> (f32, bool) {
        if !live {
            self.held = true;
            return (self.shown, false);
        }
        if std::mem::take(&mut self.held)
            && let Some((_, _, to)) = self.going
        {
            self.going = Some((self.shown, now, to.map(|_| end(self.shown))));
        }
        match self.going {
            None if on => self.going = Some((0.0, now, None)),
            // Asked again as it came to rest, or let go.
            Some((_, _, to)) if on == to.is_some() => {
                self.going = Some((self.shown, now, (!on).then(|| end(self.shown))));
            }
            _ => {}
        }
        let Some((from, since, to)) = self.going else {
            return (0.0, false);
        };
        let gone = now.saturating_duration_since(since).as_secs_f32() * SPEED;
        let angle = match to {
            None => from + gone,
            Some(to) => {
                // At its speed, then slowing evenly over the last of it.
                let before = to - from - SLOWS;
                let t = ((gone - before) / (2.0 * SLOWS)).clamp(0.0, 1.0);
                if t >= 1.0 {
                    self.going = None;
                    self.shown = 0.0;
                    return (0.0, false);
                }
                match gone < before {
                    true => from + gone,
                    false => to - SLOWS * (1.0 - t) * (1.0 - t),
                }
            }
        };
        self.shown = angle.rem_euclid(1.0);
        (self.shown, true)
    }
}

/// The next time upright that leaves room to slow down.
fn end(from: f32) -> f32 {
    (from + SLOWS).ceil()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    #[test]
    fn it_ends_upright_without_a_jump() {
        for stop in [0, 90, 500, 777, 1111, 2500] {
            let t0 = Instant::now();
            let mut turn = Turn::default();
            assert_eq!(turn.at(false, true, t0), (0.0, false));
            let mut last = 0.0;
            let mut ended = None;
            for i in 0..6000 {
                let (at, moving) = turn.at(i <= stop, true, t0 + ms(i));
                let step = (at - last).rem_euclid(1.0);
                assert!(!(0.002..=0.998).contains(&step), "{stop} {i}: {step}");
                last = at;
                if !moving && ended.is_none() {
                    ended = Some(i);
                    assert_eq!(at, 0.0);
                }
            }
            assert!(ended.is_some_and(|e| e < stop + 2400), "{ended:?}");
        }
    }

    #[test]
    fn a_flip_holds_it_where_it_is() {
        let t0 = Instant::now();
        let mut turn = Turn::default();
        turn.at(true, true, t0);
        let (at, _) = turn.at(true, true, t0 + ms(400));
        assert_eq!(turn.at(true, false, t0 + ms(900)), (at, false));
        let (on, moving) = turn.at(true, true, t0 + ms(1300));
        assert!(moving && (on - at).abs() < 0.01);
        assert!(turn.at(true, true, t0 + ms(1400)).0 > at);
    }
}
