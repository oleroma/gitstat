//! Puts the "in flight" list together from what is known already: the repos' branches, their
//! pull requests, the journal and the checks. No git call; for a branch checked out somewhere it
//! looks at the times of two small files.

use crate::clash::{Ask, Clash, Found, Live, MAX_BRANCHES, Sure};
use crate::git::RepoStatus;
use crate::github::{Checks, Mergeable, Pr, PrState, unix_time};
use crate::journal::{Place, short};
use gitstat_core::checks::Progress;
use gitstat_core::flags::{Flag, Touched};
use gitstat_core::flight::{
    Facts, LISTED_SECS, Memory, Need, State, changes_at, fingerprint, order, quiet_after, state_of,
    words,
};
use gitstat_core::journal::{Entry, Journal, Kind, plain};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

/// One pull request, or a branch without one.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    /// Names it from one look to the next, for its place on screen and to set it aside.
    pub id: String,
    /// The repo it shows in, as in `AppState::statuses`.
    pub repo: PathBuf,
    pub repo_name: String,
    /// The pull request's title, else the branch.
    pub title: String,
    pub branch: String,
    /// The newest commit, to show in the tree.
    pub tip: String,
    pub number: Option<u64>,
    /// The pull request's page, on github.com only.
    pub url: Option<String>,
    /// The page of the session that made its newest commit with one.
    pub session: Option<String>,
    /// Where the branch is checked out: "Open folder".
    pub folder: Option<PathBuf>,
    pub state: State,
    /// Set aside until it changes: listed with the older ones.
    pub aside: bool,
    /// What it asks of you, such as `checks failed: lint`.
    pub words: String,
    /// What its age is counted from, Unix seconds: since when it needs you, else its last sign.
    pub since: i64,
    /// The last sign of life.
    pub sign: i64,
    /// Its commits the journal knows of.
    pub commits: usize,
    /// How far its checks are, while they run or when one failed.
    pub checks: Option<Progress>,
    pub flags: Vec<Flag>,
    pub clashes: Vec<Clash>,
    /// Commits on the default branch it doesn't have; 0 when not known.
    pub behind: u32,
}

/// The list, in its order: what needs you by the longest wait, then what moves, what is quiet,
/// and the older ones to fold away.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Flight {
    pub rows: Vec<Row>,
    pub needs_you: usize,
    pub working: usize,
    pub quiet: usize,
    pub older: usize,
    /// A repo has more open pull requests than are read.
    pub more: bool,
}

/// Rows shown before the rest fold under one line, unless more need you.
const FIRST: usize = 8;

/// The list as a view shows it: the rows it starts with, and those under the line after them.
#[derive(Debug, Default, PartialEq)]
pub struct Listed<'a> {
    pub first: Vec<&'a Row>,
    pub rest: Vec<&'a Row>,
    /// How many need you, move and are quiet.
    counts: [usize; 3],
    more: bool,
}

impl Listed<'_> {
    pub fn is_empty(&self) -> bool {
        self.first.is_empty() && self.rest.is_empty()
    }

    pub fn needs_you(&self) -> usize {
        self.counts[0]
    }

    /// `In flight · 3 need you · 4 working · 2 quiet`, and that there is more when a repo has
    /// more open pull requests than are read.
    pub fn heading(&self) -> String {
        let need = match self.counts[0] {
            1 => "needs you",
            _ => "need you",
        };
        let words = [need, "working", "quiet"];
        let counts = self.counts.iter().zip(words).filter(|(n, _)| **n > 0);
        let mut parts: Vec<String> = counts.map(|(n, w)| format!("{n} {w}")).collect();
        if self.more {
            parts.push("more on GitHub".into());
        }
        parts.insert(0, "In flight".into());
        parts.join(" · ")
    }
}

/// What the line over `rest` says: `2 more · 9 older`.
pub fn rest_words(rest: &[&Row]) -> String {
    let older = rest.iter().filter(|r| r.is_older()).count();
    [(rest.len() - older, "more"), (older, "older")]
        .into_iter()
        .filter(|(n, _)| *n > 0)
        .map(|(n, words)| format!("{n} {words}"))
        .collect::<Vec<_>>()
        .join(" · ")
}

impl Row {
    fn is_older(&self) -> bool {
        self.aside || self.state == State::Older
    }
}

/// Two branches of one repo that touch the same files.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pair<'a> {
    pub branch: &'a str,
    pub clash: &'a Clash,
}

