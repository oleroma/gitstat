//! What a fleet of agents did and what waits for you, across all repos: the in flight list,
//! what came in since you looked, the day's bars, the runs of work, and red default branches.
//!
//! One thread keeps the journal and works all of it out; the app gets a finished [`Fleet`] when
//! something in it changed, and the views read that as it is. Nothing here writes to a repo or to
//! GitHub, and it wakes up by itself only when time alone changes what is shown.

use crate::clash::{Ask, Clashes, Found, Looked};
use crate::flight::{self, Flight, Repo, Row, Sources};
use crate::git::RepoStatus;
use crate::github::{Checks, Pr, Report, Trunk};
use crate::journal::{Place, Store, load_json, save};
use crate::state::unix_now;
use gitstat_core::checks::{Past, Progress};
use gitstat_core::day::{Day, Work};
use gitstat_core::digest::{Digest, Seen};
use gitstat_core::flight::Memory;
use gitstat_core::journal::{Kind, plain};
use gitstat_core::runs::{self, Merge, Run, runs};
use gitstat_core::who::Who;
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

/// How far back the runs of work go, and how many there are at most.
pub const RUNS_SECS: i64 = 2 * 86_400;
pub const MAX_RUNS: usize = 200;
/// The least time between two looks for clashes in one repo, while a view is open and while
/// none is.
const CLASH_EVERY: i64 = 60;
const CLASH_EVERY_UNSEEN: i64 = 10 * 60;
/// How soon what git gave no answer to is asked again: twice as long after each failure in a
/// row, up to the second.
const RETRY_SECS: i64 = 60;
const LONGEST_RETRY_SECS: i64 = 3_600;
/// The least time between two states worked out, but for what you did yourself: commits that
/// pour in are taken together.
const BUILD_GAP: Duration = Duration::from_millis(250);
/// A default branch that failed counts as fine once its commits have had no checks for this
/// long: a new commit has none at first, and one may touch nothing they run for.
const NO_CHECKS_SECS: i64 = 6 * 3_600;
/// The longest gitstat's quitting waits for the fleet.
const LONGEST_FINISH: Duration = Duration::from_secs(3);

/// A default branch whose checks fail.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MainFailing {
    pub branch: String,
    /// The first commit seen failing, and when it was seen.
    pub began: String,
    pub since: i64,
    /// The failed job's name and page, once known.
    pub job: Option<(String, Option<String>)>,
}

impl MainFailing {
    /// What the repo's row says of itself: `main failing`, then how it stands (`label`) when
    /// it isn't `synced`.
    pub fn label(&self, label: &str, synced: bool) -> String {
        match synced {
            true => format!("{} failing", self.branch),
            false => format!("{} failing · {label}", self.branch),
        }
    }

    /// The same at length: `Checks on main fail since 1a2b3c4, 2h ago: lint`.
    pub fn detail(&self, now: i64) -> String {
        let commit: String = self.began.chars().take(7).collect();
        let ago = match crate::history::ago(now, self.since) {
            ago if ago == "now" => "just now".to_string(),
            ago => format!("{ago} ago"),
        };
        let job = self.job.as_ref().map(|(name, _)| format!(": {name}"));
        let branch = &self.branch;
        let job = job.unwrap_or_default();
        format!("Checks on {branch} fail since {commit}, {ago}{job}")
    }
}

/// A run of work with what the views show beside it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunRow {
    pub run: Run,
    pub repo: PathBuf,
    pub repo_name: String,
    /// Its pull request's title, else its branch, else its newest subject.
    pub title: String,
    pub url: Option<String>,
}

/// Everything worked out, ready to draw. Compared whole, so the app hears only of changes.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Fleet {
    pub flight: Flight,
    /// What came in since the last look, and since the one before it: see [`Fleet::digest`].
    digests: [Digest; 2],
    seen: Seen,
    /// Each repo of `digest().repos` and the runs: its folder and name, by key.
    pub places: HashMap<String, (PathBuf, String)>,
    pub day: Day,
    /// The last to end first.
    pub runs: Vec<RunRow>,
    /// By folder.
    pub main_failing: HashMap<PathBuf, MainFailing>,
    /// What came in while gitstat was off is in: the first fetch of every repo has ended. Before
    /// that a digest may lack it, so whether to show one isn't settled yet, and a look that ends
    /// before it marks nothing as seen.
    pub news_in: bool,
    /// A poll of GitHub's pull requests has ended in this run (or they are turned off), so
    /// `flight.needs_you` is as good as it gets: before that it is short of them or goes by the
    /// last run's.
    pub prs_known: bool,
}

impl Fleet {
    /// What a view that opened at `opened` shows as new: against the last look, or the one
    /// before when that was a moment ago. Show the line when it is
    /// [`worth_showing`](Digest::worth_showing); its `unseen` commits glow either way.
    pub fn digest(&self, opened: i64) -> &Digest {
        let last = self.seen.against(opened) == &self.seen.last;
        &self.digests[usize::from(!last)]
    }

    /// When you last looked, for the line in the day's bars.
    pub fn last_looked(&self) -> i64 {
        self.seen.last.closed
    }

    /// The runs that ended after `since` as Markdown, for the clipboard.
    pub fn markdown(&self, since: i64) -> String {
        let rows: Vec<&RunRow> = self.runs.iter().filter(|r| r.run.end >= since).collect();
        let titled: Vec<Run> = rows
            .iter()
            .map(|r| Run {
                subject: r.title.clone(),
                ..r.run.clone()
            })
            .collect();
        let name = |key: &str| self.places.get(key).map_or(key.into(), |p| p.1.clone());
        runs::markdown(&titled, name, |run| {
            let same = |r: &&&RunRow| r.run.ids == run.ids && r.run.end == run.end;
            rows.iter().find(same).and_then(|r| r.url.clone())
        })
    }
}

enum Cmd {
    Status(Box<RepoStatus>),
    /// The repos there are.
    Keep(Vec<PathBuf>),
    Github(Box<Report>),
    Prs(bool),
    /// The pull requests the last run left.
    Restored(HashMap<PathBuf, Vec<Pr>>),
    /// The first fetch of every repo has ended.
    Swept,
    /// What a look for clashes found, by the repo's key and what was asked.
    Looked(String, Ask, Looked),
    Opened(i64),
    Closed(i64),
    Aside(String, bool),
    /// Writes all there is to keep, says so, and ends.
    Finish(mpsc::Sender<()>),
    Shutdown,
}

/// The fleet's thread.
pub struct Worker {
    tx: mpsc::Sender<Cmd>,
}

