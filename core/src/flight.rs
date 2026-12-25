//! What is in flight: every open pull request and every branch with a sign of life, by what it
//! asks of you. git can't tell whether an agent is alive, only when it last left a trace, so
//! nothing here says more than that.

use crate::checks::Progress;
use crate::github::{Checks, Mergeable, Pr, PrState, Review};
use serde_json::{Value, json};
use std::cmp::Reverse;
use std::collections::BTreeMap;

const MINUTE: i64 = 60;
/// Quiet for longer than this is older, folded away.
pub const LIVE_SECS: i64 = 3 * 86_400;
/// How far back a branch is listed at all.
pub const LISTED_SECS: i64 = 14 * 86_400;
/// The bounds of [`quiet_after`].
const QUIET_LEAST: i64 = 10 * MINUTE;
const QUIET_MOST: i64 = 45 * MINUTE;

/// How long without a sign makes a branch quiet, seconds: three times the middle gap between its
/// own commits, so a slow and careful agent isn't called finished every quarter of an hour.
pub fn quiet_after(times: &[i64]) -> i64 {
    let mut sorted = times.to_vec();
    sorted.sort_unstable();
    let mut gaps: Vec<i64> = sorted.windows(2).map(|w| w[1] - w[0]).collect();
    gaps.sort_unstable();
    let middle = gaps.get(gaps.len() / 2).copied().unwrap_or(0);
    middle.saturating_mul(3).clamp(QUIET_LEAST, QUIET_MOST)
}

/// Why something needs you.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Need {
    Review,
    ChecksFailed,
    Conflicts,
    ChangesAsked,
    /// Its checks pass, or it has none.
    Ready,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    NeedsYou(Need),
    /// A sign of life within its quiet time, or checks that run.
    Working,
    Quiet,
    Older,
}

/// What a state is worked out from.
#[derive(Clone, Copy, Debug)]
pub struct Facts<'a> {
    /// Its open pull request, if it has one.
    pub pr: Option<&'a Pr>,
    /// The last sign of life, Unix seconds.
    pub sign: i64,
    /// How long after it things are quiet.
    pub quiet: i64,
}

impl Facts<'_> {
    fn quiet_at(&self) -> i64 {
        self.sign.saturating_add(self.quiet)
    }
}

/// The first that fits.
pub fn state_of(f: &Facts, now: i64) -> State {
    let quiet = now >= f.quiet_at();
    let need = f.pr.filter(|p| p.is_open()).and_then(|p| match p {
        p if p.review_requested => Some(Need::Review),
        _ if !quiet => None,
        p if p.checks == Checks::Failing => Some(Need::ChecksFailed),
        p if p.mergeable == Mergeable::Conflicts => Some(Need::Conflicts),
        p if p.review == Review::ChangesRequested => Some(Need::ChangesAsked),
        p if p.checks == Checks::Pending => None,
        _ => Some(Need::Ready),
    });
    let running = f.pr.is_some_and(|p| p.checks == Checks::Pending);
    match need {
        Some(n) => State::NeedsYou(n),
        None if !quiet || running => State::Working,
        None if now - f.sign <= LIVE_SECS => State::Quiet,
        None => State::Older,
    }
}

/// When the state next changes by time alone.
pub fn changes_at(f: &Facts, now: i64) -> Option<i64> {
    [f.quiet_at(), f.sign.saturating_add(LIVE_SECS + 1)]
        .into_iter()
        .find(|at| *at > now)
}

/// What the row says after its title.
pub fn words(
    state: State,
    commits: usize,
    pr: Option<&Pr>,
    checks: Option<&Progress>,
    now: i64,
) -> String {
    let count = |n: usize| {
        if n == 1 {
            "1 commit".into()
        } else {
            format!("{n} commits")
        }
    };
    match state {
        State::NeedsYou(Need::Review) => "your review".into(),
        State::NeedsYou(Need::ChecksFailed) => match checks.and_then(|c| c.failed.as_ref()) {
            Some((job, _)) => format!("checks failed: {job}"),
            None if checks.is_some_and(|c| c.cancelled) => "checks cancelled".into(),
            None => "checks failed".into(),
        },
        State::NeedsYou(Need::Conflicts) => "conflicts with main".into(),
        State::NeedsYou(Need::ChangesAsked) => "changes asked".into(),
        State::NeedsYou(Need::Ready) => "ready".into(),
        State::Working if pr.is_some_and(|p| p.checks == Checks::Pending) => {
            match checks.filter(|c| c.total > 0) {
                Some(c) => c.words(now),
                None => "checks running".into(),
            }
        }
        State::Working if commits > 0 => format!("working · {}", count(commits)),
        State::Working => "working".into(),
        State::Quiet | State::Older if pr.is_none() => "quiet, no pull request".into(),
        State::Quiet | State::Older => "quiet".into(),
    }
}

