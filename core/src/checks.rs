//! Checks while they run: how many are done, how long is left and which one failed, and how often
//! to ask GitHub.

use crate::github::{nodes, unix_time};
use serde_json::{Value, json};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RunState {
    Queued,
    Running,
    Passed,
    Failed,
    Cancelled,
    /// Skipped or neutral: done, and no failure.
    Skipped,
}

impl RunState {
    fn done(self) -> bool {
        !matches!(self, RunState::Queued | RunState::Running)
    }
}

/// One check: a job of a workflow, or a status another service set.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CheckRun {
    pub name: String,
    pub state: RunState,
    pub started: Option<i64>,
    pub ended: Option<i64>,
    /// Its page; `https` only.
    pub url: Option<String>,
    /// The workflow it is a job of, when it is one: two may name a job alike.
    pub workflow: String,
}

impl CheckRun {
    /// What its past times are kept by.
    fn kept_as(&self) -> String {
        match self.workflow.is_empty() {
            true => self.name.clone(),
            false => format!("{} / {}", self.workflow, self.name),
        }
    }
}

/// The checks of one commit.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Runs {
    /// The newest run of each name, by the workflow and what set it off.
    pub runs: Vec<CheckRun>,
    /// GitHub has more than were read.
    pub more: bool,
}

/// Checks read per commit.
pub const MAX_CONTEXTS: usize = 50;

/// The fields a `statusCheckRollup` is read with, for [`runs`].
pub fn rollup_fields() -> String {
    format!(
        "statusCheckRollup{{state contexts(first:{MAX_CONTEXTS}){{totalCount nodes{{__typename \
         ...on CheckRun{{name status conclusion startedAt completedAt detailsUrl \
         checkSuite{{workflowRun{{event workflow{{name}}}}}}}} \
         ...on StatusContext{{context state targetUrl createdAt}}}}}}}}"
    )
}

/// The checks of a `statusCheckRollup` read with [`rollup_fields`].
pub fn runs(rollup: &Value) -> Runs {
    let contexts = &rollup["contexts"];
    // Each with what set its workflow off: a push and a pull request both run it.
    let mut found: Vec<(CheckRun, &str)> = Vec::new();
    for n in nodes(contexts) {
        let Some(run) = run(n) else { continue };
        let event = &n["checkSuite"]["workflowRun"]["event"];
        let event = event.as_str().unwrap_or("");
        let same = |(r, e): &(CheckRun, &str)| {
            (&r.name, &r.workflow, *e) == (&run.name, &run.workflow, event)
        };
        // A re-run is a run of its own; one not started yet is the newest there is.
        let when = |r: &CheckRun| r.started.unwrap_or(i64::MAX);
        match found.iter().position(same) {
            Some(i) if when(&found[i].0) <= when(&run) => found[i].0 = run,
            Some(_) => {}
            None => found.push((run, event)),
        }
    }
    Runs {
        more: contexts["totalCount"].as_u64().unwrap_or(0) > MAX_CONTEXTS as u64,
        runs: found.into_iter().map(|(run, _)| run).collect(),
    }
}

fn run(n: &Value) -> Option<CheckRun> {
    let time = |k: &str| n[k].as_str().and_then(unix_time);
    let url = |k: &str| {
        let u = n[k].as_str().filter(|u| u.starts_with("https://"))?;
        (!u.contains(char::is_whitespace)).then(|| u.to_string())
    };
    if let Some(name) = n["context"].as_str() {
        let state = match n["state"].as_str()? {
            "SUCCESS" => RunState::Passed,
            "FAILURE" | "ERROR" => RunState::Failed,
            _ => RunState::Running,
        };
        return Some(CheckRun {
            name: crate::journal::plain(name),
            state,
            started: time("createdAt"),
            ended: None,
            url: url("targetUrl"),
            workflow: String::new(),
        });
    }
    let state = match (n["status"].as_str()?, n["conclusion"].as_str()) {
        ("COMPLETED", Some("SUCCESS")) => RunState::Passed,
        ("COMPLETED", Some("SKIPPED" | "NEUTRAL")) => RunState::Skipped,
        ("COMPLETED", Some("CANCELLED" | "STALE")) => RunState::Cancelled,
        ("COMPLETED", _) => RunState::Failed,
        ("IN_PROGRESS", _) => RunState::Running,
        _ => RunState::Queued,
    };
    Some(CheckRun {
        name: crate::journal::plain(n["name"].as_str()?),
        state,
        started: time("startedAt"),
        ended: time("completedAt"),
        url: url("detailsUrl"),
        workflow: n["checkSuite"]["workflowRun"]["workflow"]["name"]
            .as_str()
            .map(crate::journal::plain)
            .unwrap_or_default(),
    })
}