impl Flight {
    /// The rows `keep` lets through, as a view shows them.
    pub fn listed(&self, keep: impl Fn(&Row) -> bool) -> Listed<'_> {
        let (older, mut first): (Vec<&Row>, Vec<&Row>) =
            (self.rows.iter().filter(|r| keep(r))).partition(|r| r.is_older());
        let count = |f: fn(&State) -> bool| first.iter().filter(|r| f(&r.state)).count();
        let needs_you = count(|s| matches!(s, State::NeedsYou(_)));
        let counts = [
            needs_you,
            count(|s| *s == State::Working),
            count(|s| *s == State::Quiet),
        ];
        let mut rest = first.split_off(first.len().min(FIRST.max(needs_you)));
        rest.extend(older);
        Listed {
            first,
            rest,
            counts,
            more: self.more,
        }
    }

    /// The pairs of `repo`'s branches that clash, or may, each once.
    pub fn clashing(&self, repo: &Path) -> Vec<Pair<'_>> {
        let mut pairs: Vec<Pair> = Vec::new();
        for row in self.rows.iter().filter(|r| r.repo == repo) {
            for clash in row.clashes.iter().filter(|c| c.sure != Sure::Clean) {
                let known = |p: &Pair| p.branch == clash.with && p.clash.with == row.branch;
                if !pairs.iter().any(known) {
                    let branch = &row.branch;
                    pairs.push(Pair { branch, clash });
                }
            }
        }
        pairs
    }
}

/// A repo as the list needs it.
#[derive(Clone, Debug)]
pub struct Repo {
    pub place: Place,
    /// Full refname and commit.
    pub tips: Vec<(String, String)>,
    pub trunk: Option<String>,
    pub unmerged: Vec<String>,
}

impl Repo {
    pub fn new(place: Place, status: &RepoStatus) -> Repo {
        Repo {
            place,
            tips: status.tips.clone(),
            trunk: status.trunk.clone(),
            unmerged: status.unmerged.clone(),
        }
    }

    /// The newest commit of `branch`: where a local and a remote copy differ, the one committed
    /// last, and the remote's when that isn't known.
    fn tip(&self, branch: &str, journal: &Journal) -> Option<&str> {
        let copies = self.tips.iter().filter(|(r, _)| short(r) == Some(branch));
        copies
            .max_by_key(|(r, id)| {
                let time = journal.get(id).map_or(0, |e| e.time);
                (time, r.starts_with("refs/remotes/"))
            })
            .map(|(_, id)| id.as_str())
    }
}

/// What the list is made from.
pub struct Sources<'a> {
    /// By name, so of the clones of one repo the same one always shows its rows.
    pub repos: Vec<&'a Repo>,
    /// By folder.
    pub prs: &'a HashMap<PathBuf, Vec<Pr>>,
    /// The repos GitHub was asked about: one of them without pull requests above is one it
    /// can't show, another account's say.
    pub asked: &'a HashSet<PathBuf>,
    /// Pull requests are read at all, and the last poll could.
    pub prs_on: bool,
    /// By repo key and pull request.
    pub checks: &'a HashMap<(String, u64), (String, Progress)>,
    pub journal: &'a Journal,
    /// By repo key, then branch.
    pub clashes: &'a HashMap<String, HashMap<String, Found>>,
    pub now: i64,
}

/// A place a branch is checked out in.
struct Checkout {
    branch: String,
    folder: Option<PathBuf>,
    /// When its index or HEAD's log last changed.
    sign: i64,
}

fn mtime(file: &Path) -> i64 {
    std::fs::metadata(file)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs() as i64)
}

/// The main folder and every worktree of the repo with this shared git folder, from its files.
fn checkouts(common: &Path) -> Vec<Checkout> {
    let read = |git_dir: &Path, folder: Option<PathBuf>| {
        let head = std::fs::read_to_string(git_dir.join("HEAD")).ok()?;
        Some(Checkout {
            branch: head.trim().strip_prefix("ref: refs/heads/")?.to_string(),
            folder,
            sign: mtime(&git_dir.join("index")).max(mtime(&git_dir.join("logs/HEAD"))),
        })
    };
    let main = common.file_name().is_some_and(|n| n == ".git");
    let main = main.then(|| read(common, common.parent().map(Path::to_path_buf)));
    let trees = std::fs::read_dir(common.join("worktrees"));
    let trees = trees.into_iter().flatten().flatten().filter_map(|e| {
        let link = std::fs::read_to_string(e.path().join("gitdir")).ok()?;
        // Built anew from its parts: git writes `/`, which Explorer doesn't take.
        let folder = Path::new(link.trim()).parent();
        let folder = folder.map(|f| f.components().collect::<PathBuf>());
        read(&e.path(), folder.filter(|f| f.is_absolute()))
    });
    main.flatten().into_iter().chain(trees).collect()
}

/// What building the list also finds out.
pub struct Built {
    pub flight: Flight,
    /// Rows that became ready, for a notification: name, title, and whether checks passed.
    pub ready: Vec<(String, String, bool)>,
    /// When the list next changes by time alone.
    pub next: Option<i64>,
    /// What to compare for clashes, by repo key.
    pub asks: Vec<(PathBuf, String, Ask)>,
}

