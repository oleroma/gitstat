//! "Since you looked": what the journal holds that you haven't seen, and what counts as looking.

use crate::journal::{Entry, Kind};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

/// A view shown for less than this wasn't looked at.
pub const LOOK_SECS: i64 = 2;
/// Opened again this soon, it still shows what the last look did: a stray click that closes the
/// panel doesn't eat the digest.
pub const AGAIN_SECS: i64 = 2 * 60;
/// The line shows only after being away this long.
pub const AWAY_SECS: i64 = 15 * 60;

/// One look: where the journal was when the view opened, and when it opened and closed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Look {
    pub place: u64,
    pub opened: i64,
    pub closed: i64,
}

/// The last look and the one before it. A mark is a place in the journal, not a time, so a clock
/// set back brings nothing up twice.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Seen {
    pub last: Look,
    pub before: Look,
}

impl Seen {
    /// Everything up to `place` seen, at `now`: how a first run starts.
    pub fn new(place: u64, now: i64) -> Seen {
        let look = Look {
            place,
            opened: now,
            closed: now,
        };
        Seen {
            last: look,
            before: look,
        }
    }

    /// The look a view opened at `opened` compares with.
    pub fn against(&self, opened: i64) -> &Look {
        match (0..AGAIN_SECS).contains(&(opened - self.last.closed)) {
            true => &self.before,
            false => &self.last,
        }
    }

    /// A view that opened at `opened`, with the journal at `place`, closed at `now`: everything
    /// before it opened is seen. What arrived while it was open stays new. True when it counted.
    pub fn looked(&mut self, place: u64, opened: i64, now: i64) -> bool {
        if now - opened < LOOK_SECS {
            return false;
        }
        self.before = *self.against(opened);
        self.last = Look {
            place,
            opened,
            closed: now,
        };
        true
    }

    pub fn to_json(&self) -> Value {
        let look = |l: &Look| json!([l.place, l.opened, l.closed]);
        json!({ "last": look(&self.last), "before": look(&self.before) })
    }

    pub fn from_json(v: &Value) -> Option<Seen> {
        let look = |v: &Value| {
            Some(Look {
                place: v[0].as_u64()?,
                opened: v[1].as_i64()?,
                closed: v[2].as_i64()?,
            })
        };
        Some(Seen {
            last: look(&v["last"])?,
            before: look(&v["before"])?,
        })
    }
}

/// What came in since a look, counted.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    pub commits: usize,
    pub branches: usize,
    pub merged: usize,
    pub failing: usize,
}

/// One word group of the line, so each can have its colour.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    Commits,
    Branches,
    Merged,
    Failing,
}

/// Past this many the count stops: reads stop there too.
const MOST: usize = 2_000;

impl Counts {
    pub fn is_empty(&self) -> bool {
        *self == Counts::default()
    }

    /// `47 commits`, `6 branches`, `3 merged`, `1 failing`, those that aren't 0.
    pub fn parts(&self) -> Vec<(Part, String)> {
        let count = |n: usize, one: &str, many: &str| match n {
            1 => format!("1 {one}"),
            MOST.. => format!("{MOST}+ {many}"),
            _ => format!("{n} {many}"),
        };
        [
            (Part::Commits, self.commits, "commit", "commits"),
            (Part::Branches, self.branches, "branch", "branches"),
            (Part::Merged, self.merged, "merged", "merged"),
            (Part::Failing, self.failing, "failing", "failing"),
        ]
        .into_iter()
        .filter(|p| p.1 > 0)
        .map(|(part, n, one, many)| (part, count(n, one, many)))
        .collect()
    }
}

/// One repo's share.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RepoNews {
    /// Its key.
    pub repo: String,
    pub counts: Counts,
    /// Its newest commit's subject, or a merged or failing pull request's title.
    pub newest: String,
    /// The oldest commit not seen, to glide to.
    pub oldest: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Digest {
    /// When that look began: "Since 14:05".
    pub since: i64,
    /// When it ended: how long you have been away is counted from here.
    pub closed: i64,
    pub counts: Counts,
    /// The most pressing first.
    pub repos: Vec<RepoNews>,
    /// Every commit not seen, by id: the ones that glow.
    pub unseen: HashSet<String>,
}