/// What must change for a row set aside to come back.
pub fn fingerprint(head: &str, pr: Option<&Pr>) -> String {
    let pr = pr.map(|p| {
        format!(
            "{} {} {} {} {}",
            p.checks.name(),
            p.review.name(),
            // Not whether GitHub knows: it forgets with every push to main.
            p.mergeable == Mergeable::Conflicts,
            p.review_requested,
            p.state == PrState::Draft
        )
    });
    format!("{head} {}", pr.unwrap_or_default())
}

/// What is kept of each row between looks and restarts, or every wait would begin at 0 with
/// gitstat.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Memory(BTreeMap<String, Kept>);

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Kept {
    state: String,
    since: i64,
    /// Its [`fingerprint`] when it was set aside.
    aside: Option<String>,
    /// When it was last listed.
    listed: i64,
    /// The head it is known to be ready at.
    told: Option<String>,
}

/// What [`Memory::note`] says about a row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Noted {
    /// Since when it is in this state.
    pub since: i64,
    /// Set aside, and nothing changed since.
    pub aside: bool,
    /// The state it was known in is another one.
    pub changed: bool,
}

impl Memory {
    /// Takes in the row `id` in `state`. A state begins at the last `sign` when that is what
    /// brought it (work that ended is waited on from its end), else now.
    pub fn note(&mut self, id: &str, state: State, sign: i64, print: &str, now: i64) -> Noted {
        let state_now = state;
        let state = format!("{state:?}");
        let sign = sign.min(now);
        let known = self.0.get(id);
        let same = known.is_some_and(|k| k.state == state);
        let since = match known {
            Some(k) if same => k.since,
            // Nothing new came from it: something else changed, just now.
            Some(k) if sign <= k.since => now,
            _ => sign,
        };
        let aside = known
            .and_then(|k| k.aside.clone())
            .filter(|was| was == print);
        let noted = Noted {
            since,
            aside: aside.is_some(),
            changed: known.is_some() && !same,
        };
        let kept = Kept {
            state,
            since,
            aside,
            // Whatever else it needed of you first makes ready news again.
            told: known
                .and_then(|k| k.told.clone())
                .filter(|_| matches!(state_now, State::NeedsYou(Need::Ready) | State::Working)),
            // By the hour, or keeping it would write the file on every look.
            listed: now - now.rem_euclid(3_600),
        };
        self.0.insert(id.to_string(), kept);
        noted
    }

    /// Sets the row `id` aside until its fingerprint is no longer `print`, or brings it back.
    pub fn set_aside(&mut self, id: &str, print: Option<String>) {
        if let Some(k) = self.0.get_mut(id) {
            k.aside = print;
        }
    }

    /// Notes that the row `id` is known to be ready at commit `head`. False when it was: a
    /// branch only looked at seems at work for a while, and is ready again without being news.
    pub fn tell(&mut self, id: &str, head: &str) -> bool {
        let Some(k) = self.0.get_mut(id) else {
            return false;
        };
        let new = k.told.as_deref() != Some(head);
        if new {
            k.told = Some(head.to_string());
        }
        new
    }

    /// Forgets rows not listed for as long as a branch can be.
    pub fn forget_old(&mut self, now: i64) {
        self.0.retain(|_, k| now - k.listed <= LISTED_SECS);
    }

    pub fn to_json(&self) -> Value {
        let kept = |k: &Kept| json!([k.state, k.since, k.aside, k.listed, k.told]);
        self.0.iter().map(|(id, k)| (id.clone(), kept(k))).collect()
    }

    pub fn from_json(v: &Value) -> Memory {
        let kept = |v: &Value| {
            Some(Kept {
                state: v[0].as_str()?.to_string(),
                since: v[1].as_i64()?,
                aside: v[2].as_str().map(str::to_string),
                listed: v[3].as_i64()?,
                told: v[4].as_str().map(str::to_string),
            })
        };
        let all = v.as_object().into_iter().flatten();
        Memory(
            all.filter_map(|(id, v)| Some((id.clone(), kept(v)?)))
                .collect(),
        )
    }
}