/// The repo a row is in, and what is looked up once per repo.
struct Around<'a> {
    src: &'a Sources<'a>,
    repo: &'a Repo,
    checkouts: Vec<Checkout>,
    /// The journal's commits of each branch, oldest first.
    work: HashMap<&'a str, Vec<&'a Entry>>,
    /// When a pull request of each branch was last merged.
    merged: HashMap<&'a str, i64>,
}

/// More open pull requests in one repo than this aren't all read.
const PRS_READ: usize = 30;

/// Builds the list. `memory` keeps since when each row is as it is; `shown` are the ids of the
/// rows in the last list whose pull requests this run had read, as only one of them can become
/// ready.
pub fn build(src: &Sources, memory: &mut Memory, shown: &HashSet<String>) -> Built {
    let mut by_key: Vec<Vec<&Repo>> = Vec::new();
    for repo in &src.repos {
        match by_key.iter_mut().find(|g| g[0].place.key == repo.place.key) {
            Some(group) => group.push(repo),
            None => by_key.push(vec![repo]),
        }
    }
    let mut work: HashMap<&str, HashMap<&str, Vec<&Entry>>> = HashMap::new();
    let mut merged: HashMap<&str, HashMap<&str, i64>> = HashMap::new();
    for e in src.journal.entries() {
        match e.kind {
            Kind::Commit => {
                let repo = work.entry(&e.repo).or_default();
                repo.entry(&e.branch).or_default().push(e);
            }
            Kind::Merged { .. } if !e.branch.is_empty() => {
                let repo = merged.entry(&e.repo).or_default();
                let last = repo.entry(&e.branch).or_default();
                *last = e.time.max(*last);
            }
            _ => {}
        }
    }
    let mut out = Built {
        flight: Flight::default(),
        ready: Vec::new(),
        next: None,
        asks: Vec::new(),
    };
    for clones in by_key {
        let prs = clones.iter().find_map(|r| src.prs.get(&r.place.path));
        // Until its pull requests are read, a branch might look like it has none.
        let asked = clones.iter().any(|r| src.asked.contains(&r.place.path));
        if prs.is_none() && !asked && src.prs_on && on_github(clones[0]) {
            continue;
        }
        let prs = prs.map(Vec::as_slice).unwrap_or_default();
        let around: Vec<Around> = clones
            .iter()
            .map(|repo| Around {
                src,
                repo,
                checkouts: checkouts(&repo.place.common),
                work: work
                    .get(repo.place.key.as_str())
                    .cloned()
                    .unwrap_or_default(),
                merged: merged
                    .get(repo.place.key.as_str())
                    .cloned()
                    .unwrap_or_default(),
            })
            .collect();
        out.flight.more |= prs.iter().filter(|p| p.is_open()).count() >= PRS_READ;
        let mut rows: Vec<Row> = Vec::new();
        for pr in prs.iter().filter(|p| p.is_open()) {
            // The clone that has its branch, if one does.
            let has = |a: &&Around| a.has(&pr.head_branch) && !pr.cross_repo;
            let a = around.iter().find(has).unwrap_or(&around[0]);
            rows.push(a.row(&pr.head_branch, Some(pr), memory, &mut out));
        }
        for a in &around {
            for branch in &a.repo.unmerged {
                let done = prs.iter().any(|p| {
                    p.is_for(branch, &a.repo.tips) && (p.is_open() || p.state == PrState::Merged)
                });
                let listed = rows
                    .iter()
                    .any(|r| r.number.is_none() && r.branch == *branch);
                let done = done || a.is_over(branch);
                if !done && !listed && a.sign(branch, None).0 > src.now - LISTED_SECS {
                    rows.push(a.row(branch, None, memory, &mut out));
                }
            }
        }
        out.asks.extend(ask(&around, &rows));
        out.flight.rows.append(&mut rows);
    }
    let ready = State::NeedsYou(Need::Ready);
    for r in out.flight.rows.iter().filter(|r| r.state == ready) {
        let mut prs = src.prs.get(&r.repo).into_iter().flatten();
        let Some(pr) = prs.find(|p| Some(p.number) == r.number) else {
            continue;
        };
        let news = shown.contains(&r.id) && !r.aside;
        // It may turn out to conflict: told when GitHub knows.
        if news && pr.mergeable == Mergeable::Unknown {
            continue;
        }
        if memory.tell(&r.id, &r.tip) && news {
            let passed = pr.checks == Checks::Passing;
            out.ready
                .push((r.repo_name.clone(), r.title.clone(), passed));
        }
    }
    let f = &mut out.flight;
    f.rows
        .sort_by_cached_key(|r| (order(r.state, r.aside, r.since, r.sign), r.id.clone()));
    for r in &f.rows {
        *match r.state {
            _ if r.aside => &mut f.older,
            State::NeedsYou(_) => &mut f.needs_you,
            State::Working => &mut f.working,
            State::Quiet => &mut f.quiet,
            State::Older => &mut f.older,
        } += 1;
    }
    out
}

