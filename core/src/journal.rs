//! What arrived in every repo, in the order gitstat saw it: the one record "in flight", "since
//! you looked", the day strip and the runs of work are made from. Kept as a line of JSON each.

use crate::flags::Touched;
use crate::who::{Who, session_link};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

/// How long an entry is kept after it was seen.
pub const KEEP_SECS: i64 = 14 * 86_400;
/// The most entries kept, but for pull requests' events: about 6 MB.
const MAX_ENTRIES: usize = 20_000;
/// The longest a subject, name or branch is kept, in characters.
const MAX_TEXT: usize = 200;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Kind {
    #[default]
    Commit,
    /// A commit with several parents.
    Merge,
    /// Work seen before under another id, after a rebase or an amended message's twin.
    Rewritten,
    /// Pull request `number` merged as commit `oid` (empty when GitHub didn't say).
    Merged { number: u64, oid: String },
    /// Pull request `number`'s checks failed on one head commit.
    Failing { number: u64 },
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Entry {
    /// Its place in the journal: only ever grows.
    pub seq: u64,
    /// When gitstat saw it, Unix seconds.
    pub seen: i64,
    /// There already when its repo was first seen, so never news.
    pub old: bool,
    /// The repo's key: the same for its worktrees and other clones.
    pub repo: String,
    pub kind: Kind,
    /// The commit, or for a pull request's event a name of its own.
    pub id: String,
    /// When it was committed, or happened.
    pub time: i64,
    pub author: String,
    pub who: Who,
    /// A link [`session_link`] let through.
    pub session: Option<String>,
    /// The commit's subject, or the pull request's title.
    pub subject: String,
    pub branch: String,
    /// It arrived on the default branch.
    pub trunk: bool,
    /// By you, by hand: not news to you.
    pub own: bool,
    pub touched: Touched,
    /// Author, author time and subject: the same after a rebase.
    pub print: u64,
}

/// What stays the same of a commit when it is rebased. FNV-1a, as it is kept on disk.
pub fn print(email: &str, time: i64, subject: &str) -> u64 {
    let bytes = email.bytes().chain([0]).chain(time.to_le_bytes());
    bytes
        .chain(subject.bytes())
        .fold(0xcbf2_9ce4_8422_2325, |h, b| {
            (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
        })
}

/// `text` on one line, short and without control characters: what is kept, and shown.
pub fn plain(text: &str) -> String {
    let clean = text.chars().filter(|c| !c.is_control());
    clean.take(MAX_TEXT).collect::<String>().trim().to_string()
}

impl Entry {
    pub fn to_line(&self) -> String {
        let (kind, number, oid) = match &self.kind {
            Kind::Commit => ("commit", None, None),
            Kind::Merge => ("merge", None, None),
            Kind::Rewritten => ("rewritten", None, None),
            Kind::Merged { number, oid } => ("merged", Some(number), Some(oid)),
            Kind::Failing { number } => ("failing", Some(number), None),
        };
        let who = match self.who {
            Who::Agent => "agent",
            Who::Bot => "bot",
            Who::Person => "person",
        };
        let t = &self.touched;
        json!({
            "n": self.seq, "seen": self.seen, "old": self.old, "repo": self.repo,
            "kind": kind, "pr": number, "oid": oid, "id": self.id, "time": self.time,
            "author": self.author, "who": who, "session": self.session,
            "subject": self.subject, "branch": self.branch, "trunk": self.trunk,
            "own": self.own, "print": self.print,
            "did": [t.files, t.added, t.removed, t.tests, t.test_deleted, t.ci, t.manifest],
        })
        .to_string()
    }

    /// `None` for a line that is torn, or no entry of ours.
    pub fn from_line(line: &str) -> Option<Entry> {
        let v: Value = serde_json::from_str(line).ok()?;
        let s = |k: &str| v[k].as_str().map(str::to_string);
        let b = |v: &Value| v.as_bool().unwrap_or(false);
        let kind = match v["kind"].as_str()? {
            "commit" => Kind::Commit,
            "merge" => Kind::Merge,
            "rewritten" => Kind::Rewritten,
            "merged" => Kind::Merged {
                number: v["pr"].as_u64()?,
                oid: s("oid").unwrap_or_default(),
            },
            "failing" => Kind::Failing {
                number: v["pr"].as_u64()?,
            },
            _ => return None,
        };
        let did = &v["did"];
        let n = |i: usize| did[i].as_u64().unwrap_or(0).min(u32::MAX.into()) as u32;
        Some(Entry {
            seq: v["n"].as_u64()?,
            seen: v["seen"].as_i64()?,
            old: b(&v["old"]),
            repo: s("repo")?,
            kind,
            id: s("id")?,
            time: v["time"].as_i64()?,
            author: s("author").unwrap_or_default(),
            who: match v["who"].as_str() {
                Some("agent") => Who::Agent,
                Some("bot") => Who::Bot,
                _ => Who::Person,
            },
            session: v["session"].as_str().and_then(session_link),
            subject: s("subject").unwrap_or_default(),
            branch: s("branch").unwrap_or_default(),
            trunk: b(&v["trunk"]),
            own: b(&v["own"]),
            print: v["print"].as_u64().unwrap_or(0),
            touched: Touched {
                files: n(0),
                added: n(1),
                removed: n(2),
                tests: did[3].as_i64().unwrap_or(0).clamp(-1_000_000, 1_000_000) as i32,
                test_deleted: b(&did[4]),
                ci: b(&did[5]),
                manifest: b(&did[6]),
            },
        })
    }
}

#[derive(Debug, Default)]
pub struct Journal {
    entries: Vec<Entry>,
    by_id: HashMap<String, usize>,
    prints: HashSet<(String, u64)>,
    next: u64,
}

impl Journal {
    /// The journal a file's `lines` hold; ones that don't read are skipped.
    pub fn read<'a>(lines: impl Iterator<Item = &'a str>) -> Journal {
        let mut journal = Journal::default();
        for e in lines.filter_map(Entry::from_line) {
            // Its own places, or none: a file put together by hand can't break the order.
            if e.seq >= journal.next && !journal.by_id.contains_key(&e.id) {
                journal.next = e.seq + 1;
                journal.push(e);
            }
        }
        journal
    }

    fn push(&mut self, e: Entry) {
        self.by_id.insert(e.id.clone(), self.entries.len());
        if e.print != 0 {
            self.prints.insert((e.repo.clone(), e.print));
        }
        self.entries.push(e);
    }

    /// Adds `e` at the end and gives it back as it was entered: `None` when its commit is there
    /// already (another worktree or clone brought it), and as [`Kind::Rewritten`] when its work
    /// is, under another id.
    pub fn add(&mut self, mut e: Entry) -> Option<&Entry> {
        if self.by_id.contains_key(&e.id) {
            return None;
        }
        if e.kind == Kind::Commit && self.prints.contains(&(e.repo.clone(), e.print)) {
            e.kind = Kind::Rewritten;
        }
        e.seq = self.next;
        self.next += 1;
        self.push(e);
        self.entries.last()
    }

    /// Whether there are enough entries past the most kept to be worth dropping.
    pub fn overfull(&self) -> bool {
        self.entries.len() > MAX_ENTRIES + MAX_ENTRIES / 10
    }

    /// Drops what is older than [`KEEP_SECS`], and the oldest commits past the most kept. True
    /// when anything went. Pull requests' events go by age alone: GitHub still names them, so
    /// one dropped sooner would come in again as news.
    pub fn compact(&mut self, now: i64) -> bool {
        let before = self.entries.len();
        let mut extra = before.saturating_sub(MAX_ENTRIES);
        let kept: Vec<Entry> = std::mem::take(&mut self.entries)
            .into_iter()
            .filter(|e| {
                let event = matches!(e.kind, Kind::Merged { .. } | Kind::Failing { .. });
                let spare = !event && extra > 0;
                extra -= usize::from(spare);
                !spare && e.seen >= now - KEEP_SECS
            })
            .collect();
        self.by_id.clear();
        self.prints.clear();
        kept.into_iter().for_each(|e| self.push(e));
        self.entries.len() != before
    }

    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    pub fn get(&self, id: &str) -> Option<&Entry> {
        self.by_id.get(id).map(|&i| &self.entries[i])
    }

    /// The place the next entry gets. Never lower than `at`, so a journal lost from disk
    /// doesn't start again below a mark that was kept.
    pub fn next_at_least(&mut self, at: u64) -> u64 {
        self.next = self.next.max(at);
        self.next
    }

    /// The commits pull requests were merged as: each is its merge, not work of its own.
    pub fn merge_oids(&self) -> HashSet<&str> {
        self.entries
            .iter()
            .filter_map(|e| match &e.kind {
                Kind::Merged { oid, .. } if !oid.is_empty() => Some(oid.as_str()),
                _ => None,
            })
            .collect()
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub fn commit(repo: &str, id: &str, time: i64) -> Entry {
        Entry {
            repo: repo.into(),
            id: id.into(),
            time,
            seen: time,
            subject: format!("do {id}"),
            branch: "b".into(),
            print: print("a@x", time, id),
            ..Default::default()
        }
    }

    #[test]
    fn lines_round_trip_and_torn_ones_are_skipped() {
        let mut e = commit("o/r", "c1", 5);
        e.session = Some("https://claude.ai/code/session_1".into());
        e.who = Who::Agent;
        e.touched.file("tests/a.rs", 3, 9);
        let mut merged = commit("o/r", "merged:o/r#7", 6);
        merged.seq = 1;
        merged.kind = Kind::Merged {
            number: 7,
            oid: "c1".into(),
        };
        let text = format!("{}\nnot json\n{{}}\n{}\n", e.to_line(), merged.to_line());
        let torn = format!("{text}{}", &merged.to_line()[..40]);
        let j = Journal::read(torn.lines());
        assert_eq!(j.entries(), [e.clone(), merged]);
        assert_eq!(j.merge_oids(), HashSet::from(["c1"]));
        // A link in the file is checked again.
        let evil = e.to_line().replace("claude.ai/", "evil.com/");
        assert_eq!(Entry::from_line(&evil).unwrap().session, None);
    }

    #[test]
    fn counts_a_commit_once_and_a_rebased_one_as_rewritten() {
        let mut j = Journal::default();
        assert_eq!(j.add(commit("r", "a", 1)).unwrap().seq, 0);
        assert!(j.add(commit("r", "a", 1)).is_none(), "another worktree");
        let mut again = commit("r", "a2", 1);
        again.print = print("a@x", 1, "a");
        assert_eq!(j.add(again.clone()).unwrap().kind, Kind::Rewritten);
        // The same in another repo is that repo's own.
        again.repo = "s".into();
        again.id = "a3".into();
        assert_eq!(j.add(again).unwrap().kind, Kind::Commit);
    }

    #[test]
    fn compaction_drops_the_old_and_keeps_places() {
        let mut j = Journal::default();
        let day = 86_400;
        j.add(commit("r", "a", 0));
        j.add(commit("r", "b", 10 * day));
        assert!(!j.compact(14 * day));
        assert!(j.compact(14 * day + 1));
        assert!(!j.compact(14 * day + 1));
        assert_eq!(j.get("b").unwrap().seq, 1);
        assert!(j.get("a").is_none());
        assert_eq!(j.add(commit("r", "c", 15 * day)).unwrap().seq, 2);
        assert_eq!(j.next_at_least(9), 9);
        assert_eq!(j.next_at_least(3), 9);
        for i in 0..MAX_ENTRIES + 5 {
            j.add(commit("r", &format!("m{i}"), 15 * day));
        }
        assert!(!j.overfull());
        j.compact(15 * day);
        assert_eq!(j.entries().len(), MAX_ENTRIES);
        assert_eq!(j.entries()[0].id, "m5", "the oldest went");
    }

    #[test]
    fn a_pull_request_isnt_news_again_after_many_commits() {
        let mut j = Journal::default();
        let event = |id: &str, kind| Entry {
            kind,
            ..commit("r", id, 5)
        };
        let oid = "o".to_string();
        let merged = event("merged:r#1", Kind::Merged { number: 1, oid });
        let failing = event("failing:r#2@h", Kind::Failing { number: 2 });
        j.add(merged.clone());
        j.add(failing.clone());
        for i in 0..MAX_ENTRIES {
            j.add(commit("r", &format!("m{i}"), 5));
        }
        assert!(j.compact(6));
        assert_eq!(j.entries().len(), MAX_ENTRIES);
        assert_eq!(j.entries()[2].id, "m2", "the oldest commits went");
        assert!(j.add(merged).is_none() && j.add(failing).is_none());
        // By age they go like the rest.
        assert!(j.compact(6 + KEEP_SECS));
        assert!(j.entries().is_empty());
    }

    #[test]
    fn kept_text_is_one_short_line() {
        assert_eq!(plain(" a\u{1b}[31m\nb\t "), "a[31mb");
        assert_eq!(plain(&"é".repeat(500)).chars().count(), MAX_TEXT);
    }
}