impl Worker {
    /// `sink` gets each new state and the lines of what became ready for you since the last.
    /// `dir` is gitstat's data folder.
    pub fn start(dir: PathBuf, sink: impl Fn(Arc<Fleet>, Vec<String>) + Send + 'static) -> Worker {
        let (tx, rx) = mpsc::channel();
        let looks = look_for_clashes(dir.join("merge"), tx.clone());
        let _ = thread::Builder::new()
            .name("gitstat-fleet".into())
            .spawn(move || run(Desk::open(&dir, unix_now()), rx, looks, sink));
        Worker { tx }
    }

    /// A repo's status that isn't the one it had.
    pub fn status(&self, status: RepoStatus) {
        let _ = self.tx.send(Cmd::Status(Box::new(status)));
    }

    pub fn keep(&self, repos: Vec<PathBuf>) {
        let _ = self.tx.send(Cmd::Keep(repos));
    }

    pub fn github(&self, report: Report) {
        let _ = self.tx.send(Cmd::Github(Box::new(report)));
    }

    /// Whether pull requests are read at all.
    pub fn prs(&self, on: bool) {
        let _ = self.tx.send(Cmd::Prs(on));
    }

    /// The pull requests the last run left, to show until GitHub is read: nothing in them is
    /// news. After [`Worker::prs`].
    pub fn restored(&self, prs: HashMap<PathBuf, Vec<Pr>>) {
        let _ = self.tx.send(Cmd::Restored(prs));
    }

    /// The first fetch of every repo has ended, and its status was sent.
    pub fn swept(&self) {
        let _ = self.tx.send(Cmd::Swept);
    }

    /// Ends the thread and waits until all it keeps is written, though not for ever.
    pub fn finish(&self) {
        let (done, wait) = mpsc::channel();
        let _ = self.tx.send(Cmd::Finish(done));
        let _ = wait.recv_timeout(LONGEST_FINISH);
    }

    /// The panel or the window opened, the first of them.
    pub fn opened(&self, at: i64) {
        let _ = self.tx.send(Cmd::Opened(at));
    }

    /// The last of them closed.
    pub fn closed(&self, at: i64) {
        let _ = self.tx.send(Cmd::Closed(at));
    }

    /// Sets a row (its `id`) aside until it changes, or brings it back.
    pub fn set_aside(&self, id: String, aside: bool) {
        let _ = self.tx.send(Cmd::Aside(id, aside));
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        let _ = self.tx.send(Cmd::Shutdown);
    }
}

/// For the thread that looks for clashes, one repo at a time.
enum Look {
    At(PathBuf, String, Ask),
    /// The repos there are.
    Keep(Vec<PathBuf>),
}

/// Starts the thread that looks for clashes, which can take many git calls: the rest doesn't
/// wait for them. It answers with [`Cmd::Looked`] and ends when nothing can ask it any more.
fn look_for_clashes(dir: PathBuf, tx: mpsc::Sender<Cmd>) -> mpsc::Sender<Look> {
    let (looks, asked) = mpsc::channel();
    let look = move || {
        let mut clashes = Clashes::new(dir);
        for look in asked {
            match look {
                Look::At(path, key, ask) => {
                    let looked = clashes.look(&path, &ask);
                    let _ = tx.send(Cmd::Looked(key, ask, looked));
                }
                Look::Keep(repos) => clashes.forget(|p| repos.iter().any(|r| r == p)),
            }
        }
    };
    let _ = thread::Builder::new()
        .name("gitstat-clashes".into())
        .spawn(look);
    looks
}

fn run(
    mut desk: Desk,
    rx: mpsc::Receiver<Cmd>,
    looks: mpsc::Sender<Look>,
    sink: impl Fn(Arc<Fleet>, Vec<String>),
) {
    let mut last = Fleet::default();
    let mut wait = Duration::MAX;
    let mut built: Option<Instant> = None;
    loop {
        let mut cmd = match wait {
            Duration::MAX => rx.recv().map_err(|_| RecvTimeoutError::Disconnected),
            wait => rx.recv_timeout(wait),
        };
        // Everything that is waiting, then one state for all of it.
        let mut yours = false;
        loop {
            match cmd {
                Ok(Cmd::Finish(done)) => {
                    desk.flush(unix_now());
                    let _ = done.send(());
                    return;
                }
                Ok(Cmd::Shutdown) | Err(RecvTimeoutError::Disconnected) => {
                    desk.flush(unix_now());
                    return;
                }
                Ok(c) => {
                    yours |= matches!(c, Cmd::Aside(..) | Cmd::Opened(_) | Cmd::Closed(_));
                    if let Cmd::Keep(repos) = &c {
                        let _ = looks.send(Look::Keep(repos.clone()));
                    }
                    desk.take(c, unix_now());
                }
                Err(RecvTimeoutError::Timeout) => break,
            }
            let left = built.map_or(Duration::ZERO, |at| BUILD_GAP.saturating_sub(at.elapsed()));
            cmd = match yours || left.is_zero() {
                true => rx.try_recv().map_err(|_| RecvTimeoutError::Timeout),
                false => rx.recv_timeout(left),
            };
        }
        let now = unix_now();
        desk.read_again(now);
        let (fleet, ready) = desk.build(now);
        built = Some(Instant::now());
        if fleet != last || !ready.is_empty() {
            sink(Arc::new(fleet.clone()), ready);
            last = fleet;
        }
        desk.flush(now);
        if let Some((path, key, ask)) = desk.next_look(now) {
            let _ = looks.send(Look::At(path, key, ask));
        }
        wait = desk.wait(unix_now());
    }
}