impl Digest {
    /// What `entries` hold since `look`. `merges` are the commits pull requests were merged as,
    /// and `failing` the pull requests (repo, number) that still fail now.
    pub fn of(
        entries: &[&Entry],
        look: &Look,
        merges: &HashSet<&str>,
        failing: &HashSet<(&str, u64)>,
    ) -> Digest {
        let from = entries.partition_point(|e| e.seq < look.place);
        let mut repos: HashMap<&str, RepoNews> = HashMap::new();
        let mut branches: HashSet<(&str, &str)> = HashSet::new();
        let mut told: HashSet<(&str, u64)> = HashSet::new();
        let mut unseen = HashSet::new();
        for e in entries[from..].iter().filter(|e| !e.old && !e.own) {
            let repo = e.repo.as_str();
            let as_merge = merges.contains(e.id.as_str());
            let mut add = Counts::default();
            match &e.kind {
                Kind::Rewritten => continue,
                Kind::Failing { number } => {
                    if !failing.contains(&(repo, *number)) || !told.insert((repo, *number)) {
                        continue;
                    }
                    add.failing = 1;
                }
                Kind::Merged { .. } => add.merged = 1,
                Kind::Merge | Kind::Commit => {
                    unseen.insert(e.id.clone());
                    // Main merged into a branch is no news, and a pull request's own merge is
                    // counted by the pull request.
                    if e.kind == Kind::Merge && (!e.trunk || as_merge) || as_merge {
                        continue;
                    }
                    if e.kind == Kind::Merge {
                        add.merged = 1;
                    } else {
                        add.commits = 1;
                        add.branches = usize::from(branches.insert((repo, &e.branch)));
                    }
                }
            }
            let news = repos.entry(repo).or_default();
            news.counts.commits += add.commits;
            news.counts.branches += add.branches;
            news.counts.merged += add.merged;
            news.counts.failing += add.failing;
            news.newest.clone_from(&e.subject);
            if add.commits == 1 && news.oldest.is_none() {
                news.oldest = Some(e.id.clone());
            }
        }
        let mut repos: Vec<RepoNews> = repos
            .into_iter()
            .map(|(repo, news)| RepoNews {
                repo: repo.to_string(),
                ..news
            })
            .collect();
        repos.sort_by(|a, b| {
            let rank = |r: &RepoNews| (r.counts.failing, r.counts.commits, r.counts.merged);
            rank(b).cmp(&rank(a)).then_with(|| a.repo.cmp(&b.repo))
        });
        let total = |f: fn(&Counts) -> usize| repos.iter().map(|r| f(&r.counts)).sum();
        Digest {
            since: look.opened,
            closed: look.closed,
            counts: Counts {
                commits: total(|c| c.commits),
                branches: total(|c| c.branches),
                merged: total(|c| c.merged),
                failing: total(|c| c.failing),
            },
            repos,
            unseen,
        }
    }

