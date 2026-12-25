//! Where the strip of the last 24 hours goes in a view's top bar, and its bars in it, in whole
//! device px: the same in the panel, in the big window and part way between them.

use super::panel::{TINY, line_height};
use super::px;
use crate::fleet::{MAX_RUNS, RUNS_SECS};
use crate::layout::Rect;
use gitstat_core::day::{Bar, share};

/// How tall the strip is, and the room over it, logical px.
pub const TALL: f32 = 14.0;
pub const OVER: f32 = 6.0;
/// The widest a bar and its gap get, logical px: in a wide window the strip ends sooner.
const PITCH: f32 = 5.0;
/// Narrower than this the bars are half hours, two of the day's each.
const NARROW: f32 = 300.0;
/// Between the strip and the words beside it.
const BESIDE: f32 = 8.0;

pub const DAY_SECS: i64 = 86_400;

/// From when the work since `asked` is known, by when each run kept ended (the last first): as
/// asked, or later when the older ones are let go. None when there is no work since.
pub fn work_since(ends: &[i64], asked: i64, now: i64) -> Option<i64> {
    let kept = match ends.last() {
        Some(oldest) if ends.len() >= MAX_RUNS => *oldest,
        _ => now - RUNS_SECS,
    };
    let since = asked.max(kept);
    ends.iter().any(|end| *end >= since).then_some(since)
}

/// The strip, laid out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Place {
    pub strip: Rect,
    /// The line box of how much came in lately.
    pub words: Rect,
    /// Each bar shows a half hour, not a quarter.
    pub halved: bool,
}

/// Lays the strip out from `left` to at most `right`, its top at `top`, with `words` device px
/// of words beside it and `bars` quarters of an hour in it.
pub fn place(left: i32, right: i32, top: i32, words: i32, bars: usize, scale: f32) -> Place {
    let room = (right - left - words - px(BESIDE, scale)).max(0);
    let gap = gap(scale);
    let pitch = |n: usize| (room + gap) / (n.max(1) as i32);
    let halved = room < px(NARROW, scale) || pitch(bars) <= gap;
    let n = if halved { bars.div_ceil(2) } else { bars };
    let pitch = pitch(n).clamp(1, px(PITCH, scale).max(1));
    let width = (n as i32 * pitch - gap).max(0);
    let strip = Rect::new(left, top, left + width, top + px(TALL, scale));
    let beside = strip.right + px(BESIDE, scale);
    let line = px(line_height(TINY), scale);
    let words_top = top + (strip.height() - line) / 2;
    Place {
        strip,
        words: Rect::new(beside, words_top, beside + words, words_top + line),
        halved,
    }
}

/// How tall the strip and the room over it are in a top bar, logical px, `open` of the way to all
/// of it: whole device px, so that what lies under it keeps together on the way.
pub fn room(open: f32, scale: f32) -> f32 {
    px((OVER + TALL) * open, scale) as f32 / scale
}

/// The room between two bars, device px.
pub fn gap(scale: f32) -> i32 {
    px(1.0, scale).max(1)
}

/// Where bar `i` of `n` stands across `strip`: its left and right edge. A strip [`place`] laid
/// out gives every bar the same width; part way between two, each edge is rounded on its own.
pub fn across(strip: Rect, i: usize, n: usize, scale: f32) -> (i32, i32) {
    let gap = gap(scale);
    let whole = (strip.width() + gap) as f32;
    let edge = |i: usize| strip.left + (whole * i as f32 / n.max(1) as f32).round() as i32;
    let left = edge(i);
    (left, (edge(i + 1) - gap).max(left))
}

/// How tall a bar of `agents` and `others` commits is of `tall` px when the busiest has `most`:
/// the agents' part, which stands at the bottom, and the whole. One commit is always a px.
pub fn heights((agents, others): (u32, u32), most: u32, tall: i32) -> (i32, i32) {
    let all = agents + others;
    if all == 0 {
        return (0, 0);
    }
    let whole = ((share(all, most) * tall as f32).round() as i32).clamp(1, tall.max(1));
    let by_agents = (whole as f32 * agents as f32 / all as f32).round() as i32;
    (by_agents, whole)
}

/// Each shown bar's commits by agents and by others.
pub fn counts(bars: &[Bar], halved: bool) -> Vec<(u32, u32)> {
    bars.chunks(if halved { 2 } else { 1 })
        .map(|some| {
            let sum = |f: fn(&Bar) -> u32| some.iter().map(f).sum();
            (sum(|b| b.agents), sum(|b| b.others))
        })
        .collect()
}