/// A key that is `owner/name` rather than a folder.
fn on_github(repo: &Repo) -> bool {
    Path::new(&repo.place.key) != repo.place.common
}

/// The live branches of a repo to compare, the most recently alive first.
fn ask(around: &[Around], rows: &[Row]) -> Option<(PathBuf, String, Ask)> {
    let a = &around[0];
    let trunk = a.repo.trunk.as_deref()?;
    let mut live: Vec<&Row> = rows
        .iter()
        .filter(|r| r.state != State::Older && r.repo == a.repo.place.path && !r.tip.is_empty())
        // A fork's commits aren't here.
        .filter(|r| a.has(&r.branch) && r.branch != trunk)
        .collect();
    live.sort_by_key(|r| (std::cmp::Reverse(r.sign), &r.branch));
    live.truncate(MAX_BRANCHES);
    // By name, so that two that take turns being the newest don't ask again.
    live.sort_by_key(|r| &r.branch);
    let live: Vec<Live> = live
        .into_iter()
        .map(|r| Live {
            branch: r.branch.clone(),
            tip: r.tip.clone(),
        })
        .collect();
    let trunk = Live {
        branch: trunk.to_string(),
        tip: a.repo.tip(trunk, a.src.journal)?.to_string(),
    };
    let ask = Ask { trunk, live };
    let path = a.repo.place.path.clone();
    (!ask.live.is_empty()).then(|| (path, a.repo.place.key.clone(), ask))
}

impl Around<'_> {
    fn has(&self, branch: &str) -> bool {
        self.repo.tips.iter().any(|(r, _)| short(r) == Some(branch))
    }

    fn work(&self, branch: &str) -> &[&Entry] {
        self.work.get(branch).map_or(&[], Vec::as_slice)
    }

    /// Whether a pull request of `branch` was merged, and nothing came on it since. The journal
    /// remembers more of them than GitHub is asked for, and the branch may still look unmerged:
    /// a squash leaves its commits where they were.
    fn is_over(&self, branch: &str) -> bool {
        let Some(merged) = self.merged.get(branch) else {
            return false;
        };
        let tip = self.repo.tip(branch, self.src.journal);
        let tip = tip.and_then(|t| self.src.journal.get(t));
        let mut work = self.work(branch).iter().copied().chain(tip);
        work.all(|e| e.time <= *merged)
    }

    /// The last sign of life of `branch`, and how long after it things are quiet.
    fn sign(&self, branch: &str, pr: Option<&Pr>) -> (i64, i64) {
        let now = self.src.now;
        let fork = pr.is_some_and(|p| p.cross_repo);
        let work = if fork { &[] } else { self.work(branch) };
        let times: Vec<i64> = work.iter().map(|e| e.time).collect();
        let tip = self.repo.tip(branch, self.src.journal).filter(|_| !fork);
        // A tip read before may be another branch's work: it is a sign of this one all the same.
        let arrived = tip.and_then(|t| self.src.journal.get(t)).map(|e| e.time);
        let touched = self
            .checkouts
            .iter()
            .filter(|c| c.branch == branch && !fork);
        let sign = arrived.into_iter().chain(touched.map(|c| c.sign)).max();
        match (sign, pr) {
            (Some(s), _) if s > 0 => (s.min(now), quiet_after(&times)),
            // Only GitHub knows of it, or its commits are older than the journal. A comment
            // moves this too, so it doesn't count as someone at work.
            (_, Some(p)) => (unix_time(&p.updated_at).unwrap_or(0).min(now), 0),
            _ => (0, 0),
        }
    }

    fn row(&self, branch: &str, pr: Option<&Pr>, memory: &mut Memory, out: &mut Built) -> Row {
        let (now, key) = (self.src.now, &self.repo.place.key);
        let (mut sign, quiet) = self.sign(branch, pr);
        let known = pr.and_then(|p| self.src.checks.get(&(key.clone(), p.number)));
        // The checks of the head it has now; of one pushed over they say nothing.
        let checks = known
            .filter(|(head, _)| pr.is_some_and(|p| p.head_oid == *head))
            .map(|(_, c)| c.clone());
        if let Some(started) = checks.as_ref().and_then(|c| c.started) {
            sign = sign.max(started.min(now));
        }
        let facts = Facts { pr, sign, quiet };
        let state = state_of(&facts, now);
        let tip = match pr {
            Some(p) if !p.head_oid.is_empty() => p.head_oid.as_str(),
            _ => self.repo.tip(branch, self.src.journal).unwrap_or(""),
        };
        let id = match pr {
            Some(p) => format!("{key}#{}", p.number),
            None => format!("{key} {branch}"),
        };
        let noted = memory.note(&id, state, sign, &fingerprint(tip, pr), now);
        let tick = checks.as_ref().filter(|_| state == State::Working);
        let tick = tick.and_then(|c| c.words_change(now));
        let next = [out.next, changes_at(&facts, now), tick];
        out.next = next.into_iter().flatten().min();
        let fork = pr.is_some_and(|p| p.cross_repo);
        let work = if fork { &[] } else { self.work(branch) };
        let mut touched = Touched::default();
        work.iter().for_each(|e| touched.add(&e.touched));
        let at = self.checkouts.iter().find(|c| c.branch == branch && !fork);
        let clashes = self.src.clashes.get(key).and_then(|c| c.get(branch));
        let clashes = clashes.filter(|_| !fork);
        Row {
            repo: self.repo.place.path.clone(),
            repo_name: self.repo.place.name.clone(),
            title: plain(pr.map_or(branch, |p| &p.title)),
            branch: branch.to_string(),
            tip: tip.to_string(),
            number: pr.map(|p| p.number),
            url: pr
                .filter(|p| p.url.starts_with("https://github.com/"))
                .map(|p| p.url.clone()),
            session: work.iter().rev().find_map(|e| e.session.clone()),
            folder: at.and_then(|c| c.folder.clone()),
            state,
            aside: noted.aside,
            words: words(state, work.len(), pr, checks.as_ref(), now),
            since: match state {
                State::NeedsYou(_) => noted.since,
                _ => sign,
            },
            sign,
            commits: work.len(),
            checks,
            flags: touched.flags(),
            behind: clashes.map_or(0, |c| c.behind),
            clashes: clashes.map(|c| c.clashes.clone()).unwrap_or_default(),
            id,
        }
    }
}