    /// Whether a view opened at `opened` shows the line: away long enough, and something came.
    pub fn worth_showing(&self, opened: i64) -> bool {
        opened - self.closed >= AWAY_SECS && !self.counts.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::journal::Journal;
    use crate::journal::tests::commit;

    #[test]
    fn a_glance_doesnt_count_and_a_second_look_keeps_the_digest() {
        let mut s = Seen::new(3, 1_000);
        assert!(!s.looked(9, 5_000, 5_001), "under 2 seconds");
        assert_eq!(s, Seen::new(3, 1_000));
        assert_eq!(s.against(5_000).place, 3);
        assert!(s.looked(9, 5_000, 5_002));
        assert_eq!((s.last.place, s.last.opened), (9, 5_000));
        // Within 2 minutes the old mark holds, also through a second look.
        assert_eq!(s.against(5_002 + 119).place, 3);
        assert_eq!(s.against(5_002 + 120).place, 9);
        assert!(s.looked(11, 5_100, 5_110));
        assert_eq!(s.against(5_111).place, 3);
        assert_eq!(s.against(9_000).place, 11);
        // A clock set back.
        assert_eq!(s.against(10).place, 11);
        assert_eq!(Seen::from_json(&s.to_json()), Some(s));
        assert_eq!(Seen::from_json(&json!({"last": [1]})), None);
    }

    fn digest(j: &Journal, place: u64, failing: &[(&str, u64)]) -> Digest {
        let look = Look {
            place,
            opened: 40,
            closed: 100,
        };
        let failing = failing.iter().copied().collect();
        let entries: Vec<&Entry> = j.entries().iter().collect();
        Digest::of(&entries, &look, &j.merge_oids(), &failing)
    }

    #[test]
    fn counts_only_what_is_news() {
        let mut j = Journal::default();
        j.add(commit("r", "seen", 1));
        let mut add = |id: &str, f: &dyn Fn(&mut Entry)| {
            let mut e = commit("r", id, 50);
            e.print = 0;
            f(&mut e);
            j.add(e);
        };
        add("a", &|_| {});
        add("b", &|_| {});
        add("c", &|e| e.branch = "other".into());
        add("mine", &|e| e.own = true);
        add("backlog", &|e| e.old = true);
        add("again", &|e| e.kind = Kind::Rewritten);
        add("squash", &|e| e.trunk = true);
        add("merged:7", &|e| {
            e.kind = Kind::Merged {
                number: 7,
                oid: "squash".into(),
            }
        });
        add("from-main", &|e| e.kind = Kind::Merge);
        add("by-git", &|e| (e.kind, e.trunk) = (Kind::Merge, true));
        // Two failing heads of one pull request are one, and one that passes now is none.
        add("f1", &|e| e.kind = Kind::Failing { number: 8 });
        add("f2", &|e| e.kind = Kind::Failing { number: 8 });
        add("f3", &|e| e.kind = Kind::Failing { number: 9 });
        add("s", &|e| (e.repo, e.branch) = ("s".into(), "x".into()));
        let d = digest(&j, 1, &[("r", 8)]);
        let counts = Counts {
            commits: 4,
            branches: 3,
            merged: 2,
            failing: 1,
        };
        assert_eq!(d.counts, counts);
        let repos: Vec<&str> = d.repos.iter().map(|r| r.repo.as_str()).collect();
        assert_eq!(repos, ["r", "s"]);
        assert_eq!(d.repos[0].oldest.as_deref(), Some("a"));
        assert!(d.unseen.contains("a") && d.unseen.contains("squash"));
        for id in ["seen", "mine", "backlog", "again", "f1"] {
            assert!(!d.unseen.contains(id), "{id}");
        }
        assert!(digest(&j, 99, &[]).counts.is_empty());
    }

    #[test]
    fn the_line_shows_after_a_quarter_of_an_hour() {
        let mut j = Journal::default();
        j.add(commit("r", "a", 1));
        let d = digest(&j, 0, &[]);
        assert!(!d.worth_showing(100 + AWAY_SECS - 1));
        assert!(d.worth_showing(100 + AWAY_SECS));
        assert!(!digest(&j, 1, &[]).worth_showing(9_999), "nothing new");
    }

    #[test]
    fn words_for_one_and_many() {
        let c = Counts {
            commits: 1,
            branches: 1,
            merged: 1,
            failing: 0,
        };
        let words = |c: &Counts| -> Vec<String> { c.parts().into_iter().map(|p| p.1).collect() };
        assert_eq!(words(&c), ["1 commit", "1 branch", "1 merged"]);
        let many = Counts {
            commits: 2_400,
            branches: 2,
            merged: 0,
            failing: 3,
        };
        assert_eq!(words(&many), ["2000+ commits", "2 branches", "3 failing"]);
    }
}