/// What the thread works with.
struct Desk {
    dir: PathBuf,
    store: Store,
    seen: Seen,
    /// The view that is open: the journal's place when it opened, and when.
    open: Option<(u64, i64)>,
    memory: Memory,
    /// The first fetch of every repo has ended.
    swept: bool,
    /// Each red default branch by repo key.
    red: BTreeMap<String, Red>,
    past: Past,
    /// By folder.
    repos: HashMap<PathBuf, Repo>,
    places: HashMap<PathBuf, (Option<crate::repo_config::Stamp>, Place)>,
    /// The statuses git gave no answer about in time.
    unread: HashMap<PathBuf, Unread>,
    prs: HashMap<PathBuf, Vec<Pr>>,
    /// The repos whose `prs` are the last run's: shown, and no news.
    old_prs: HashSet<PathBuf>,
    /// The repos GitHub was asked about.
    asked: HashSet<PathBuf>,
    trunks: HashMap<PathBuf, Trunk>,
    prs_on: bool,
    /// A poll of this run has ended, whether or not it could read them.
    prs_read: bool,
    /// The poll under way has read some repo's.
    answered: bool,
    /// The last poll could read no repo's: a branch isn't held back for them.
    prs_failed: bool,
    /// By repo key and pull request, with the head they are of.
    checks: HashMap<(String, u64), (String, Progress)>,
    /// The failed job of each default branch, by repo key, with its commit.
    trunk_job: HashMap<String, (String, (String, Option<String>))>,
    /// By repo key: what was compared, and when. Nothing when that isn't finished.
    compared: HashMap<String, (Option<Ask>, i64)>,
    /// A look for clashes is under way.
    looking: bool,
    asks: Vec<(PathBuf, String, Ask)>,
    found: HashMap<String, HashMap<String, Found>>,
    rows: Vec<Row>,
    /// The ids of those whose pull requests this run read.
    shown: HashSet<String>,
    /// When time alone next changes something.
    next: Option<i64>,
    /// `inflight.json` as it was last written.
    saved: String,
}

/// A status git gave no answer about in time.
struct Unread {
    status: RepoStatus,
    /// When to ask again.
    at: i64,
    /// How long that was from the last try.
    wait: i64,
}

/// A default branch that fails.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Red {
    /// The first commit seen failing, and when it was seen.
    began: String,
    since: i64,
    /// Since when its newest commits have had no checks at all.
    unchecked: Option<i64>,
}

impl Red {
    fn to_json(&self) -> Value {
        json!([self.began, self.since, self.unchecked])
    }

    fn from_json(v: &Value) -> Option<Red> {
        Some(Red {
            began: v[0].as_str()?.to_string(),
            since: v[1].as_i64()?,
            unchecked: v[2].as_i64(),
        })
    }
}

const INFLIGHT: &str = "inflight.json";
const SEEN: &str = "seen.json";
const CHECKS: &str = "checks.json";

impl Desk {
    /// Anything missing or unreadable starts afresh, with everything seen.
    fn open(dir: &Path, now: i64) -> Desk {
        let mut store = Store::open(dir, now);
        let seen = load_json(&dir.join(SEEN)).and_then(|v| Seen::from_json(&v));
        let seen = seen.unwrap_or_else(|| {
            let seen = Seen::new(store.journal.next_at_least(0), now);
            save(&dir.join(SEEN), seen.to_json().to_string().as_bytes());
            seen
        });
        store.journal.next_at_least(seen.last.place);
        let inflight = load_json(&dir.join(INFLIGHT)).unwrap_or_default();
        let red = inflight["red"].as_object().into_iter().flatten();
        Desk {
            dir: dir.to_path_buf(),
            store,
            seen,
            open: None,
            swept: false,
            memory: Memory::from_json(&inflight["rows"]),
            red: red
                .filter_map(|(k, v)| Some((k.clone(), Red::from_json(v)?)))
                .collect(),
            past: load_json(&dir.join(CHECKS)).map_or_else(Past::default, |v| Past::from_json(&v)),
            repos: HashMap::new(),
            places: HashMap::new(),
            unread: HashMap::new(),
            prs: HashMap::new(),
            old_prs: HashSet::new(),
            asked: HashSet::new(),
            trunks: HashMap::new(),
            prs_on: false,
            prs_read: false,
            answered: false,
            prs_failed: false,
            checks: HashMap::new(),
            trunk_job: HashMap::new(),
            compared: HashMap::new(),
            looking: false,
            asks: Vec::new(),
            found: HashMap::new(),
            rows: Vec::new(),
            shown: HashSet::new(),
            next: None,
            saved: String::new(),
        }
    }

    fn take(&mut self, cmd: Cmd, now: i64) {
        match cmd {
            Cmd::Status(status) => self.status(*status, now),
            Cmd::Keep(repos) => {
                let keep = |p: &Path| repos.iter().any(|r| r == p);
                self.repos.retain(|p, _| keep(p));
                self.places.retain(|p, _| keep(p));
                self.unread.retain(|p, _| keep(p));
                self.prs.retain(|p, _| keep(p));
                self.old_prs.retain(|p| keep(p));
                self.asked.retain(|p| keep(p));
                self.trunks.retain(|p, _| keep(p));
            }
            Cmd::Github(report) => self.github(&report, now),
            Cmd::Prs(on) => {
                self.prs_on = on;
                if !on {
                    self.prs_read = false;
                    self.answered = false;
                    self.prs_failed = false;
                    self.prs.clear();
                    self.old_prs.clear();
                    self.asked.clear();
                    self.trunks.clear();
                    self.checks.clear();
                }
            }
            Cmd::Restored(prs) if self.prs_on => {
                for (path, prs) in prs {
                    if !self.prs.contains_key(&path) {
                        self.old_prs.insert(path.clone());
                        self.prs.insert(path, prs);
                    }
                }
            }
            Cmd::Restored(_) => {}
            Cmd::Swept => self.swept = true,
            Cmd::Looked(key, ask, looked) => {
                self.looking = false;
                self.found.insert(key.clone(), looked.found);
                self.compared
                    .insert(key, (looked.whole.then_some(ask), now));
            }
            Cmd::Opened(at) => {
                let place = self.store.journal.next_at_least(0);
                self.open.get_or_insert((place, at));
            }
            Cmd::Closed(at) => {
                if let Some((place, opened)) = self.open.take()
                    && self.swept
                    && self.seen.looked(place, opened, at)
                {
                    let text = self.seen.to_json().to_string();
                    save(&self.dir.join(SEEN), text.as_bytes());
                }
            }
            Cmd::Aside(id, aside) => {
                if let Some(row) = self.rows.iter().find(|r| r.id == id) {
                    let prs = self.prs.get(&row.repo).into_iter().flatten();
                    let pr = prs.into_iter().find(|p| Some(p.number) == row.number);
                    flight::set_aside(row, pr, aside, &mut self.memory);
                }
            }
            Cmd::Finish(_) | Cmd::Shutdown => {}
        }
    }

    fn place(&mut self, status: &RepoStatus) -> Option<Place> {
        let stamp = crate::repo_config::stamp(&status.path);
        if let Some((seen, place)) = self.places.get(&status.path)
            && stamp.is_some()
            && *seen == stamp
            && place.name == status.name
        {
            return Some(place.clone());
        }
        let place = Place::of(status)?;
        self.places
            .insert(status.path.clone(), (stamp, place.clone()));
        Some(place)
    }