/// The bars as they are shown: the day's own, or two and two together.
pub fn shown(bars: &[Bar], halved: bool) -> Vec<Bar> {
    if !halved {
        return bars.to_vec();
    }
    bars.chunks(2)
        .map(|two| {
            let mut sum = Bar::default();
            for bar in two {
                sum.agents += bar.agents;
                sum.others += bar.others;
                for (repo, n) in &bar.repos {
                    match sum.repos.iter_mut().find(|(r, _)| r == repo) {
                        Some((_, m)) => *m += n,
                        None => sum.repos.push((repo.clone(), *n)),
                    }
                }
            }
            sum.repos
                .sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
            sum
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCALES: [f32; 6] = [1.0, 1.25, 1.5, 1.75, 2.0, 2.5];

    #[test]
    fn the_bars_are_alike_and_fill_the_strip() {
        for scale in SCALES {
            for width in [300.0, 420.0, 448.0, 1200.0] {
                let e = |v: f32| px(v, scale);
                let p = place(e(16.0), e(16.0) + e(width), 40, e(30.0), 96, scale);
                let n = if p.halved { 48 } else { 96 };
                assert!(p.words.right <= e(16.0) + e(width), "{scale} {width}");
                assert!(p.words.left > p.strip.right);
                let first = across(p.strip, 0, n, scale);
                assert_eq!(first.0, p.strip.left);
                assert_eq!(across(p.strip, n - 1, n, scale).1, p.strip.right);
                for i in 1..n {
                    let (was, is) = (
                        across(p.strip, i - 1, n, scale),
                        across(p.strip, i, n, scale),
                    );
                    assert_eq!(is.0 - was.1, gap(scale));
                    assert_eq!(is.1 - is.0, first.1 - first.0);
                    assert!(is.1 > is.0);
                }
            }
        }
    }

    #[test]
    fn a_narrow_strip_shows_half_hours() {
        assert!(place(16, 284, 0, 30, 96, 1.0).halved);
        assert!(!place(16, 464, 0, 30, 96, 1.0).halved);
        // No room at all: nothing, and no panic.
        assert_eq!(place(16, 16, 0, 30, 96, 1.0).strip.left, 16);
    }

    #[test]
    fn between_two_strips_no_bars_overlap() {
        for width in 383..480 {
            let strip = Rect::new(7, 0, 7 + width, 14);
            for i in 1..96 {
                assert!(across(strip, i, 96, 1.0).0 > across(strip, i - 1, 96, 1.0).1);
            }
        }
    }

    #[test]
    fn one_commit_shows_beside_a_burst() {
        assert_eq!(heights((0, 0), 40, 14), (0, 0));
        assert_eq!(heights((0, 1), 4_000, 14), (0, 1));
        assert_eq!(heights((40, 0), 40, 14), (14, 14));
        let (agents, all) = heights((3, 1), 4, 14);
        assert!(agents > 0 && agents < all && all == 14);
    }

    #[test]
    fn only_work_that_is_kept_is_promised() {
        let now = 100 * DAY_SECS;
        let ago = |hours: i64| now - hours * 3600;
        let some = [ago(1), ago(30)];
        assert_eq!(work_since(&some, ago(5), now), Some(ago(5)));
        // Away over the weekend: two days of it are kept.
        assert_eq!(work_since(&some, ago(66), now), Some(ago(48)));
        // Nothing to copy.
        assert_eq!(work_since(&[ago(30)], ago(5), now), None);
        assert_eq!(work_since(&[], ago(66), now), None);
        // So much that the older runs are let go sooner.
        let many: Vec<i64> = (0..200).map(|i| now - i * 60).collect();
        assert_eq!(work_since(&many, ago(10), now), Some(now - 199 * 60));
    }

    #[test]
    fn halves_add_up() {
        let bar = |agents, others, repo: &str| Bar {
            agents,
            others,
            repos: vec![(repo.to_string(), agents + others)],
        };
        let bars = [
            bar(1, 0, "a"),
            bar(2, 3, "b"),
            bar(1, 1, "a"),
            Bar::default(),
        ];
        assert_eq!(shown(&bars, false), bars);
        let two = shown(&bars, true);
        assert_eq!((two[0].agents, two[0].others), (3, 3));
        assert_eq!(two[0].repos, [("b".to_string(), 5), ("a".to_string(), 1)]);
        assert_eq!(two[1].total(), 2);
        assert_eq!(counts(&bars, true), [(3, 3), (1, 1)]);
        assert_eq!(counts(&bars, false).len(), 4);
    }
}
