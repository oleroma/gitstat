//! The last 24 hours of commits as quarter-hour bars.

/// Seconds a bar covers, and how many bars there are.
pub const BAR_SECS: i64 = 900;
pub const BARS: usize = 96;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Bar {
    pub agents: u32,
    pub others: u32,
    /// Commits by repo, most first.
    pub repos: Vec<(String, u32)>,
}

impl Bar {
    pub fn total(&self) -> u32 {
        self.agents + self.others
    }
}

/// The bars, oldest first. Lengths of time, not clock hours, so a day of 25 hours is no matter.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Day {
    /// Where the last bar ends, Unix seconds: a whole quarter of an hour.
    pub end: i64,
    /// [`BARS`] of them, or none when nothing was committed.
    pub bars: Vec<Bar>,
    /// Commits in the last 60 minutes.
    pub last_hour: u32,
}

/// One commit: when, whether an agent made it, and its repo's name.
pub struct Work<'a> {
    pub time: i64,
    pub agent: bool,
    pub repo: &'a str,
}

impl Day {
    /// By when each was committed, so an old branch that arrives now makes no peak. A clock a
    /// little ahead counts as now; further ahead is left out.
    pub fn of<'a>(work: impl Iterator<Item = Work<'a>>, now: i64) -> Day {
        let mut day = Day {
            end: (now.div_euclid(BAR_SECS) + 1) * BAR_SECS,
            ..Default::default()
        };
        let mut bars = vec![Bar::default(); BARS];
        let mut any = false;
        for w in work.filter(|w| w.time <= now + BAR_SECS) {
            let Some(i) = day.bar(w.time.min(now)) else {
                continue;
            };
            any = true;
            day.last_hour += u32::from(w.time > now - 3_600);
            let bar = &mut bars[i];
            match w.agent {
                true => bar.agents += 1,
                false => bar.others += 1,
            }
            match bar.repos.iter_mut().find(|(r, _)| r == w.repo) {
                Some((_, n)) => *n += 1,
                None => bar.repos.push((w.repo.to_string(), 1)),
            }
        }
        for bar in &mut bars {
            bar.repos
                .sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        }
        day.bars = if any { bars } else { Vec::new() };
        day
    }

    /// The bar `time` falls in.
    pub fn bar(&self, time: i64) -> Option<usize> {
        let back = (self.end - 1 - time).div_euclid(BAR_SECS);
        usize::try_from(back)
            .ok()
            .and_then(|b| (BARS - 1).checked_sub(b))
    }

    /// When bar `i` starts.
    pub fn starts(&self, i: usize) -> i64 {
        self.end - (BARS as i64 - i as i64) * BAR_SECS
    }
}

/// How much of a bar's full height `n` commits take when the busiest bar has `most`: by square
/// root, so one still shows beside forty.
pub fn share(n: u32, most: u32) -> f32 {
    if most == 0 {
        return 0.0;
    }
    (n as f32 / most as f32).sqrt()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day(times: &[i64], now: i64) -> Day {
        let work = times.iter().map(|&time| Work {
            time,
            agent: time % 2 == 0,
            repo: "r",
        });
        Day::of(work, now)
    }

    #[test]
    fn bars_begin_and_end_on_the_second() {
        let now = 100 * BAR_SECS + 10;
        let d = day(&[], now);
        assert_eq!((d.end, d.bars.len()), (101 * BAR_SECS, 0));
        assert_eq!(d.bar(now), Some(95));
        assert_eq!(d.bar(100 * BAR_SECS), Some(95));
        assert_eq!(d.bar(100 * BAR_SECS - 1), Some(94));
        assert_eq!(d.bar(5 * BAR_SECS), Some(0));
        assert_eq!(d.bar(5 * BAR_SECS - 1), None);
        assert_eq!(d.bar(d.end), None);
        assert_eq!(d.starts(0), 5 * BAR_SECS);
        assert_eq!(d.bar(d.starts(42)), Some(42));
    }

    #[test]
    fn counts_who_and_leaves_out_the_far_future() {
        let now = 200 * BAR_SECS;
        let d = day(
            &[
                now,
                now - 1,
                now + BAR_SECS,
                now + BAR_SECS + 1,
                7,
                now - 3_600,
            ],
            now,
        );
        let last = &d.bars[95];
        // Now, and the one a quarter of an hour ahead; the next is too far.
        assert_eq!((last.agents, last.others), (2, 0));
        assert_eq!(last.repos, [("r".to_string(), 2)]);
        assert_eq!(d.bars[94].others, 1);
        assert_eq!(
            d.last_hour, 3,
            "the hour is 60 minutes, not one second more"
        );
        assert_eq!(d.bars.iter().map(Bar::total).sum::<u32>(), 4);
    }

    #[test]
    fn one_commit_shows_beside_a_burst() {
        assert_eq!(share(0, 0), 0.0);
        assert_eq!(share(40, 40), 1.0);
        assert!(share(1, 40) > 0.15);
    }
}