    fn status(&mut self, status: RepoStatus, now: i64) {
        // One that couldn't be read keeps what it had.
        if status.remote_only || status.tips.is_empty() {
            return;
        }
        // The next check may find the same status, and then it isn't sent again.
        match self.read(&status, now) {
            Some(()) => self.unread.remove(&status.path),
            None => {
                let path = status.path.clone();
                let last = self.unread.get(&path).map(|u| u.wait);
                let wait = last.map_or(RETRY_SECS, |w| (2 * w).min(LONGEST_RETRY_SECS));
                let at = now + wait;
                self.unread.insert(path, Unread { status, at, wait })
            }
        };
    }

    /// Takes in a status and what arrived with it; `None` when git gave no answer.
    fn read(&mut self, status: &RepoStatus, now: i64) -> Option<()> {
        let place = self.place(status)?;
        let arrived = self.store.arrived(&place, status, now);
        // Pull requests that came in before the repo's first status.
        if let Some(prs) = self.prs.get(&status.path)
            && !self.old_prs.contains(&status.path)
        {
            self.store.pulls(&place.key, prs, now);
        }
        self.repos
            .insert(status.path.clone(), Repo::new(place, status));
        arrived.ok().map(drop)
    }

    /// Asks git again about what it gave no answer to, when it is time.
    fn read_again(&mut self, now: i64) {
        let due = self.unread.values().filter(|u| u.at <= now);
        let due: Vec<RepoStatus> = due.map(|u| u.status.clone()).collect();
        due.into_iter().for_each(|status| self.status(status, now));
    }

    fn github(&mut self, report: &Report, now: i64) {
        if !self.prs_on {
            return;
        }
        report.merge(&report.prs, &mut self.prs);
        report.merge(&report.trunks, &mut self.trunks);
        self.old_prs.retain(|p| !report.asked.contains(p));
        self.asked.extend(report.asked.iter().cloned());
        if report.last {
            let answered = std::mem::take(&mut self.answered);
            self.prs_failed = report.problem.is_some() && !answered;
            self.prs_read = true;
        } else {
            self.answered |= !report.asked.is_empty();
        }
        for (path, prs) in &report.prs {
            if let Some(repo) = self.repos.get(path) {
                self.store.pulls(&repo.place.key, prs, now);
            }
        }
        let mut learned = false;
        for live in &report.live {
            let Some(repo) = self.repos.get(&live.repo) else {
                continue;
            };
            let key = &repo.place.key;
            learned |= self.past.learn(key, &live.runs);
            let progress = Progress::of(&live.runs, &self.past, key, now);
            match (live.number, progress.failed.clone()) {
                (Some(n), _) => {
                    self.checks
                        .insert((key.clone(), n), (live.head.clone(), progress));
                }
                (None, Some(job)) => {
                    self.trunk_job.insert(key.clone(), (live.head.clone(), job));
                }
                (None, None) => {}
            }
        }
        if learned {
            save(
                &self.dir.join(CHECKS),
                self.past.to_json().to_string().as_bytes(),
            );
        }
    }

    /// Works everything out. Also gives the lines of what became ready for you.
    fn build(&mut self, now: i64) -> (Fleet, Vec<String>) {
        let mut repos: Vec<&Repo> = self.repos.values().collect();
        repos.sort_by_cached_key(|r| (r.place.name.to_lowercase(), r.place.path.clone()));
        let open: HashSet<(&str, u64)> = repos
            .iter()
            .flat_map(|r| {
                let prs = self.prs.get(&r.place.path).into_iter().flatten();
                prs.filter(|p| p.is_open())
                    .map(|p| (r.place.key.as_str(), p.number))
            })
            .collect();
        self.checks.retain(|(k, n), _| open.contains(&(k, *n)));
        let src = Sources {
            repos: repos.clone(),
            prs: &self.prs,
            asked: &self.asked,
            prs_on: self.prs_on && !self.prs_failed,
            checks: &self.checks,
            journal: &self.store.journal,
            clashes: &self.found,
            now,
        };
        let built = flight::build(&src, &mut self.memory, &self.shown);
        let main_failing = main_failing(&repos, &self.trunks, &mut self.red, &self.trunk_job, now);

        let mut places: HashMap<String, (PathBuf, String)> = HashMap::new();
        for r in &repos {
            let place = (r.place.path.clone(), r.place.name.clone());
            places.entry(r.place.key.clone()).or_insert(place);
        }
        let merges = self.store.journal.merge_oids();
        // Repos no longer listed (hidden, removed) say nothing.
        let entries: Vec<_> = self
            .store
            .journal
            .entries()
            .iter()
            .filter(|e| places.contains_key(&e.repo))
            .collect();
        let failing: HashSet<(&str, u64)> = repos
            .iter()
            .flat_map(|r| {
                let prs = self.prs.get(&r.place.path).into_iter().flatten();
                prs.filter(|p| p.is_open() && p.checks == Checks::Failing)
                    .map(|p| (r.place.key.as_str(), p.number))
            })
            .collect();
        let digest = |look| Digest::of(&entries, look, &merges, &failing);
        let work = entries
            .iter()
            .filter(|e| e.kind == Kind::Commit && !merges.contains(e.id.as_str()))
            .map(|e| Work {
                time: e.time,
                agent: e.who == Who::Agent,
                repo: &places[&e.repo].1,
            });
        let day = Day::of(work, now);
        let lately = entries.iter().copied().filter(|e| e.time > now - RUNS_SECS);
        let has_prs = |key: &str| {
            places
                .get(key)
                .is_some_and(|(path, _)| self.prs.contains_key(path))
        };
        let mut rows = runs(lately, &merges, has_prs);
        rows.truncate(MAX_RUNS);
        let run_row = |run: Run| self.run_row(run, &places);
        let fleet = Fleet {
            digests: [digest(&self.seen.last), digest(&self.seen.before)],
            seen: self.seen,
            runs: rows.into_iter().filter_map(run_row).collect(),
            main_failing,
            flight: built.flight,
            places,
            day,
            news_in: self.swept,
            prs_known: self.prs_read || !self.prs_on,
        };
        let bars = (!fleet.day.bars.is_empty()).then_some(fleet.day.end);
        self.next = built.next.into_iter().chain(bars).min();
        self.rows.clone_from(&fleet.flight.rows);
        let read = self.rows.iter().filter(|r| !self.old_prs.contains(&r.repo));
        self.shown = read.map(|r| r.id.clone()).collect();
        self.asks = built.asks;
        let ready = built.ready.into_iter().map(|(repo, title, passed)| {
            let checks = if passed { ", checks pass" } else { "" };
            format!("{repo} · {title}: ready{checks}")
        });
        (fleet, ready.collect())
    }