/// How far a commit's checks are.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Progress {
    pub done: usize,
    pub total: usize,
    /// There are more than were read: `50+`.
    pub more: bool,
    /// When the last one should be done, going by the past; `None` when some name isn't known
    /// well enough, or nothing is left.
    pub ends: Option<i64>,
    /// The first failed one's name and page.
    pub failed: Option<(String, Option<String>)>,
    pub cancelled: bool,
    /// When the last of them to begin did.
    pub started: Option<i64>,
}

impl Progress {
    pub fn of(runs: &Runs, past: &Past, repo: &str, now: i64) -> Progress {
        let left = runs.runs.iter().filter(|r| !r.state.done());
        // They run side by side: the last to end counts, not the sum.
        let ends: Option<Vec<i64>> = left
            .map(|r| {
                let usual = past.usual(repo, &r.kept_as())?;
                let start = r.started.filter(|_| r.state == RunState::Running);
                Some(start.map_or(now, |s| s.min(now)) + usual)
            })
            .collect();
        let has = |s: RunState| runs.runs.iter().find(|r| r.state == s);
        Progress {
            done: runs.runs.iter().filter(|r| r.state.done()).count(),
            total: runs.runs.len(),
            more: runs.more,
            ends: ends.and_then(|e| e.into_iter().max()),
            failed: has(RunState::Failed).map(|r| (r.name.clone(), r.url.clone())),
            cancelled: has(RunState::Cancelled).is_some(),
            started: runs.runs.iter().filter_map(|r| r.started).max(),
        }
    }

    /// The part done, for the ring.
    pub fn share(&self) -> f32 {
        self.done as f32 / self.total.max(1) as f32
    }

    /// `checks 3/5 · 2 min left`, `checks 4/5 · longer than usual`, or `checks 3/5`.
    pub fn words(&self, now: i64) -> String {
        let plus = if self.more { "+" } else { "" };
        let count = format!("checks {}/{}{plus}", self.done, self.total);
        match self.ends.map(|e| e - now) {
            Some(..0) => format!("{count} · longer than usual"),
            Some(s @ 0..60) => format!("{count} · {s} s left"),
            Some(s) => format!("{count} · {} min left", (s + 30) / 60),
            None => count,
        }
    }

    /// When [`Progress::words`] next reads otherwise.
    pub fn words_change(&self, now: i64) -> Option<i64> {
        let left = self.ends? - now;
        match left {
            ..0 => None,
            // Every ten seconds near the end, else at the next whole minute.
            0..60 => Some(now + (left % 10) + 1),
            _ => Some(now + (left + 30) % 60 + 1),
        }
    }
}

/// How long each check took lately, by repo and name: the last [`Past::KEEP`] that passed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Past(BTreeMap<String, BTreeMap<String, Times>>);

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Times {
    /// When the newest of them ended, so it isn't taken in twice.
    last: i64,
    secs: Vec<i64>,
}

impl Past {
    const KEEP: usize = 10;
    /// Fewer than this say nothing.
    const ENOUGH: usize = 3;
    /// Names kept per repo; one with names made up on every run must not fill the disk.
    const NAMES: usize = 100;

    /// Takes in the passed checks of `runs`. True when it learned something.
    pub fn learn(&mut self, repo: &str, runs: &Runs) -> bool {
        let mut learned = false;
        for r in runs.runs.iter().filter(|r| r.state == RunState::Passed) {
            let (Some(start), Some(end)) = (r.started, r.ended) else {
                continue;
            };
            let names = self.0.entry(repo.to_string()).or_default();
            let name = r.kept_as();
            if names.len() >= Self::NAMES && !names.contains_key(&name) {
                continue;
            }
            let t = names.entry(name).or_default();
            if end <= t.last || end < start {
                continue;
            }
            t.last = end;
            t.secs.push(end - start);
            let extra = t.secs.len().saturating_sub(Self::KEEP);
            t.secs.drain(..extra);
            learned = true;
        }
        learned
    }

    /// The middle one of the last durations of `name`.
    fn usual(&self, repo: &str, name: &str) -> Option<i64> {
        let mut secs = self.0.get(repo)?.get(name)?.secs.clone();
        secs.sort_unstable();
        (secs.len() >= Self::ENOUGH).then(|| secs[secs.len() / 2])
    }