/// Sets the row aside until it changes, or brings it back.
pub fn set_aside(row: &Row, pr: Option<&Pr>, aside: bool, memory: &mut Memory) {
    memory.set_aside(&row.id, aside.then(|| fingerprint(&row.tip, pr)));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::github::tests_pr;
    use gitstat_core::journal::print;

    const NOW: i64 = 1_793_000_000;
    const MIN: i64 = 60;

    fn oid(n: u8) -> String {
        format!("{n:040x}")
    }

    struct World {
        repos: Vec<Repo>,
        prs: HashMap<PathBuf, Vec<Pr>>,
        journal: Journal,
        memory: Memory,
        checks: HashMap<(String, u64), (String, Progress)>,
        clashes: HashMap<String, HashMap<String, Found>>,
        asked: HashSet<PathBuf>,
        shown: HashSet<String>,
    }

    impl World {
        fn new() -> World {
            World {
                repos: vec![repo("api", &[("main", 1), ("feat", 2), ("claude/x", 3)])],
                prs: HashMap::from([("api".into(), Vec::new())]),
                journal: Journal::default(),
                memory: Memory::default(),
                checks: HashMap::new(),
                clashes: HashMap::new(),
                asked: HashSet::new(),
                shown: HashSet::new(),
            }
        }

        fn commit(&mut self, branch: &str, tip: u8, ago: i64) {
            self.journal.add(Entry {
                repo: "o/api".into(),
                id: oid(tip),
                time: NOW - ago,
                branch: branch.into(),
                print: print("", 0, &tip.to_string()),
                session: Some(format!("https://claude.ai/code/session_{tip}")),
                ..Default::default()
            });
        }

        fn at(&mut self, now: i64) -> Built {
            let src = Sources {
                repos: self.repos.iter().collect(),
                prs: &self.prs,
                asked: &self.asked,
                prs_on: true,
                checks: &self.checks,
                journal: &self.journal,
                clashes: &self.clashes,
                now,
            };
            let built = build(&src, &mut self.memory, &self.shown);
            let rows = built.flight.rows.iter();
            self.shown = rows.map(|r| r.id.clone()).collect();
            built
        }

        fn said(&mut self, now: i64) -> Vec<(String, String)> {
            let rows = self.at(now).flight.rows;
            rows.into_iter().map(|r| (r.title, r.words)).collect()
        }
    }

    fn repo(name: &str, branches: &[(&str, u8)]) -> Repo {
        Repo {
            place: Place {
                path: name.into(),
                name: name.into(),
                key: format!("o/{name}"),
                common: format!("/nowhere/{name}/.git").into(),
            },
            tips: branches
                .iter()
                .map(|(b, n)| (format!("refs/remotes/origin/{b}"), oid(*n)))
                .collect(),
            trunk: Some("main".into()),
            unmerged: branches[1..].iter().map(|(b, _)| b.to_string()).collect(),
        }
    }

    fn pr(branch: &str, head: u8) -> Pr {
        Pr {
            number: 7,
            title: "Login".into(),
            url: "https://github.com/o/api/pull/7".into(),
            head_branch: branch.into(),
            head_oid: oid(head),
            checks: Checks::Passing,
            mergeable: Mergeable::Yes,
            ..tests_pr()
        }
    }

    fn said(list: &[(&str, &str)]) -> Vec<(String, String)> {
        list.iter()
            .map(|(a, b)| (a.to_string(), b.to_string()))
            .collect()
    }

    #[test]
    fn lists_pull_requests_and_live_branches() {
        let mut w = World::new();
        w.commit("feat", 2, 20 * MIN);
        w.commit("claude/x", 3, 4 * MIN);
        w.prs.insert("api".into(), vec![pr("feat", 2)]);
        let built = w.at(NOW);
        let rows = &built.flight.rows;
        assert_eq!(rows.len(), 2);
        let ready = &rows[0];
        assert_eq!(
            (ready.title.as_str(), ready.words.as_str()),
            ("Login", "ready")
        );
        assert_eq!(ready.since, NOW - 20 * MIN, "waiting since its last commit");
        assert_eq!(
            ready.url.as_deref(),
            Some("https://github.com/o/api/pull/7")
        );
        assert_eq!(rows[1].words, "working · 1 commit");
        assert!(rows[1].session.as_ref().unwrap().ends_with("session_3"));
        assert_eq!((built.flight.needs_you, built.flight.working), (1, 1));
        assert!(built.ready.is_empty(), "there from the start");
        // The branch goes quiet by time alone, on the second it says.
        let next = built.next.unwrap();
        assert_eq!(next, NOW + 6 * MIN);
        assert_eq!(w.said(next - 1)[1].1, "working · 1 commit");
        assert_eq!(w.said(next)[1].1, "quiet, no pull request");
        // Compared: both live branches, by name.
        let (_, key, ask) = &built.asks[0];
        let names: Vec<&str> = ask.live.iter().map(|l| l.branch.as_str()).collect();
        assert_eq!((key.as_str(), names), ("o/api", vec!["claude/x", "feat"]));
        assert_eq!(ask.trunk.tip, oid(1));
    }

    #[test]
    fn a_branch_waits_for_its_repos_pull_requests_to_be_read() {
        let mut w = World::new();
        w.commit("feat", 2, MIN);
        w.prs.clear();
        assert!(w.said(NOW).is_empty());
        // One GitHub can't show, another account's say: it never will be.
        w.asked.insert("api".into());
        assert_eq!(w.said(NOW), said(&[("feat", "working · 1 commit")]));
        w.asked.clear();
        // No repo of GitHub: there is nothing to wait for.
        w.repos[0].place.key = "/nowhere/api/.git".into();
        w.journal = Journal::default();
        w.journal.add(Entry {
            repo: "/nowhere/api/.git".into(),
            id: oid(2),
            time: NOW - MIN,
            branch: "feat".into(),
            ..Default::default()
        });
        assert_eq!(w.said(NOW), said(&[("feat", "working · 1 commit")]));
        // On GitHub again, and read: no pull request.
        w.journal = Journal::default();
        w.commit("feat", 2, MIN);
        w.repos[0].place.key = "o/api".into();
        w.prs.insert("api".into(), Vec::new());
        assert_eq!(w.said(NOW), said(&[("feat", "working · 1 commit")]));
    }

    #[test]
    fn merged_and_long_gone_branches_arent_listed() {
        let mut w = World::new();
        w.commit("feat", 2, MIN);
        w.commit("claude/x", 3, 4 * 86_400);
        let mut merged = pr("feat", 2);
        merged.state = PrState::Merged;
        w.prs.insert("api".into(), vec![merged]);
        let f = w.at(NOW).flight;
        assert_eq!((f.rows.len(), f.older), (1, 1));
        assert!(w.at(NOW + 11 * 86_400).flight.rows.is_empty());
    }

    /// Of the pull requests merged GitHub is asked for the last thirty alone.
    #[test]
    fn a_branch_whose_merge_only_the_journal_knows_is_over() {
        let mut w = World::new();
        w.commit("feat", 2, 60 * MIN);
        let merged = |branch: &str| Entry {
            repo: "o/api".into(),
            id: format!("merged:{branch}"),
            kind: Kind::Merged {
                number: 5,
                oid: String::new(),
            },
            time: NOW - 30 * MIN,
            branch: branch.into(),
            ..Default::default()
        };
        // A fork's says nothing of your branch.
        w.journal.add(merged(""));
        assert_eq!(w.at(NOW).flight.rows.len(), 1);
        w.journal.add(merged("feat"));
        assert!(w.at(NOW).flight.rows.is_empty());
        // Its name used again.
        w.repos[0].tips[1].1 = oid(9);
        w.commit("feat", 9, MIN);
        assert_eq!(w.at(NOW).flight.rows.len(), 1);
    }

    #[test]
    fn worktrees_and_clones_of_a_repo_are_one() {
        let mut w = World::new();
        w.commit("feat", 2, MIN);
        w.prs.insert("api".into(), vec![pr("claude/x", 3)]);
        let mut second = w.repos[0].clone();
        second.place.path = "api-2".into();
        second.unmerged.push("only-here".into());
        second.tips.push(("refs/heads/only-here".into(), oid(9)));
        w.commit("only-here", 9, MIN);
        w.prs.insert("api-2".into(), vec![pr("claude/x", 3)]);
        w.repos.push(second);
        let rows = w.at(NOW).flight.rows;
        let mut names: Vec<&str> = rows.iter().map(|r| r.branch.as_str()).collect();
        names.sort_unstable();
        assert_eq!(names, ["claude/x", "feat", "only-here"]);
        let here = rows.iter().find(|r| r.branch == "only-here").unwrap();
        assert_eq!(here.repo, Path::new("api-2"));
    }

    #[test]
    fn a_forks_pull_request_shows_only_what_github_says() {
        let mut w = World::new();
        w.commit("feat", 2, MIN);
        let mut fork = pr("feat", 8);
        fork.cross_repo = true;
        fork.updated_at = "2026-11-01T00:00:00Z".into();
        w.prs.insert("api".into(), vec![fork]);
        let rows = w.at(NOW).flight.rows;
        assert_eq!(rows.len(), 2, "your branch of that name is its own row");
        let fork = rows.iter().find(|r| r.number.is_some()).unwrap();
        assert_eq!((fork.commits, fork.words.as_str()), (0, "ready"));
        assert_eq!(
            fork.since,
            unix_time("2026-11-01T00:00:00Z").unwrap().min(NOW)
        );
    }

    #[test]
    fn tells_when_something_becomes_ready_and_only_then() {
        let mut w = World::new();
        w.commit("feat", 2, 0);
        w.prs.insert("api".into(), vec![pr("feat", 2)]);
        assert!(w.at(NOW).ready.is_empty());
        let ready = w.at(NOW + 10 * MIN).ready;
        assert_eq!(ready, [("api".to_string(), "Login".to_string(), true)]);
        assert!(w.at(NOW + 11 * MIN).ready.is_empty());
    }

    /// Its branch looked at in a checkout seems at work again, and GitHub works out anew
    /// whether it merges.
    #[test]
    fn a_pull_request_is_told_ready_once_a_head_and_when_sure() {
        let mut w = World::new();
        w.commit("feat", 2, 0);
        let mut p = pr("feat", 2);
        p.mergeable = Mergeable::Unknown;
        w.prs.insert("api".into(), vec![p]);
        let at = |w: &mut World, minutes| w.at(NOW + minutes * MIN).ready.len();
        assert_eq!(at(&mut w, 0), 0);
        assert_eq!(at(&mut w, 11), 0, "it may conflict");
        w.prs.insert("api".into(), vec![pr("feat", 2)]);
        assert_eq!(at(&mut w, 12), 1);
        let key = ("o/api".to_string(), 7);
        let looked_at = Progress {
            started: Some(NOW + 13 * MIN),
            ..Default::default()
        };
        w.checks.insert(key, (oid(2), looked_at));
        assert_eq!(w.at(NOW + 14 * MIN).flight.working, 1);
        assert_eq!(at(&mut w, 30), 0, "the same head");
        // Checks that failed and pass now are news.
        w.prs.get_mut(Path::new("api")).unwrap()[0].checks = Checks::Failing;
        assert_eq!(at(&mut w, 31), 0);
        w.prs.insert("api".into(), vec![pr("feat", 2)]);
        assert_eq!(at(&mut w, 32), 1);
    }

    #[test]
    fn set_aside_moves_it_to_the_older_ones_until_it_changes() {
        let mut w = World::new();
        w.commit("feat", 2, 60 * MIN);
        w.prs.insert("api".into(), vec![pr("feat", 2)]);
        let row = w.at(NOW).flight.rows.remove(0);
        set_aside(&row, Some(&pr("feat", 2)), true, &mut w.memory);
        let f = w.at(NOW).flight;
        assert!(f.rows[0].aside);
        assert_eq!((f.needs_you, f.older), (0, 1));
        w.prs.get_mut(Path::new("api")).unwrap()[0].checks = Checks::Failing;
        let f = w.at(NOW).flight;
        assert_eq!(
            (f.needs_you, f.rows[0].words.as_str()),
            (1, "checks failed")
        );
    }

    #[test]
    fn checks_of_a_head_pushed_over_say_nothing() {
        let mut w = World::new();
        w.commit("feat", 2, 60 * MIN);
        let mut p = pr("feat", 2);
        p.checks = Checks::Pending;
        w.prs.insert("api".into(), vec![p]);
        let three = Progress {
            done: 3,
            total: 5,
            ends: Some(NOW + 120),
            ..Default::default()
        };
        let key = ("o/api".to_string(), 7);
        w.checks.insert(key.clone(), (oid(2), three.clone()));
        let built = w.at(NOW);
        assert_eq!(built.flight.rows[0].words, "checks 3/5 · 2 min left");
        assert!(built.next.unwrap() < NOW + 120, "the words count down");
        w.checks.insert(key, (oid(4), three));
        assert_eq!(w.at(NOW).flight.rows[0].words, "checks running");
    }

    #[test]
    fn a_checked_out_branch_gives_signs_through_its_worktree() {
        use crate::history::tests::{commit, run, temp_repo};
        use crate::journal::tests::temp_dir;
        let (repo, tree) = (temp_repo("flight"), temp_dir("flight-tree"));
        commit(&repo, "root", &mut 0);
        let path = tree.to_str().unwrap();
        run(&repo, &["worktree", "add", "-q", "-b", "claude/x", path]);
        let all = checkouts(&repo.join(".git"));
        let names: Vec<&str> = all.iter().map(|c| c.branch.as_str()).collect();
        assert_eq!(names, ["main", "claude/x"]);
        // Git may write the long name of a folder Windows gave by a short one.
        let real = |p: &Path| p.canonicalize().unwrap();
        let folders: Vec<&Path> = all.iter().filter_map(|c| c.folder.as_deref()).collect();
        assert_eq!(
            folders.iter().map(|f| real(f)).collect::<Vec<_>>(),
            [real(&repo), real(&tree)]
        );
        #[cfg(windows)]
        assert!(!folders[1].to_str().unwrap().contains('/'));
        assert!(all.iter().all(|c| c.sign > 0));
        for d in [repo, tree] {
            let _ = std::fs::remove_dir_all(d);
        }
    }

    fn row(id: usize, state: State, aside: bool) -> Row {
        Row {
            id: id.to_string(),
            repo: "/dev/api".into(),
            repo_name: "api".into(),
            title: id.to_string(),
            branch: format!("b{id}"),
            tip: String::new(),
            number: None,
            url: None,
            session: None,
            folder: None,
            state,
            aside,
            words: String::new(),
            since: 0,
            sign: 0,
            commits: 0,
            checks: None,
            flags: Vec::new(),
            clashes: Vec::new(),
            behind: 0,
        }
    }

    #[test]
    fn folds_what_is_past_the_first_rows_but_never_what_needs_you() {
        let flight = |n: [usize; 4]| {
            let need = State::NeedsYou(Need::Ready);
            let states = [need, State::Working, State::Quiet, State::Older];
            let rows = states.into_iter().zip(n);
            let rows = rows.flat_map(|(s, n)| (0..n).map(move |_| s));
            Flight {
                rows: rows.enumerate().map(|(i, s)| row(i, s, false)).collect(),
                ..Default::default()
            }
        };
        let said = |n| {
            let f = flight(n);
            let l = f.listed(|_| true);
            assert_eq!(l.first.len() + l.rest.len(), f.rows.len());
            (l.first.len(), l.heading(), rest_words(&l.rest))
        };
        let of = |first, heading: &str, rest: &str| (first, heading.into(), rest.into());
        assert_eq!(said([0; 4]), of(0, "In flight", ""));
        assert_eq!(
            said([1, 2, 0, 0]),
            of(3, "In flight · 1 needs you · 2 working", "")
        );
        let busy = "In flight · 3 need you · 4 working · 3 quiet";
        assert_eq!(said([3, 4, 3, 9]), of(8, busy, "2 more · 9 older"));
        assert_eq!(said([12, 1, 0, 0]).0, 12);
        assert_eq!(said([0, 0, 0, 2]), of(0, "In flight", "2 older"));
        assert!(flight([1, 1, 1, 1]).listed(|_| false).is_empty());
    }

    #[test]
    fn set_aside_counts_as_older() {
        let flight = Flight {
            rows: vec![
                row(0, State::Working, false),
                row(1, State::NeedsYou(Need::Ready), true),
            ],
            more: true,
            ..Default::default()
        };
        let l = flight.listed(|_| true);
        assert_eq!((l.first.len(), l.needs_you()), (1, 0));
        assert_eq!(l.heading(), "In flight · 1 working · more on GitHub");
        assert_eq!(rest_words(&l.rest), "1 older");
    }

    #[test]
    fn a_clash_is_listed_once_from_either_side() {
        let clash = |with: &str, sure| Clash {
            with: with.into(),
            files: vec!["a".into()],
            sure,
        };
        let mut rows = vec![
            row(1, State::Working, false),
            row(2, State::Working, false),
            row(3, State::Working, false),
        ];
        rows[0].clashes = vec![clash("b2", Sure::Conflicts), clash("main", Sure::Conflicts)];
        rows[1].clashes = vec![clash("b1", Sure::Conflicts), clash("b3", Sure::Clean)];
        let flight = Flight {
            rows,
            ..Default::default()
        };
        let said = |repo: &str| -> Vec<(String, String)> {
            let pairs = flight.clashing(Path::new(repo));
            let words = |p: Pair| (p.branch.to_string(), p.clash.with.clone());
            pairs.into_iter().map(words).collect()
        };
        let of = |a: &str, b: &str| (a.to_string(), b.to_string());
        assert_eq!(said("/dev/api"), [of("b1", "b2"), of("b1", "main")]);
        assert!(said("/dev/site").is_empty());
    }
}