    fn run_row(&self, run: Run, places: &HashMap<String, (PathBuf, String)>) -> Option<RunRow> {
        let (repo, repo_name) = places.get(&run.repo)?.clone();
        let repo_state = self.repos.get(&repo)?;
        let prs = self.prs.get(&repo).into_iter().flatten();
        let mut prs = prs.into_iter();
        let pr = match run.merge {
            Some(Merge::Pr(n)) => prs.find(|p| p.number == n),
            Some(Merge::Plain) => None,
            None => prs.find(|p| p.is_for(&run.branch, &repo_state.tips)),
        };
        let trunk = Some(&run.branch) == repo_state.trunk.as_ref();
        let title = match pr {
            Some(p) => plain(&p.title),
            None if run.merge.is_some() || trunk || run.branch.is_empty() => run.subject.clone(),
            None => run.branch.clone(),
        };
        let url = pr.map(|p| p.url.clone());
        Some(RunRow {
            url: url.filter(|u| u.starts_with("https://github.com/")),
            repo,
            repo_name,
            title,
            run,
        })
    }

    /// The least time between two looks at one repo: they cost many git calls when main moves,
    /// and with no view open nobody sees them.
    fn look_every(&self) -> i64 {
        match self.open {
            Some(_) => CLASH_EVERY,
            None => CLASH_EVERY_UNSEEN,
        }
    }

    /// The first repo whose live branches moved since they were last compared, to compare them
    /// again: one at a time, until [`Cmd::Looked`] says it is done.
    fn next_look(&mut self, now: i64) -> Option<(PathBuf, String, Ask)> {
        let known: HashSet<&String> = self.asks.iter().map(|(_, key, _)| key).collect();
        self.found.retain(|key, _| known.contains(key));
        self.compared.retain(|key, _| known.contains(key));
        if self.looking {
            return None;
        }
        let every = self.look_every();
        let due = self.asks.iter().find(|(_, key, ask)| {
            let last = self.compared.get(key);
            last.is_none_or(|(asked, at)| {
                asked.as_ref() != Some(ask) && !(0..every).contains(&(now - at))
            })
        });
        self.looking = due.is_some();
        due.cloned()
    }

    /// How long until something changes by itself.
    fn wait(&self, now: i64) -> Duration {
        // The look under way says so itself when it is done.
        let asks = self.asks.iter().filter(|_| !self.looking);
        let clash = asks.filter_map(|(_, key, ask)| {
            let (asked, at) = self.compared.get(key)?;
            (asked.as_ref() != Some(ask)).then_some(at + self.look_every())
        });
        let unread = self.unread.values().map(|u| u.at);
        match self.next.into_iter().chain(clash).chain(unread).min() {
            Some(at) => Duration::from_secs((at - now).clamp(1, 86_400) as u64),
            None => Duration::MAX,
        }
    }

    /// Writes what changed.
    fn flush(&mut self, now: i64) {
        let commons = self.repos.values().map(|r| r.place.common.as_path());
        self.store.still_there(commons, now);
        self.store.flush(now);
        self.memory.forget_old(now);
        let red: serde_json::Map<String, Value> = self
            .red
            .iter()
            .map(|(k, red)| (k.clone(), red.to_json()))
            .collect();
        let text = json!({"rows": self.memory.to_json(), "red": red}).to_string();
        if text != self.saved && save(&self.dir.join(INFLIGHT), text.as_bytes()) {
            self.saved = text;
        }
    }
}