    pub fn to_json(&self) -> Value {
        let times = |t: &Times| json!([t.last, t.secs]);
        let names = |n: &BTreeMap<String, Times>| -> Value {
            n.iter().map(|(k, t)| (k.clone(), times(t))).collect()
        };
        self.0.iter().map(|(k, n)| (k.clone(), names(n))).collect()
    }

    pub fn from_json(v: &Value) -> Past {
        let times = |v: &Value| Times {
            last: v[0].as_i64().unwrap_or(0),
            secs: v[1]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|s| s.as_i64().filter(|s| *s >= 0))
                .take(Self::KEEP)
                .collect(),
        };
        let map = |v: &Value| v.as_object().cloned().into_iter().flatten();
        Past(
            map(v)
                .map(|(repo, names)| (repo, map(&names).map(|(n, t)| (n, times(&t))).collect()))
                .collect(),
        )
    }
}

/// Who wants to know about checks that run.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Audience {
    /// The panel or the window is open.
    pub view: bool,
    /// A notification about them is on.
    pub notify: bool,
}

/// GitHub allows 5,000 points an hour; with fewer than this left only the slow poll goes on.
pub const LOW_POINTS: u64 = 500;
/// After a push, GitHub needs a moment to start the checks.
pub const AFTER_PUSH_SECS: u64 = 20;