/// Where a row goes, least first: what needs you by the longest wait, the rest by its last sign.
/// One set aside is among the older ones.
pub fn order(state: State, aside: bool, since: i64, sign: i64) -> (u8, i64, Reverse<i64>) {
    match state {
        _ if aside => (3, 0, Reverse(sign)),
        State::NeedsYou(_) => (0, since, Reverse(sign)),
        State::Working => (1, 0, Reverse(sign)),
        State::Quiet => (2, 0, Reverse(sign)),
        State::Older => (3, 0, Reverse(sign)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::github::tests_pr;

    fn pr(f: impl Fn(&mut Pr)) -> Pr {
        let mut p = tests_pr();
        f(&mut p);
        p
    }

    fn state(pr: Option<&Pr>, ago: i64) -> State {
        let f = Facts {
            pr,
            sign: 1_000_000 - ago,
            quiet: 600,
        };
        state_of(&f, 1_000_000)
    }

    #[test]
    fn quiet_time_follows_the_branchs_own_pace() {
        let m = MINUTE;
        assert_eq!(quiet_after(&[]), QUIET_LEAST);
        assert_eq!(quiet_after(&[5]), QUIET_LEAST);
        assert_eq!(quiet_after(&[0, 1, 2, 3]), QUIET_LEAST, "a burst");
        assert_eq!(quiet_after(&[0, 5 * m, 10 * m]), 15 * m);
        assert_eq!(quiet_after(&[10 * m, 0, 5 * m]), 15 * m, "out of order");
        assert_eq!(quiet_after(&[0, 60 * m]), QUIET_MOST);
        // One long night doesn't make it slow.
        assert_eq!(quiet_after(&[0, 5 * m, 10 * m, 600 * m]), 15 * m);
    }

    #[test]
    fn every_state_and_its_limits() {
        use Need::*;
        use State::*;
        let review = pr(|p| p.review_requested = true);
        assert_eq!(state(Some(&review), 0), NeedsYou(Review), "at once");
        type Change = fn(&mut Pr);
        let quiet_ones: [(Change, Need); 5] = [
            (|p| p.checks = Checks::Failing, ChecksFailed),
            (|p| p.mergeable = Mergeable::Conflicts, Conflicts),
            (
                |p| p.review = crate::github::Review::ChangesRequested,
                ChangesAsked,
            ),
            (|p| p.checks = Checks::Passing, Ready),
            (|p| p.state = PrState::Draft, Ready),
        ];
        for (change, need) in quiet_ones {
            let p = pr(change);
            assert_eq!(state(Some(&p), 599), Working, "{need:?}");
            assert_eq!(state(Some(&p), 600), NeedsYou(need));
            assert_eq!(state(Some(&p), LIVE_SECS + 5), NeedsYou(need));
        }
        let pending = pr(|p| p.checks = Checks::Pending);
        assert_eq!(state(Some(&pending), 900), Working);
        assert_eq!(state(None, 599), Working);
        assert_eq!(state(None, 600), Quiet);
        assert_eq!(state(None, LIVE_SECS), Quiet);
        assert_eq!(state(None, LIVE_SECS + 1), Older);
        // Failing beats conflicting.
        let both = pr(|p| (p.checks, p.mergeable) = (Checks::Failing, Mergeable::Conflicts));
        assert_eq!(state(Some(&both), 600), NeedsYou(ChecksFailed));
    }

    #[test]
    fn knows_when_time_alone_changes_it() {
        let f = |ago| Facts {
            pr: None,
            sign: 1_000_000 - ago,
            quiet: 600,
        };
        for ago in [0, 599, 600, LIVE_SECS] {
            let at = changes_at(&f(ago), 1_000_000).unwrap();
            assert_eq!(state_of(&f(ago), at - 1), state_of(&f(ago), 1_000_000));
            assert_ne!(state_of(&f(ago), at), state_of(&f(ago), 1_000_000));
        }
        assert_eq!(changes_at(&f(LIVE_SECS + 1), 1_000_000), None);
    }

    #[test]
    fn a_wait_begins_when_work_ended_and_survives_a_restart() {
        use Need::*;
        use State::*;
        let mut m = Memory::default();
        let first = m.note("r#1", Working, 100, "a", 100);
        assert_eq!((first.since, first.changed), (100, false));
        // Working again on new commits keeps the state's start.
        m.note("r#1", Working, 200, "b", 200);
        let ready = m.note("r#1", NeedsYou(Ready), 300, "c", 900);
        assert_eq!((ready.since, ready.changed), (300, true));
        let mut m = Memory::from_json(&m.to_json());
        let later = m.note("r#1", NeedsYou(Ready), 300, "c", 5_000);
        assert_eq!((later.since, later.changed), (300, false));
        // Main moved on: the conflict is new now, though the branch isn't.
        let conflict = m.note("r#1", NeedsYou(Conflicts), 300, "d", 6_000);
        assert_eq!(conflict.since, 6_000);
        // A sign from a clock ahead.
        assert_eq!(m.note("r#2", Quiet, 9_999, "", 7_000).since, 7_000);
    }

    #[test]
    fn set_aside_until_it_changes() {
        let mut m = Memory::default();
        let p = pr(|_| {});
        let print = fingerprint("h1", Some(&p));
        let ready = State::NeedsYou(Need::Ready);
        m.note("x", ready, 0, &print, 0);
        m.set_aside("x", Some(print.clone()));
        assert!(m.note("x", ready, 0, &print, 1).aside);
        let mut m = Memory::from_json(&m.to_json());
        assert!(m.note("x", ready, 0, &print, 2).aside);
        // GitHub forgets whether it merges when main moves on.
        let unknown = pr(|p| p.mergeable = Mergeable::Unknown);
        assert_eq!(fingerprint("h1", Some(&unknown)), print);
        for changed in [
            fingerprint("h1", Some(&pr(|p| p.mergeable = Mergeable::Conflicts))),
            fingerprint("h2", Some(&p)),
            fingerprint("h1", Some(&pr(|p| p.checks = Checks::Failing))),
            fingerprint("h1", Some(&pr(|p| p.review = Review::Approved))),
        ] {
            let mut m = m.clone();
            assert!(!m.note("x", ready, 0, &changed, 3).aside);
            // And it doesn't go away again by itself.
            assert!(!m.note("x", ready, 0, &print, 4).aside);
        }
        m.set_aside("x", None);
        assert!(!m.note("x", ready, 0, &print, 5).aside);
        m.forget_old(LISTED_SECS + 5);
        assert_eq!(m, Memory::default());
    }

    #[test]
    fn the_longest_wait_is_first() {
        let ready = State::NeedsYou(Need::Ready);
        let mut rows = [
            (order(State::Quiet, false, 0, 50), "quiet"),
            (order(State::Working, false, 0, 80), "older sign"),
            (order(ready, false, 30, 90), "waits less"),
            (order(ready, true, 1, 1), "aside"),
            (order(State::Working, false, 0, 90), "newer sign"),
            (order(ready, false, 20, 20), "waits longest"),
            (order(ready, false, 20, 20), "tie keeps its place"),
        ];
        rows.sort_by_key(|r| r.0);
        let names: Vec<&str> = rows.iter().map(|r| r.1).collect();
        assert_eq!(
            names,
            [
                "waits longest",
                "tie keeps its place",
                "waits less",
                "newer sign",
                "older sign",
                "quiet",
                "aside"
            ]
        );
    }

    #[test]
    fn says_what_it_asks_of_you() {
        let failed = Progress {
            failed: Some(("lint".into(), None)),
            ..Default::default()
        };
        let need = |n, c| words(State::NeedsYou(n), 0, None, c, 0);
        assert_eq!(
            need(Need::ChecksFailed, Some(&failed)),
            "checks failed: lint"
        );
        assert_eq!(need(Need::ChecksFailed, None), "checks failed");
        let cancelled = Progress {
            cancelled: true,
            ..Default::default()
        };
        assert_eq!(
            need(Need::ChecksFailed, Some(&cancelled)),
            "checks cancelled"
        );
        assert_eq!(need(Need::Ready, None), "ready");
        assert_eq!(
            words(State::Working, 6, None, None, 0),
            "working · 6 commits"
        );
        assert_eq!(
            words(State::Working, 1, None, None, 0),
            "working · 1 commit"
        );
        let pending = pr(|p| p.checks = Checks::Pending);
        let three = Progress {
            done: 3,
            total: 5,
            ends: Some(120),
            ..Default::default()
        };
        assert_eq!(
            words(State::Working, 6, Some(&pending), Some(&three), 0),
            "checks 3/5 · 2 min left"
        );
        assert_eq!(
            words(State::Quiet, 2, None, None, 0),
            "quiet, no pull request"
        );
    }
}