/// The default branches that fail now. One stays red while its next commit's checks run or
/// haven't begun, and `red` keeps the commit it began at until one passes.
fn main_failing(
    repos: &[&Repo],
    trunks: &HashMap<PathBuf, Trunk>,
    red: &mut BTreeMap<String, Red>,
    jobs: &HashMap<String, (String, (String, Option<String>))>,
    now: i64,
) -> HashMap<PathBuf, MainFailing> {
    let mut out = HashMap::new();
    for r in repos {
        let (path, key) = (&r.place.path, &r.place.key);
        let Some(trunk) = trunks.get(path) else {
            continue;
        };
        match trunk.checks {
            Checks::Failing => {
                let new = || Red {
                    began: trunk.oid.clone(),
                    since: now,
                    unchecked: None,
                };
                red.entry(key.clone()).or_insert_with(new).unchecked = None;
            }
            Checks::Passing => {
                red.remove(key);
            }
            Checks::None => {
                let left = |r: &mut Red| now - *r.unchecked.get_or_insert(now) < NO_CHECKS_SECS;
                if red.get_mut(key).is_some_and(|r| !left(r)) {
                    red.remove(key);
                }
            }
            Checks::Pending => {
                if let Some(red) = red.get_mut(key) {
                    red.unchecked = None;
                }
            }
        }
        let Some(Red { began, since, .. }) = red.get(key) else {
            continue;
        };
        let job = jobs.get(key).filter(|(head, _)| *head == trunk.oid);
        let failing = MainFailing {
            branch: trunk.branch.clone(),
            began: began.clone(),
            since: *since,
            job: job.map(|(_, job)| job.clone()),
        };
        out.insert(path.clone(), failing);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clash::Sure;
    use crate::github::{Live, tests_pr};
    use crate::history::tests::{run as git, temp_repo};
    use crate::journal::tests::temp_dir;
    use gitstat_core::checks::{CheckRun, RunState, Runs};
    use gitstat_core::flight::{Need, State};

    /// A repo of GitHub's `o/r` with a base commit on main.
    fn repo(test: &str) -> PathBuf {
        let repo = temp_repo(test);
        git(
            &repo,
            &["remote", "add", "origin", "https://github.com/O/r.git"],
        );
        write(&repo, "a", "1\n2\n3\n", "base");
        repo
    }

    fn write(repo: &Path, file: &str, text: &str, msg: &str) {
        std::fs::write(repo.join(file), text).unwrap();
        git(repo, &["add", "."]);
        git(repo, &["commit", "-q", "-m", msg]);
    }

    fn status(repo: &Path) -> Cmd {
        let base = repo.parent().unwrap();
        Cmd::Status(Box::new(crate::git::check_repo(base, repo, false)))
    }

    fn report(repo: &Path, prs: Vec<Pr>, trunk: Checks) -> Report {
        let trunk = Trunk {
            branch: "main".into(),
            oid: format!("{trunk:?}"),
            checks: trunk,
        };
        Report {
            asked: vec![repo.into()],
            prs: HashMap::from([(repo.into(), prs)]),
            trunks: HashMap::from([(repo.into(), trunk)]),
            ..Default::default()
        }
    }

    /// What the clash thread does with the next repo to look at; false when there is none.
    fn look(desk: &mut Desk, clashes: &mut Clashes, now: i64) -> bool {
        let Some((path, key, ask)) = desk.next_look(now) else {
            return false;
        };
        assert!(desk.next_look(now).is_none(), "one at a time");
        let looked = clashes.look(&path, &ask);
        desk.take(Cmd::Looked(key, ask, looked), now);
        true
    }

    /// The base commit's run and one for each agent, also as text to copy.
    fn assert_runs(f: &Fleet, later: i64) {
        assert_eq!(f.runs.len(), 3);
        let titles: Vec<&str> = f.runs.iter().map(|r| r.title.as_str()).collect();
        assert!(
            titles.contains(&"One") && titles.contains(&"claude/two"),
            "{titles:?}"
        );
        let copied = f.markdown(0);
        assert!(
            copied.contains("- [One](https://github.com/O/r/pull/1): 1 commit"),
            "{copied}"
        );
        assert_eq!(f.markdown(later + 1), "");
    }

    #[test]
    fn from_a_commit_to_the_views_and_through_a_restart() {
        let (dir, repo) = (temp_dir("fleet-data"), repo("fleet"));
        let now = unix_now();
        let mut desk = Desk::open(&dir, now - 10_000);
        desk.take(Cmd::Prs(true), now);
        desk.take(status(&repo), now);
        let (f, _) = desk.build(now);
        assert!(f.digest(now).counts.is_empty(), "the first read is no news");
        assert_eq!(f.day.bars.iter().map(|b| b.total()).sum::<u32>(), 1);
        assert_eq!(f.places["o/r"].0, repo);

        // Two agents change the same line, one with a pull request.
        let link = "https://claude.ai/code/session_1";
        for (branch, line) in [("claude/one", "one"), ("claude/two", "two")] {
            git(&repo, &["checkout", "-q", "-b", branch, "main"]);
            let msg = format!("{line}\n\nClaude-Session: {link}");
            write(&repo, "a", &format!("{line}\n2\n3\n"), &msg);
        }
        let head = git(&repo, &["rev-parse", "claude/one"]);
        let pr = Pr {
            title: "One".into(),
            url: "https://github.com/O/r/pull/1".into(),
            head_branch: "claude/one".into(),
            head_oid: head.clone(),
            checks: Checks::Failing,
            ..tests_pr()
        };
        desk.take(status(&repo), now);
        assert!(
            desk.build(now).0.flight.rows.is_empty(),
            "GitHub not read yet"
        );
        desk.take(
            Cmd::Github(Box::new(report(&repo, vec![pr.clone()], Checks::Failing))),
            now,
        );
        let live = |number, head: &str| Live {
            repo: repo.clone(),
            number,
            head: head.into(),
            runs: Runs {
                runs: vec![CheckRun {
                    name: "lint".into(),
                    state: RunState::Failed,
                    started: Some(now),
                    ended: None,
                    url: None,
                    workflow: String::new(),
                }],
                more: false,
            },
        };
        let answer = Report {
            live: vec![live(Some(1), &head), live(None, "Failing")],
            ..Default::default()
        };
        desk.take(Cmd::Github(Box::new(answer)), now);
        desk.build(now);
        let mut clashes = Clashes::new(dir.join("merge"));
        assert!(look(&mut desk, &mut clashes, now), "both are live");
        assert!(
            !look(&mut desk, &mut clashes, now + 999),
            "nothing moved since"
        );
        let later = now + 700;
        let (f, ready) = desk.build(later);
        assert!(ready.is_empty());
        assert_eq!(f.flight.needs_you, 1);
        let one = &f.flight.rows[0];
        assert_eq!(one.words, "checks failed: lint");
        assert_eq!(one.session.as_deref(), Some(link));
        assert_eq!(one.clashes[0].with, "claude/two");
        assert_eq!(one.clashes[0].sure, Sure::Conflicts);
        let red = &f.main_failing[&repo];
        assert_eq!((red.began.as_str(), red.since), ("Failing", now));
        assert_eq!(red.job.as_ref().unwrap().0, "lint");
        let d = f.digest(later);
        assert_eq!((d.counts.commits, d.counts.branches), (2, 2));
        assert!(d.worth_showing(later));
        assert_runs(&f, later);

        // Looked at, then gitstat starts again: the wait goes on, nothing is new.
        desk.take(Cmd::Swept, later);
        desk.take(Cmd::Opened(later), later);
        desk.take(Cmd::Closed(later + 5), later + 5);
        desk.flush(later);
        drop(desk);
        let again = later + 1_000;
        let mut desk = Desk::open(&dir, again);
        desk.take(Cmd::Prs(true), again);
        desk.take(status(&repo), again);
        let next = report(&repo, vec![pr], Checks::Pending);
        desk.take(Cmd::Github(Box::new(next)), again);
        let (f, _) = desk.build(again);
        assert_eq!(f.flight.rows[0].since, one.since);
        assert_eq!(f.flight.rows[0].state, State::NeedsYou(Need::ChecksFailed));
        assert!(f.digest(again).counts.is_empty());
        assert_eq!(f.last_looked(), later + 5);
        // Opened within two minutes, it still said what came before.
        assert_eq!(f.digest(later + 60).counts.commits, 2);
        assert_eq!(
            f.main_failing[&repo].since, now,
            "red until a commit passes"
        );
        let green = report(&repo, Vec::new(), Checks::Passing);
        desk.take(Cmd::Github(Box::new(green)), again);
        assert!(desk.build(again).0.main_failing.is_empty());

        // Built twice from the same, it is the same: no needless frame.
        assert_eq!(desk.build(again).0, desk.build(again).0);
        // Hidden, a repo is in none of it.
        desk.take(Cmd::Keep(Vec::new()), again);
        let (f, _) = desk.build(again);
        assert!(f.flight.rows.is_empty() && f.runs.is_empty() && f.day.bars.is_empty());
        for d in [dir, repo] {
            let _ = std::fs::remove_dir_all(d);
        }
    }

    #[test]
    fn broken_files_start_afresh() {
        let dir = temp_dir("fleet-broken");
        for file in [INFLIGHT, SEEN, CHECKS, "tips.json", "journal.jsonl"] {
            std::fs::write(dir.join(file), "{\"rows\": [1").unwrap();
        }
        let mut desk = Desk::open(&dir, 50);
        assert_eq!(desk.seen, Seen::new(0, 50));
        let (f, ready) = desk.build(50);
        assert!(f.flight.rows.is_empty() && ready.is_empty());
        assert_eq!(
            desk.wait(50),
            Duration::MAX,
            "asleep until something happens"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_thread_reports_changes_only() {
        let (dir, repo) = (temp_dir("fleet-thread"), repo("fleet-thread-repo"));
        let (tx, rx) = mpsc::channel();
        let worker = Worker::start(dir.clone(), move |f, _| tx.send(f).unwrap());
        let Cmd::Status(s) = status(&repo) else {
            unreachable!()
        };
        worker.status((*s).clone());
        let wait = Duration::from_secs(20);
        assert_eq!(rx.recv_timeout(wait).unwrap().runs.len(), 1);
        worker.status(*s);
        worker.keep(vec![repo.clone()]);
        assert!(rx.recv_timeout(Duration::from_millis(300)).is_err());
        worker.keep(Vec::new());
        assert!(rx.recv_timeout(wait).unwrap().runs.is_empty());
        drop(worker);
        for d in [dir, repo] {
            let _ = std::fs::remove_dir_all(d);
        }
    }

    #[test]
    fn a_red_main_stays_red_while_a_commit_has_no_checks_yet() {
        let (dir, repo) = (temp_dir("fleet-red-data"), repo("fleet-red"));
        let mut desk = Desk::open(&dir, 0);
        desk.take(Cmd::Prs(true), 0);
        desk.take(status(&repo), 0);
        let mut red = |checks, now| {
            let report = report(&repo, Vec::new(), checks);
            desk.take(Cmd::Github(Box::new(report)), now);
            let failing = desk.build(now).0.main_failing;
            failing.get(&repo).map(|f| f.since)
        };
        assert_eq!(red(Checks::Failing, 1_000), Some(1_000));
        assert_eq!(red(Checks::None, 2_000), Some(1_000));
        assert_eq!(red(Checks::Pending, 3_000), Some(1_000));
        assert_eq!(red(Checks::None, 4_000), Some(1_000));
        assert_eq!(red(Checks::None, 3_999 + NO_CHECKS_SECS), Some(1_000));
        assert_eq!(red(Checks::None, 4_000 + NO_CHECKS_SECS), None);
        assert_eq!(red(Checks::Failing, 90_000), Some(90_000));
        assert_eq!(red(Checks::Passing, 90_001), None);
        for d in [dir, repo] {
            let _ = std::fs::remove_dir_all(d);
        }
    }

    #[test]
    fn the_last_runs_pull_requests_show_and_are_no_news() {
        let (dir, repo) = (temp_dir("fleet-old-data"), repo("fleet-old"));
        let now = unix_now();
        let mut desk = Desk::open(&dir, now);
        desk.take(Cmd::Prs(true), now);
        git(&repo, &["checkout", "-q", "-b", "claude/one"]);
        write(&repo, "a", "one\n", "one");
        let mut pr = Pr {
            head_branch: "claude/one".into(),
            head_oid: git(&repo, &["rev-parse", "HEAD"]),
            checks: Checks::Pending,
            ..tests_pr()
        };
        let merged = Pr {
            number: 9,
            state: crate::github::PrState::Merged,
            merged_at: "2999-01-01T00:00:00Z".into(),
            ..tests_pr()
        };
        let restored = HashMap::from([(repo.clone(), vec![pr.clone(), merged])]);
        desk.take(Cmd::Restored(restored), now);
        desk.take(status(&repo), now);
        let later = now + 7_200;
        let (f, ready) = desk.build(later);
        assert_eq!((f.flight.rows.len(), f.flight.working), (1, 1));
        assert!(ready.is_empty() && !f.prs_known);
        assert_eq!(f.digest(later).counts.merged, 0);
        // The first poll finds it ready: it may have been for long.
        pr.checks = Checks::Passing;
        let mut end = report(&repo, vec![pr.clone()], Checks::Passing);
        end.last = true;
        desk.take(Cmd::Github(Box::new(end)), later);
        let (f, ready) = desk.build(later);
        assert_eq!((f.flight.needs_you, ready.len()), (1, 0));
        assert!(f.prs_known);
        // Turned off, there is nothing to wait for.
        desk.take(Cmd::Prs(false), later);
        assert!(desk.build(later).0.prs_known);
        for d in [dir, repo] {
            let _ = std::fs::remove_dir_all(d);
        }
    }

    #[test]
    fn what_github_never_could_read_is_known_to_be_missing() {
        let dir = temp_dir("fleet-out-data");
        let mut desk = Desk::open(&dir, 0);
        desk.take(Cmd::Prs(true), 0);
        let mut poll = |problem: Option<&str>| {
            let end = Report {
                last: true,
                problem: problem.map(str::to_string),
                ..Default::default()
            };
            desk.take(Cmd::Github(Box::new(end)), 0);
            desk.build(0).0.prs_known
        };
        // Or the badge would say "checking" for as long as `gh` is missing.
        assert!(poll(Some("signed out")));
        assert!(poll(None));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_repo_in_a_batch_that_failed_isnt_said_to_have_no_pull_request() {
        let (dir, repo) = (temp_dir("fleet-batch-data"), repo("fleet-batch"));
        let now = unix_now();
        let mut desk = Desk::open(&dir, now);
        desk.take(Cmd::Prs(true), now);
        git(&repo, &["checkout", "-q", "-b", "claude/one"]);
        write(&repo, "a", "one\n", "one");
        desk.take(status(&repo), now);
        let mut poll = |answers: Option<Report>| {
            let end = Report {
                last: true,
                problem: Some("502".into()),
                ..Default::default()
            };
            for part in answers.into_iter().chain([end]) {
                desk.take(Cmd::Github(Box::new(part)), now);
            }
            desk.build(now).0.flight.rows.len()
        };
        let other = || Some(report(Path::new("other"), Vec::new(), Checks::None));
        assert_eq!(poll(other()), 0, "held back");
        assert_eq!(poll(None), 1, "GitHub can't be read at all");
        assert_eq!(poll(other()), 0);
        let own = Some(report(&repo, Vec::new(), Checks::None));
        assert_eq!(poll(own), 1, "it has none");
        for d in [dir, repo] {
            let _ = std::fs::remove_dir_all(d);
        }
    }

    /// Its status, sent once, is the only one gitstat gets of it while it runs.
    #[test]
    fn a_repo_quiet_while_gitstat_ran_isnt_new_after_a_restart() {
        use gitstat_core::journal::KEEP_SECS;
        let (dir, repo) = (temp_dir("fleet-quiet-data"), repo("fleet-quiet"));
        let now = unix_now();
        let mut desk = Desk::open(&dir, now);
        desk.take(status(&repo), now);
        desk.flush(now);
        desk.flush(now + KEEP_SECS);
        write(&repo, "a", "off", "while it was off");
        let later = now + KEEP_SECS + 100;
        let mut desk = Desk::open(&dir, later);
        desk.take(status(&repo), later);
        let last = desk.store.journal.entries().last().unwrap();
        assert_eq!(
            (last.subject.as_str(), last.old),
            ("while it was off", false)
        );
        for d in [dir, repo] {
            let _ = std::fs::remove_dir_all(d);
        }
    }

    #[test]
    fn what_git_keeps_failing_at_is_tried_ever_less_often() {
        let (dir, repo) = (temp_dir("fleet-slow-data"), repo("fleet-slow"));
        let now = unix_now();
        let mut desk = Desk::open(&dir, now);
        crate::git::calls::stick(&repo, Some("log"));
        desk.take(status(&repo), now);
        let mut at = now;
        for wait in [60, 120, 240, 480, 960, 1_920, 3_600, 3_600] {
            let unread = &desk.unread[&repo];
            assert_eq!((unread.wait, unread.at), (wait, at + wait));
            at += wait;
            desk.read_again(at);
        }
        crate::git::calls::stick(&repo, None);
        desk.read_again(at + LONGEST_RETRY_SECS);
        assert!(desk.unread.is_empty());
        for d in [dir, repo] {
            let _ = std::fs::remove_dir_all(d);
        }
    }

    #[test]
    fn a_journal_read_git_gave_no_answer_to_is_tried_again() {
        use crate::git::calls::stick;
        let (dir, repo) = (temp_dir("fleet-retry-data"), repo("fleet-retry"));
        let now = unix_now();
        let mut desk = Desk::open(&dir, now);
        for stuck in ["log", "remote get-url"] {
            // With another config the repo's address is asked for again.
            git(&repo, &["config", "x.y", stuck]);
            write(&repo, "a", stuck, stuck);
            let new = status(&repo);
            stick(&repo, Some(stuck));
            let before = desk.store.journal.entries().len();
            desk.take(new, now);
            assert_eq!(desk.store.journal.entries().len(), before, "{stuck}");
            desk.build(now);
            assert!(desk.wait(now) <= Duration::from_secs(RETRY_SECS as u64));
            stick(&repo, None);
            desk.read_again(now + RETRY_SECS - 1);
            assert_eq!(desk.store.journal.entries().len(), before, "{stuck}");
            desk.read_again(now + RETRY_SECS);
            let last = desk.store.journal.entries().last().unwrap();
            assert_eq!((last.subject.as_str(), last.repo.as_str()), (stuck, "o/r"));
            assert!(desk.unread.is_empty());
        }
        for d in [dir, repo] {
            let _ = std::fs::remove_dir_all(d);
        }
    }

    #[test]
    fn clashes_are_looked_for_seldom_while_nobody_looks() {
        let dir = temp_dir("fleet-idle-data");
        let mut desk = Desk::open(&dir, 0);
        let live = |tip: &str| crate::clash::Live {
            branch: "b".into(),
            tip: tip.into(),
        };
        let ask = |trunk: &str| Ask {
            trunk: live(trunk),
            live: Vec::new(),
        };
        let done = |whole| Looked {
            found: HashMap::new(),
            whole,
        };
        let key = || "r".to_string();
        desk.asks = vec![("r".into(), key(), ask("1"))];
        assert!(desk.next_look(0).is_some());
        desk.take(Cmd::Looked(key(), ask("1"), done(true)), 0);
        assert!(desk.next_look(9_999).is_none(), "nothing moved");
        desk.asks[0].2 = ask("2");
        assert!(desk.next_look(CLASH_EVERY_UNSEEN - 1).is_none());
        desk.take(Cmd::Opened(CLASH_EVERY), CLASH_EVERY);
        assert!(desk.next_look(CLASH_EVERY).is_some(), "at once");
        // Not finished: it goes on after a while, though nothing moved.
        desk.take(Cmd::Looked(key(), ask("2"), done(false)), CLASH_EVERY);
        assert!(desk.next_look(CLASH_EVERY + 1).is_none());
        assert_eq!(desk.wait(CLASH_EVERY), Duration::from_secs(60));
        assert!(desk.next_look(2 * CLASH_EVERY).is_some());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Opened right after a start, before what came in while gitstat was off is fetched.
    #[test]
    fn a_look_before_the_first_sweep_ended_marks_nothing_as_seen() {
        let dir = temp_dir("fleet-early-data");
        let mut desk = Desk::open(&dir, 1_000);
        let look = |desk: &mut Desk, at| {
            desk.take(Cmd::Opened(at), at);
            desk.take(Cmd::Closed(at + 9), at + 9);
            let fleet = desk.build(at + 9).0;
            (fleet.news_in, fleet.last_looked())
        };
        assert_eq!(look(&mut desk, 2_000), (false, 1_000));
        desk.take(Cmd::Swept, 2_100);
        assert_eq!(look(&mut desk, 3_000), (true, 3_009));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Quitting with a view open: the look counts, and is on disk when `finish` returns.
    #[test]
    fn finishing_writes_the_look_that_just_ended() {
        let dir = temp_dir("fleet-finish");
        let worker = Worker::start(dir.clone(), |_, _| ());
        worker.swept();
        worker.opened(1_000);
        worker.closed(1_010);
        worker.finish();
        let seen = load_json(&dir.join(SEEN)).and_then(|v| Seen::from_json(&v));
        assert_eq!(seen.unwrap().last.closed, 1_010);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_red_main_says_so_beside_how_the_repo_stands() {
        let red = MainFailing {
            branch: "main".into(),
            began: "1a2b3c4d5e".into(),
            since: 1_000,
            job: Some(("lint".into(), None)),
        };
        assert_eq!(red.label("✓ current", true), "main failing");
        assert_eq!(red.label("⬆2", false), "main failing · ⬆2");
        let said = red.detail(1_000 + 7_200);
        assert_eq!(said, "Checks on main fail since 1a2b3c4, 2h ago: lint");
        let said = MainFailing { job: None, ..red }.detail(1_000);
        assert_eq!(said, "Checks on main fail since 1a2b3c4, just now");
    }
}