/// Seconds until the next light ask while something is `pending`; `None` for not at all.
/// `failures` asks in a row that went wrong slow it down.
pub fn ask_every(pending: bool, who: Audience, points: Option<u64>, failures: u32) -> Option<u64> {
    if !pending || points.is_some_and(|p| p < LOW_POINTS) {
        return None;
    }
    let every = match who {
        Audience { view: true, .. } => 20,
        Audience { notify: true, .. } => 60,
        _ => return None,
    };
    Some((every << failures.min(5)).min(600))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(name: &str, status: &str, conclusion: Option<&str>, at: [u32; 2]) -> Value {
        let time = |m: u32| (m > 0).then(|| format!("2026-11-01T10:{m:02}:00Z"));
        json!({"__typename": "CheckRun", "name": name, "status": status, "conclusion": conclusion,
               "startedAt": time(at[0]), "completedAt": time(at[1]),
               "detailsUrl": "https://github.com/o/r/actions/runs/1/job/2"})
    }

    fn rollup(nodes: Vec<Value>) -> Value {
        json!({"state": "PENDING", "contexts": {"totalCount": nodes.len(), "nodes": nodes}})
    }

    fn at(minute: i64) -> i64 {
        unix_time("2026-11-01T10:00:00Z").unwrap() + minute * 60
    }

    /// `name` having taken each of these minutes.
    fn past(name: &str, minutes: &[u32]) -> Past {
        let mut p = Past::default();
        for (i, m) in minutes.iter().enumerate() {
            let start = i as u32 * 10 + 1;
            let one = check(name, "COMPLETED", Some("SUCCESS"), [start, start + m]);
            assert!(p.learn("r", &runs(&rollup(vec![one.clone()]))));
            assert!(!p.learn("r", &runs(&rollup(vec![one]))), "once each");
        }
        p
    }

    #[test]
    fn the_fields_are_balanced_and_read_only() {
        let q = rollup_fields();
        assert_eq!(q.matches('{').count(), q.matches('}').count());
        assert!(!q.to_lowercase().contains("mutation"));
    }

    #[test]
    fn reads_every_state() {
        let r = runs(&rollup(vec![
            check("ok", "COMPLETED", Some("SUCCESS"), [1, 2]),
            check("bad", "COMPLETED", Some("TIMED_OUT"), [1, 2]),
            check("skip", "COMPLETED", Some("SKIPPED"), [1, 1]),
            check("stop", "COMPLETED", Some("CANCELLED"), [1, 1]),
            check("run", "IN_PROGRESS", None, [1, 0]),
            check("wait", "QUEUED", None, [0, 0]),
            json!({"__typename": "StatusContext", "context": "ci/x", "state": "ERROR",
                   "targetUrl": "http://plain", "createdAt": "2026-11-01T10:01:00Z"}),
            json!({"__typename": "Odd"}),
        ]));
        use RunState::*;
        let states: Vec<RunState> = r.runs.iter().map(|r| r.state).collect();
        assert_eq!(
            states,
            [Passed, Failed, Skipped, Cancelled, Running, Queued, Failed]
        );
        assert_eq!(r.runs[6].url, None, "https only");
        let p = Progress::of(&r, &Past::default(), "r", at(2));
        assert_eq!((p.done, p.total, p.ends), (5, 7, None));
        assert_eq!(p.failed.as_ref().unwrap().0, "bad");
        assert!(p.cancelled && !p.more);
        assert_eq!(p.words(at(2)), "checks 5/7");
        let none = Progress::of(&runs(&Value::Null), &Past::default(), "r", 0);
        assert_eq!((none.done, none.total, none.share()), (0, 0, 0.0));
    }

    #[test]
    fn jobs_of_one_name_in_two_workflows_are_two() {
        let of = |mut n: Value, workflow: &str, event: &str| {
            n["checkSuite"] =
                json!({"workflowRun": {"event": event, "workflow": {"name": workflow}}});
            n
        };
        let failed = check("build", "COMPLETED", Some("FAILURE"), [1, 2]);
        let passed = check("build", "COMPLETED", Some("SUCCESS"), [3, 4]);
        let r = runs(&rollup(vec![
            of(failed.clone(), "ci", "push"),
            of(passed.clone(), "docs", "push"),
            of(passed.clone(), "ci", "pull_request"),
        ]));
        let p = Progress::of(&r, &Past::default(), "r", at(5));
        assert_eq!((p.done, p.total), (3, 3));
        assert_eq!(p.failed.unwrap().0, "build");
        // Run again, it is the same one.
        let again = vec![of(failed, "ci", "push"), of(passed, "ci", "push")];
        assert_eq!(runs(&rollup(again)).runs.len(), 1);
    }

    #[test]
    fn a_rerun_replaces_the_run_before() {
        let old = check("a", "COMPLETED", Some("FAILURE"), [1, 2]);
        let new = check("a", "IN_PROGRESS", None, [5, 0]);
        for order in [vec![old.clone(), new.clone()], vec![new, old.clone()]] {
            let r = runs(&rollup(order));
            assert_eq!(r.runs.len(), 1);
            assert_eq!(r.runs[0].state, RunState::Running);
        }
        let queued = check("a", "QUEUED", None, [0, 0]);
        assert_eq!(
            runs(&rollup(vec![queued, old])).runs[0].state,
            RunState::Queued
        );
    }

    #[test]
    fn time_left_is_the_longest_one_not_the_sum() {
        let mut p = past("a", &[4, 9, 5]);
        for (repo, names) in past("b", &[2, 2, 2]).0 {
            p.0.get_mut(&repo).unwrap().extend(names);
        }
        // a started at 10:01 and usually takes 5; b is queued and takes 2.
        let r = runs(&rollup(vec![
            check("a", "IN_PROGRESS", None, [1, 0]),
            check("b", "QUEUED", None, [0, 0]),
            check("c", "COMPLETED", Some("SUCCESS"), [1, 2]),
        ]));
        let now = at(3);
        let got = Progress::of(&r, &p, "r", now);
        assert_eq!(got.ends, Some(at(6)));
        assert_eq!(got.words(now), "checks 1/3 · 3 min left");
        assert_eq!(got.words(at(6) - 9), "checks 1/3 · 9 s left");
        assert_eq!(got.words(at(6) + 1), "checks 1/3 · longer than usual");
        let change = got.words_change(now).unwrap();
        assert_eq!(got.words(change - 1), got.words(now));
        assert_ne!(got.words(change), got.words(now));
        assert_eq!(got.words_change(at(7)), None);
        // Two runs aren't enough to go by.
        let got = Progress::of(&r, &past("a", &[4, 9]), "r", now);
        assert_eq!(got.ends, None);
    }

    #[test]
    fn the_past_is_short_and_survives_the_disk() {
        let p = past("a", &[1, 2, 3]);
        assert_eq!(Past::from_json(&p.to_json()), p);
        assert_eq!(Past::from_json(&json!([1])), Past::default());
        let mut p = Past::default();
        for i in 0..200 {
            let mut one = check("x", "COMPLETED", Some("SUCCESS"), [1, 2]);
            one["name"] = json!(format!("made-up-{i}"));
            p.learn("r", &runs(&rollup(vec![one])));
        }
        assert_eq!(p.0["r"].len(), Past::NAMES);
    }

    #[test]
    fn asks_often_only_while_someone_looks() {
        let who = |view, notify| Audience { view, notify };
        assert_eq!(ask_every(false, who(true, true), None, 0), None);
        assert_eq!(ask_every(true, who(false, false), None, 0), None);
        assert_eq!(ask_every(true, who(true, false), Some(500), 0), Some(20));
        assert_eq!(ask_every(true, who(false, true), None, 0), Some(60));
        assert_eq!(ask_every(true, who(true, true), Some(499), 0), None);
        assert_eq!(ask_every(true, who(true, true), None, 2), Some(80));
        assert_eq!(ask_every(true, who(false, true), None, 99), Some(600));
    }
}
