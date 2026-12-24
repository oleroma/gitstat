//! What a repo's health view shows, on the PC and the phone alike: its branches by fate and
//! how busy it has been.

/// A branch by name: a local branch and its remote-tracking copies
/// (`feat` and `origin/feat`) count as one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Branch {
    /// Without the remote: `feat`.
    pub name: String,
    pub local: bool,
    pub remote: bool,
    /// Every copy's commits are in the default branch.
    pub merged: bool,
    /// The newest copy's commit time, Unix seconds.
    pub time: i64,
}

/// Where a branch stands against the default branch.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Fate {
    /// Its commits are in the default branch, or its GitHub PR was merged
    /// (which catches squash and rebase merges).
    Merged,
    /// Not merged, with an open or a draft PR.
    InReview,
    /// Not merged and no open PR: work that didn't make it, or hasn't yet.
    Hanging,
}

/// The branches other than the default one, sorted into their fates.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BranchSummary {
    pub merged: Vec<Branch>,
    pub in_review: Vec<Branch>,
    /// Oldest first: the likeliest to be forgotten.
    pub hanging: Vec<Branch>,
}

impl BranchSummary {
    pub fn total(&self) -> usize {
        self.merged.len() + self.in_review.len() + self.hanging.len()
    }
}

/// Sorts `branches` by fate, with `pr` giving each branch name's PR state.
pub fn summarize(
    branches: &[Branch],
    pr: impl Fn(&str) -> Option<crate::graph::PrState>,
) -> BranchSummary {
    use crate::graph::PrState;
    let mut s = BranchSummary::default();
    for b in branches {
        let fate = match pr(&b.name) {
            _ if b.merged => Fate::Merged,
            Some(PrState::Merged) => Fate::Merged,
            Some(PrState::Open | PrState::Draft) => Fate::InReview,
            Some(PrState::Closed) | None => Fate::Hanging,
        };
        match fate {
            Fate::Merged => s.merged.push(b.clone()),
            Fate::InReview => s.in_review.push(b.clone()),
            Fate::Hanging => s.hanging.push(b.clone()),
        }
    }
    s.hanging.sort_by_key(|b| b.time);
    s.in_review.sort_by_key(|b| std::cmp::Reverse(b.time));
    s.merged.sort_by_key(|b| std::cmp::Reverse(b.time));
    s
}

/// Days the activity chart covers.
pub const DAYS: usize = 30;

/// Commits a day over the last [`DAYS`] days, oldest first and today last.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Activity {
    pub days: [u32; DAYS],
    /// The history read stops inside the chart: older days may be missing.
    pub partial: bool,
}

impl Activity {
    /// From the commit `times` read (Unix seconds). `stops_at` is the time of the newest
    /// commit whose parents weren't read, none when the whole history was: from there back,
    /// commits may be missing, however old others are that were read from longer branches.
    pub fn of(times: impl IntoIterator<Item = i64>, now: i64, stops_at: Option<i64>) -> Self {
        let mut days = [0u32; DAYS];
        for t in times {
            let age = (now - t).max(0) / 86_400;
            if (age as usize) < DAYS {
                days[DAYS - 1 - age as usize] += 1;
            }
        }
        let partial = stops_at.is_some_and(|t| now - t < (DAYS as i64) * 86_400);
        Self { days, partial }
    }

    pub fn total(&self) -> u32 {
        self.days.iter().sum()
    }

    pub fn active(&self) -> usize {
        self.days.iter().filter(|&&n| n > 0).count()
    }

    /// The chart's caption: `12 commits in 30 days, on 5 days`.
    pub fn words(&self) -> String {
        let (total, active) = (self.total(), self.active());
        format!(
            "{total} commit{} in {DAYS} days, on {active} day{}{}",
            if total == 1 { "" } else { "s" },
            if active == 1 { "" } else { "s" },
            if self.partial {
                " (of the commits read so far)"
            } else {
                ""
            }
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_commits_by_day_and_says_when_the_read_stops_inside_the_chart() {
        let now = 100 * 86_400;
        let a = Activity::of(
            [now - 10, now - 20, now - 86_400 - 5],
            now,
            Some(now - 86_400 - 5),
        );
        assert_eq!(a.days[DAYS - 1], 2);
        assert_eq!(a.days[DAYS - 2], 1);
        assert!(a.partial);
        assert_eq!(
            a.words(),
            "3 commits in 30 days, on 2 days (of the commits read so far)"
        );
        assert!(!Activity::of([now - 10], now, None).partial);
        assert_eq!(
            Activity::of([], now, None).words(),
            "0 commits in 30 days, on 0 days"
        );
    }

    #[test]
    fn a_branch_cut_short_makes_the_count_partial_though_another_reaches_past_the_chart() {
        let now = 100 * 86_400;
        let (cut, old) = (now - 5 * 86_400, now - 60 * 86_400);
        assert!(Activity::of([now - 10, cut, old], now, Some(cut)).partial);
        assert!(!Activity::of([now - 10, cut, old], now, Some(old)).partial);
    }

    #[test]
    fn hanging_branches_come_oldest_first() {
        let b = |name: &str, time| Branch {
            name: name.into(),
            local: true,
            remote: false,
            merged: false,
            time,
        };
        let s = summarize(&[b("new", 9), b("old", 1)], |_| None);
        assert_eq!(
            s.hanging
                .iter()
                .map(|b| b.name.as_str())
                .collect::<Vec<_>>(),
            ["old", "new"]
        );
    }
}
