//! Pull requests from GitHub, read through the `gh` CLI that is already
//! signed in on this machine; gitstat stores no token.
//!
//! Strictly read-only, like the rest of gitstat: each poll is one GraphQL
//! `query` (never a mutation) per batch of repos, and a repo is only ever
//! read (`git remote get-url origin`). GraphQL reads go out as a POST to
//! `/graphql`; that is how GitHub's GraphQL API takes every request.
//!
//! It also lists the signed-in account's own repos (and its organisations'),
//! so the app can show the ones not cloned under the watched folder. That is
//! one more read-only `query` per poll, a page of 100 repos at a time.
//!
//! The poller thread asks again every sweep interval and when the refresh
//! button is pressed. Its queries go out side by side and each answer is
//! reported as it lands, so a [`Report`] is merged into what is known, never
//! put in its place. While checks run it also asks a second, small `query`
//! about just those, by `gitstat_core::checks::ask_every`.

// Only the Windows app polls; Linux builds this for its tests.
#![cfg_attr(not(windows), allow(dead_code))]

use crate::git;
use crate::repo_config::Stamp;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

/// Repos per GraphQL query: keeps each one well under GitHub's node limits.
const BATCH: usize = 20;
/// Open pull requests read per repo, newest activity first.
const MAX_OPEN: usize = 30;
/// Merged and closed ones, for the graph's colours.
const MAX_DONE: usize = 30;
const GH_TIMEOUT: Duration = Duration::from_secs(45);
/// Pages of 100 account repos read per poll, at most.
const MAX_REPO_PAGES: usize = 10;
/// A new repo list waits this long for more changes before a poll; the
/// first whole one doesn't.
const SETTLE: Duration = Duration::from_secs(3);
/// `gh` calls at once: GitHub limits how many it takes from one user.
const PARALLEL: usize = 4;
/// Pull requests and default branches one light query asks about.
const MAX_ASKED: usize = 30;
const MAX_TRUNKS: usize = 10;

use gitstat_core::checks::{AFTER_PUSH_SECS, Audience, Runs, ask_every, rollup_fields, runs};
use gitstat_core::github::{COMMIT_FIELDS, PR_FRAGMENT, commits_of, date_order, nodes, pr, quote};
pub use gitstat_core::github::{Checks, Mergeable, Pr, PrState, Review, unix_time};

/// A repo of the signed-in account (or one of its organisations) on GitHub.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemoteRepo {
    /// `owner/name`.
    pub slug: String,
    pub url: String,
    pub private: bool,
    pub fork: bool,
    /// ISO 8601 of the last push, empty when never pushed.
    pub pushed_at: String,
    pub default_branch: String,
    /// The default branch's latest commit's combined checks.
    pub checks: Checks,
    pub open_prs: u64,
}

/// A cloned repo's default branch as GitHub has it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Trunk {
    pub branch: String,
    pub oid: String,
    pub checks: Checks,
}

/// The checks of one commit, read by the light query.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Live {
    pub repo: PathBuf,
    /// The pull request it is the head of; `None` for the default branch.
    pub number: Option<u64>,
    pub head: String,
    pub runs: Runs,
}

/// A part of a poll, or the answer to a light query.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Report {
    /// The repos this part answers for: what was known of their pull
    /// requests, default branch and push time goes, for what is below.
    pub asked: Vec<PathBuf>,
    /// Their open pull requests first (newest activity first), then the
    /// recently merged and closed ones. A repo GitHub couldn't show (no
    /// access, renamed) is left out.
    pub prs: HashMap<PathBuf, Vec<Pr>>,
    pub trunks: HashMap<PathBuf, Trunk>,
    /// When GitHub last saw a push to each (ISO 8601), so the fetch sweep
    /// can leave out the ones with nothing new.
    pub pushed: HashMap<PathBuf, String>,
    /// What the light query read.
    pub live: Vec<Live>,
    /// The account's repos with no clone among the polled repos, most
    /// recently pushed first. `None` when not asked for, or when they
    /// couldn't be read (then the app keeps the last list).
    pub remote_only: Option<Vec<RemoteRepo>>,
    /// The poll ends with this part: `problem` is why some of it couldn't
    /// be read (`gh` missing or signed out), or that all of it was.
    pub last: bool,
    pub problem: Option<String>,
}

impl Report {
    /// Merges `part`, this report's answer for each repo it `asked`, into
    /// what is known of `all` of them.
    pub fn merge<T: Clone>(&self, part: &HashMap<PathBuf, T>, all: &mut HashMap<PathBuf, T>) {
        all.retain(|p, _| part.contains_key(p) || !self.asked.contains(p));
        all.extend(part.iter().map(|(p, t)| (p.clone(), t.clone())));
    }
}

/// What a poll reads.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Wants {
    /// Pull requests of the cloned repos.
    pub prs: bool,
    /// The account's repos that aren't cloned here.
    pub remote_repos: bool,
}

impl Wants {
    fn any(self) -> bool {
        self.prs || self.remote_repos
    }
}

enum Cmd {
    /// Every repo, and whether every watched folder has been looked through.
    Repos(Vec<PathBuf>, bool),
    Settings {
        wants: Wants,
        every: Duration,
    },
    Audience(Audience),
    /// A branch of this repo with an open pull request moved.
    Pushed(PathBuf),
    Refresh,
    Shutdown,
}

pub struct Poller {
    tx: mpsc::Sender<Cmd>,
}

impl Poller {
    /// Starts disabled until `settings` turns it on.
    pub fn start(sink: impl Fn(Report) + Send + 'static) -> Poller {
        let reader = Reader {
            gh: Box::new(gh_graphql),
            slug: Box::new(slug),
            settle: SETTLE,
            after_push: Duration::from_secs(AFTER_PUSH_SECS),
        };
        Self::with(reader, sink)
    }

    fn with(reader: Reader, sink: impl Fn(Report) + Send + 'static) -> Poller {
        let (tx, rx) = mpsc::channel();
        let _ = thread::Builder::new()
            .name("gitstat-github".into())
            .spawn(move || Polling::new(reader).run(rx, sink));
        Poller { tx }
    }

    /// `complete` once every watched folder has been looked through:
    /// before that a repo may look not cloned that is.
    pub fn set_repos(&self, repos: Vec<PathBuf>, complete: bool) {
        let _ = self.tx.send(Cmd::Repos(repos, complete));
    }

    pub fn settings(&self, wants: Wants, every: Duration) {
        let _ = self.tx.send(Cmd::Settings { wants, every });
    }

    /// Who wants to know how running checks are doing.
    pub fn audience(&self, who: Audience) {
        let _ = self.tx.send(Cmd::Audience(who));
    }

    pub fn pushed(&self, repo: PathBuf) {
        let _ = self.tx.send(Cmd::Pushed(repo));
    }

    pub fn refresh(&self) {
        let _ = self.tx.send(Cmd::Refresh);
    }
}

impl Drop for Poller {
    /// A running `gh` is left to finish or time out.
    fn drop(&mut self) {
        let _ = self.tx.send(Cmd::Shutdown);
    }
}

type Ask<A, T> = Box<dyn Fn(&A) -> Result<T, String> + Send + Sync>;

/// What the poller reads with; the tests have their own.
struct Reader {
    /// Sends one GraphQL query.
    gh: Ask<str, Value>,
    /// A repo's `owner/name` on GitHub.
    slug: Ask<Path, Option<String>>,
    settle: Duration,
    after_push: Duration,
}

/// The poller's thread.
struct Polling {
    reader: Reader,
    /// `None` until the first list.
    repos: Option<Vec<PathBuf>>,
    complete: bool,
    slugs: Slugs,
    wants: Wants,
    every: Duration,
    /// When the next poll is.
    next: Option<Instant>,
    /// What the last poll knew, for the light query to ask about.
    prs: HashMap<PathBuf, Vec<Pr>>,
    trunks: HashMap<PathBuf, Trunk>,
    audience: Audience,
    /// Repos pushed to, and when to ask how their checks do.
    pushes: HashMap<PathBuf, Instant>,
    /// The failed heads whose jobs were read: once is enough.
    detailed: HashSet<String>,
    light: Light,
}

/// How the light query has been going.
#[derive(Default)]
struct Light {
    asked: Option<Instant>,
    failures: u32,
    /// Points left of GitHub's hourly limit, and when it starts again.
    points: Option<u64>,
    reset: Option<Instant>,
}

/// One query of a poll.
enum Job {
    Account,
    Repos(Vec<(PathBuf, String)>),
}

/// What a light query asks about.
#[derive(Default)]
struct Asked {
    /// Repo, pull request and GitHub's id of it.
    prs: Vec<(PathBuf, u64, String)>,
    /// Repo and `owner/name`.
    trunks: Vec<(PathBuf, String)>,
    /// The failed heads among them.
    failed: Vec<String>,
}

impl Polling {
    fn new(reader: Reader) -> Polling {
        Polling {
            reader,
            repos: None,
            complete: false,
            slugs: Slugs::new(),
            wants: Wants::default(),
            every: Duration::from_secs(5 * 60),
            next: None,
            prs: HashMap::new(),
            trunks: HashMap::new(),
            audience: Audience::default(),
            pushes: HashMap::new(),
            detailed: HashSet::new(),
            light: Light::default(),
        }
    }

    fn run(mut self, rx: mpsc::Receiver<Cmd>, sink: impl Fn(Report)) {
        loop {
            let light = self.light_at(Instant::now());
            let msg = match self.next.into_iter().chain(light).min() {
                Some(at) => rx.recv_timeout(at.saturating_duration_since(Instant::now())),
                None => rx.recv().map_err(|_| RecvTimeoutError::Disconnected),
            };
            let now = Instant::now();
            match msg {
                Ok(Cmd::Repos(repos, complete)) => self.set_repos(repos, complete, now),
                Ok(Cmd::Settings { wants, every }) => self.set_wants(wants, every, now),
                Ok(Cmd::Audience(who)) => self.audience = who,
                Ok(Cmd::Pushed(repo)) => {
                    self.pushes.insert(repo, now + self.reader.after_push);
                }
                Ok(Cmd::Refresh) => {
                    self.slugs.clear();
                    if self.wants.any() && self.repos.is_some() {
                        self.next = Some(now);
                    }
                }
                Ok(Cmd::Shutdown) | Err(RecvTimeoutError::Disconnected) => return,
                Err(RecvTimeoutError::Timeout) if self.next.is_some_and(|at| at <= now) => {
                    self.poll(&sink);
                    self.next = Some(Instant::now() + self.every);
                }
                Err(RecvTimeoutError::Timeout) => self.ask_light(now, &sink),
            }
        }
    }

    fn set_repos(&mut self, repos: Vec<PathBuf>, complete: bool, now: Instant) {
        let first = self.repos.is_none() || (complete && !self.complete);
        let old = self.repos.take().unwrap_or_default();
        let grew = repos.iter().any(|p| !old.contains(p));
        self.slugs.retain(|path, _| repos.contains(path));
        self.prs.retain(|path, _| repos.contains(path));
        self.trunks.retain(|path, _| repos.contains(path));
        self.pushes.retain(|path, _| repos.contains(path));
        self.repos = Some(repos);
        self.complete = complete;
        if !self.wants.any() {
            return;
        }
        if first && complete {
            self.next = Some(now);
        } else if first || grew {
            self.next = Some(now + self.reader.settle);
        }
    }

    fn set_wants(&mut self, wants: Wants, every: Duration, now: Instant) {
        // Something newly asked for is read right away.
        let turned_on =
            (wants.prs && !self.wants.prs) || (wants.remote_repos && !self.wants.remote_repos);
        self.wants = wants;
        self.every = every;
        if !wants.prs {
            self.prs.clear();
            self.trunks.clear();
        }
        self.next = match self.next {
            // Off: the app clears what it shows. Or nothing is known to ask
            // about yet: the first list asks.
            _ if !wants.any() || self.repos.is_none() => None,
            _ if turned_on => Some(now),
            next => next.map(|at| at.min(now + every)),
        };
    }

    /// Every query of a poll, a few at a time, each reported as it lands.
    fn poll(&mut self, sink: &impl Fn(Report)) {
        let repos = self.repos.clone().unwrap_or_default();
        let slugs = self.read_slugs(&repos);
        // A repo git couldn't be asked about isn't known not to be cloned.
        let unknown = slugs.iter().any(|(_, s)| s.is_err());
        let known = |(p, s): &(PathBuf, Result<Option<String>, String>)| {
            Some((p.clone(), s.clone().ok().flatten()?))
        };
        let targets: Vec<(PathBuf, String)> = slugs.iter().filter_map(known).collect();
        let mut jobs = Vec::new();
        if self.wants.prs {
            jobs.extend(targets.chunks(BATCH).map(|b| Job::Repos(b.to_vec())));
        }
        // Before the first discovery every repo would look not cloned.
        // Then the app keeps the last list.
        if self.wants.remote_repos && !repos.is_empty() && !unknown {
            // Second in line: the pull requests of the first repos matter more.
            jobs.insert(jobs.len().min(1), Job::Account);
        }
        // Those no longer on GitHub lose what they had.
        let gone = slugs.into_iter().filter(|(_, s)| *s == Ok(None));
        let mut end = Report {
            asked: gone.map(|(p, _)| p).collect(),
            last: true,
            ..Default::default()
        };
        let (next, stop) = (AtomicUsize::new(0), AtomicBool::new(false));
        let gh = &self.reader.gh;
        let (tx, rx) = mpsc::channel();
        let mut parts = Vec::new();
        thread::scope(|scope| {
            for _ in 0..PARALLEL.min(jobs.len()) {
                let tx = tx.clone();
                let (jobs, targets, next, stop) = (&jobs, &targets, &next, &stop);
                scope.spawn(move || {
                    while let Some(job) = jobs.get(next.fetch_add(1, Ordering::Relaxed)) {
                        // Signed out or offline: the rest would fail alike.
                        if stop.load(Ordering::Relaxed) {
                            return;
                        }
                        let part = job.read(gh, targets);
                        stop.fetch_or(part.is_err(), Ordering::Relaxed);
                        let _ = tx.send(part);
                    }
                });
            }
            drop(tx);
            for part in rx {
                match part {
                    Ok(report) => {
                        sink(report.clone());
                        parts.push(report);
                    }
                    Err(e) => {
                        end.problem.get_or_insert(e);
                    }
                }
            }
        });
        parts.iter().for_each(|p| self.keep(p));
        self.keep(&end);
        sink(end);
    }

    fn keep(&mut self, report: &Report) {
        report.merge(&report.prs, &mut self.prs);
        report.merge(&report.trunks, &mut self.trunks);
    }

    /// Each repo's slug, read a few at a time where its config changed.
    fn read_slugs(&mut self, repos: &[PathBuf]) -> Vec<(PathBuf, Result<Option<String>, String>)> {
        let stamps: Vec<Option<Stamp>> =
            repos.iter().map(|r| crate::repo_config::stamp(r)).collect();
        let known = |i: usize| {
            let (seen, found) = self.slugs.get(&repos[i])?;
            (stamps[i].is_some() && *seen == stamps[i]).then(|| found.clone())
        };
        let stale: Vec<usize> = (0..repos.len()).filter(|&i| known(i).is_none()).collect();
        let slug = &self.reader.slug;
        let share = stale.len().div_ceil(PARALLEL).max(1);
        let read: Vec<(usize, Result<Option<String>, String>)> = thread::scope(|scope| {
            let threads: Vec<_> = stale
                .chunks(share)
                .map(|some| {
                    let read = move || some.iter().map(|&i| (i, slug(&repos[i]))).collect();
                    scope.spawn(read)
                })
                .collect::<Vec<thread::ScopedJoinHandle<Vec<_>>>>();
            let all = threads
                .into_iter()
                .flat_map(|t| t.join().unwrap_or_default());
            all.collect()
        });
        let mut failed: HashMap<usize, String> = HashMap::new();
        for (i, found) in read {
            match found {
                Ok(found) => {
                    self.slugs
                        .insert(repos[i].clone(), (stamps[i].clone(), found));
                }
                Err(e) => {
                    self.slugs.remove(&repos[i]);
                    failed.insert(i, e);
                }
            }
        }
        repos
            .iter()
            .enumerate()
            .map(|(i, r)| {
                let slug = match (failed.remove(&i), self.slugs.get(r)) {
                    (None, Some((_, found))) => Ok(found.clone()),
                    (e, _) => Err(e.unwrap_or_default()),
                };
                (r.clone(), slug)
            })
            .collect()
    }

    /// What the light query would ask about now: checks that run, ones that
    /// failed and whose jobs aren't known, and what was just pushed to.
    fn to_ask(&self, now: Instant) -> Asked {
        let mut asked = Asked::default();
        let pushed = |p: &Path| self.pushes.get(p).is_some_and(|at| *at <= now);
        let new_failure = |checks: Checks, id: &str, head: &str| {
            let key = failure(id, head);
            (checks == Checks::Failing && !self.detailed.contains(&key)).then_some(key)
        };
        let mut paths: Vec<&PathBuf> = self.prs.keys().chain(self.trunks.keys()).collect();
        paths.sort();
        paths.dedup();
        for path in paths {
            let open = self.prs.get(path).into_iter().flatten();
            for p in open.filter(|p| p.is_open() && !p.id.is_empty()) {
                let failed = new_failure(p.checks, &p.id, &p.head_oid);
                let wanted = p.checks == Checks::Pending || failed.is_some() || pushed(path);
                if wanted && asked.prs.len() < MAX_ASKED {
                    asked.prs.push((path.clone(), p.number, p.id.clone()));
                    asked.failed.extend(failed);
                }
            }
            let slug = self.slugs.get(path).and_then(|(_, s)| s.clone());
            if let (Some(t), Some(slug)) = (self.trunks.get(path), slug) {
                let failed = new_failure(t.checks, &slug, &t.oid);
                let wanted = t.checks == Checks::Pending || failed.is_some();
                if wanted && asked.trunks.len() < MAX_TRUNKS {
                    asked.trunks.push((path.clone(), slug));
                    asked.failed.extend(failed);
                }
            }
        }
        asked
    }

    /// When the light query goes out next.
    fn light_at(&self, now: Instant) -> Option<Instant> {
        if !self.wants.prs {
            return None;
        }
        let light = &self.light;
        let rested = light.reset.is_some_and(|at| at <= now);
        let points = light.points.filter(|_| !rested);
        let asked = self.to_ask(now);
        let pending = !asked.prs.is_empty() || !asked.trunks.is_empty();
        // A new failure is asked about once, whoever looks.
        let audience = Audience {
            notify: self.audience.notify || !asked.failed.is_empty(),
            ..self.audience
        };
        let after = |every: u64| {
            let every = Duration::from_secs(every);
            light.asked.map_or(now, |at| (at + every).max(now))
        };
        let running = ask_every(pending, audience, points, light.failures).map(after);
        let pushed = self.pushes.values().min().copied();
        let pushed = pushed.filter(|_| ask_every(true, ALWAYS, points, 0).is_some());
        // Never on top of the last one.
        let gap = |at: Instant| light.asked.map_or(at, |last| at.max(last + LIGHT_GAP));
        running.into_iter().chain(pushed).min().map(gap)
    }

    fn ask_light(&mut self, now: Instant, sink: &impl Fn(Report)) {
        let asked = self.to_ask(now);
        self.pushes.retain(|_, at| *at > now);
        self.light.asked = Some(now);
        if asked.prs.is_empty() && asked.trunks.is_empty() {
            return;
        }
        // Whatever the answer: a failure GitHub can't tell about isn't asked again.
        self.detailed.extend(asked.failed.iter().cloned());
        let Ok(json) = (self.reader.gh)(&light_query(&asked)) else {
            self.light.failures += 1;
            return;
        };
        self.light.failures = 0;
        let limit = &json["data"]["rateLimit"];
        self.light.points = limit["remaining"].as_u64();
        self.light.reset = limit["resetAt"].as_str().and_then(unix_time).map(|at| {
            let left = at.saturating_sub(crate::state::unix_now()).clamp(0, 3_600);
            now + Duration::from_secs(left as u64)
        });
        let report = self.light_report(&json, &asked);
        for l in &report.live {
            let id = match l.number {
                Some(n) => asked
                    .prs
                    .iter()
                    .find(|a| a.0 == l.repo && a.1 == n)
                    .map(|a| &a.2),
                None => asked.trunks.iter().find(|a| a.0 == l.repo).map(|a| &a.1),
            };
            self.detailed.extend(id.map(|id| failure(id, &l.head)));
        }
        self.keep(&report);
        sink(report);
    }

    /// What a light query's answer changes, with all else as it was known.
    fn light_report(&self, json: &Value, asked: &Asked) -> Report {
        let mut report = Report::default();
        let commit = |c: &Value| {
            let rollup = &c["statusCheckRollup"];
            let head = c["oid"].as_str()?.to_string();
            Some((head, Checks::of(rollup["state"].as_str()), runs(rollup)))
        };
        for (i, (repo, number, _)) in asked.prs.iter().enumerate() {
            let n = &json["data"]["nodes"][i];
            let Some((head, checks, runs)) = commit(&n["commits"]["nodes"][0]["commit"]) else {
                continue;
            };
            let known = report.prs.entry(repo.clone());
            let prs = known.or_insert_with(|| self.prs.get(repo).cloned().unwrap_or_default());
            if let Some(p) = prs.iter_mut().find(|p| p.number == *number) {
                p.head_oid.clone_from(&head);
                p.checks = checks;
                p.mergeable = gitstat_core::github::mergeable(&n["mergeable"]);
            }
            report.live.push(Live {
                repo: repo.clone(),
                number: Some(*number),
                head,
                runs,
            });
        }
        for (i, (repo, _)) in asked.trunks.iter().enumerate() {
            let branch = &json["data"][format!("t{i}")]["defaultBranchRef"];
            let Some((oid, checks, runs)) = commit(&branch["target"]) else {
                continue;
            };
            let trunk = Trunk {
                branch: branch["name"].as_str().unwrap_or("").to_string(),
                oid: oid.clone(),
                checks,
            };
            report.trunks.insert(repo.clone(), trunk);
            report.live.push(Live {
                repo: repo.clone(),
                number: None,
                head: oid,
                runs,
            });
        }
        report
    }
}

/// For what is asked about whoever looks.
const ALWAYS: Audience = Audience {
    view: true,
    notify: true,
};
/// The least time between two light queries.
const LIGHT_GAP: Duration = Duration::from_secs(5);

/// A failed head's name among those already asked about.
fn failure(id: &str, head: &str) -> String {
    format!("{id}@{head}")
}

/// The light query: the checks of a few pull requests and default branches.
/// A read-only `query`; not yet tried against GitHub, but built from
/// documented fields alone.
fn light_query(asked: &Asked) -> String {
    let rollup = rollup_fields();
    let ids: Vec<String> = asked.prs.iter().map(|(.., id)| quote(id)).collect();
    let mut q = String::from("query{rateLimit{remaining resetAt}");
    if !ids.is_empty() {
        q.push_str(&format!(
            "nodes(ids:[{}]){{...on PullRequest{{mergeable \
             commits(last:1){{nodes{{commit{{oid {rollup}}}}}}}}}}}",
            ids.join(",")
        ));
    }
    for (i, (_, slug)) in asked.trunks.iter().enumerate() {
        let (owner, name) = slug.split_once('/').unwrap_or((slug, ""));
        q.push_str(&format!(
            "t{i}:repository(owner:{},name:{}){{defaultBranchRef{{name \
             target{{...on Commit{{oid {rollup}}}}}}}}}",
            quote(owner),
            quote(name)
        ));
    }
    q.push('}');
    q
}

/// `owner/name` of a repo's GitHub `origin`, read without changing
/// anything. An error when git couldn't be asked.
fn slug(repo: &Path) -> Result<Option<String>, String> {
    let web = crate::repo_info::read_origin_web(repo)?;
    Ok(web.and_then(|w| w.strip_prefix("https://github.com/").map(str::to_string)))
}

/// Each repo's slug (`None` for no GitHub origin) and the config it was
/// read from: git is asked again only when that changed, or on a refresh.
type Slugs = HashMap<PathBuf, (Option<Stamp>, Option<String>)>;

impl Job {
    /// Sends it and reads the answer; `targets` are the cloned repos.
    fn read(&self, gh: &Ask<str, Value>, targets: &[(PathBuf, String)]) -> Result<Report, String> {
        let batch = match self {
            Job::Account => {
                let cloned: Vec<&str> = targets.iter().map(|(_, s)| s.as_str()).collect();
                return Ok(Report {
                    remote_only: Some(not_cloned(account_repos(gh)?, &cloned)),
                    ..Default::default()
                });
            }
            Job::Repos(batch) => batch,
        };
        let slugs: Vec<&str> = batch.iter().map(|(_, s)| s.as_str()).collect();
        let json = gh(&query(&slugs))?;
        let mut report = Report {
            asked: batch.iter().map(|(p, _)| p.clone()).collect(),
            ..Default::default()
        };
        let parsed = parse(&json, batch.len());
        for (i, (prs, (path, _))) in parsed.into_iter().zip(batch).enumerate() {
            if let Some(prs) = prs {
                report.prs.insert(path.clone(), prs);
            }
            let repo = &json["data"][format!("r{i}")];
            if let Some(at) = repo["pushedAt"].as_str() {
                report.pushed.insert(path.clone(), at.to_string());
            }
            if let Some(trunk) = trunk(&repo["defaultBranchRef"]) {
                report.trunks.insert(path.clone(), trunk);
            }
        }
        Ok(report)
    }
}

fn trunk(branch: &Value) -> Option<Trunk> {
    let target = &branch["target"];
    Some(Trunk {
        branch: branch["name"].as_str()?.to_string(),
        oid: target["oid"].as_str()?.to_string(),
        checks: Checks::of(target["statusCheckRollup"]["state"].as_str()),
    })
}

/// Every repo the signed-in account owns or reaches through an
/// organisation it belongs to, archived ones left out, a page at a time.
fn account_repos(gh: &Ask<str, Value>) -> Result<Vec<RemoteRepo>, String> {
    let mut all = Vec::new();
    let mut after: Option<String> = None;
    for _ in 0..MAX_REPO_PAGES {
        let json = gh(&repos_query(after.as_deref()))?;
        let (page, next) = parse_repos(&json);
        all.extend(page);
        match next {
            Some(cursor) => after = Some(cursor),
            None => break,
        }
    }
    Ok(all)
}

/// The account's repos that aren't among `cloned` (`owner/name`, matched
/// ignoring case as GitHub does), most recently pushed first.
fn not_cloned(all: Vec<RemoteRepo>, cloned: &[&str]) -> Vec<RemoteRepo> {
    let mut seen = HashSet::new();
    let mut out: Vec<RemoteRepo> = all
        .into_iter()
        .filter(|r| !cloned.iter().any(|c| c.eq_ignore_ascii_case(&r.slug)))
        .filter(|r| seen.insert(r.slug.to_lowercase()))
        .collect();
    out.sort_by(|a, b| b.pushed_at.cmp(&a.pushed_at));
    out
}

/// One page of the account's repos, after `cursor`. A read-only `query`.
fn repos_query(cursor: Option<&str>) -> String {
    // Cursors are base64-ish; anything else is dropped rather than quoted.
    let after = cursor
        .filter(|c| {
            c.bytes().all(|b| {
                b.is_ascii_alphanumeric() || matches!(b, b'=' | b'+' | b'/' | b'-' | b'_' | b':')
            })
        })
        .map(|c| format!(",after:\"{c}\""))
        .unwrap_or_default();
    format!(
        "query{{viewer{{repositories(first:100{after},\
         ownerAffiliations:[OWNER,ORGANIZATION_MEMBER],isArchived:false,\
         orderBy:{{field:PUSHED_AT,direction:DESC}}){{\
         pageInfo{{hasNextPage endCursor}}\
         nodes{{nameWithOwner url isPrivate isFork pushedAt \
         pullRequests(states:OPEN){{totalCount}} \
         defaultBranchRef{{name target{{...on Commit{{statusCheckRollup{{state}}}}}}}}}}}}}}}}"
    )
}

/// A page of repos and the cursor of the next page, if there is one.
fn parse_repos(json: &Value) -> (Vec<RemoteRepo>, Option<String>) {
    let repos = &json["data"]["viewer"]["repositories"];
    let page = repos["nodes"]
        .as_array()
        .map(|nodes| nodes.iter().filter_map(parse_repo).collect())
        .unwrap_or_default();
    let info = &repos["pageInfo"];
    let next = info["hasNextPage"]
        .as_bool()
        .unwrap_or(false)
        .then(|| info["endCursor"].as_str().map(str::to_string))
        .flatten();
    (page, next)
}

fn parse_repo(n: &Value) -> Option<RemoteRepo> {
    let s = |v: &Value| v.as_str().unwrap_or("").to_string();
    let slug = n["nameWithOwner"].as_str()?.to_string();
    let branch = &n["defaultBranchRef"];
    Some(RemoteRepo {
        url: n["url"]
            .as_str()
            .map(str::to_string)
            .unwrap_or_else(|| format!("https://github.com/{slug}")),
        slug,
        private: n["isPrivate"].as_bool().unwrap_or(false),
        fork: n["isFork"].as_bool().unwrap_or(false),
        pushed_at: s(&n["pushedAt"]),
        default_branch: s(&branch["name"]),
        checks: Checks::of(branch["target"]["statusCheckRollup"]["state"].as_str()),
        open_prs: n["pullRequests"]["totalCount"].as_u64().unwrap_or(0),
    })
}

/// A path that stands for a GitHub repo with no clone here, so the
/// timeline can key it like a cloned one: `github:owner/name`.
pub fn remote_path(slug: &str) -> PathBuf {
    PathBuf::from(format!("{REMOTE_PREFIX}{slug}"))
}

/// The `owner/name` a [`remote_path`] stands for; `None` for a real folder.
pub fn remote_slug(path: &Path) -> Option<&str> {
    path.to_str()?.strip_prefix(REMOTE_PREFIX)
}

const REMOTE_PREFIX: &str = "github:";
/// Branches read per uncloned repo, most recently committed to first.
const REMOTE_BRANCHES: usize = 30;
/// Commits read back from each of those branches' tips.
const REMOTE_DEPTH: usize = 100;

/// An uncloned repo's recent history as GitHub has it: its default branch,
/// each branch's tip, and the commits reachable within `REMOTE_DEPTH` of
/// those tips, each once.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RemoteHistory {
    pub default_branch: Option<String>,
    /// (branch, tip commit id).
    pub branches: Vec<(String, String)>,
    pub commits: Vec<crate::history::Commit>,
}

/// Reads `slug`'s branches and recent commits: one read-only `query`.
pub fn remote_history(slug: &str) -> Result<RemoteHistory, String> {
    let (owner, name) = slug.split_once('/').ok_or("not owner/name")?;
    let plain = |s: &str| {
        !s.is_empty()
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    };
    if !plain(owner) || !plain(name) {
        return Err(format!("odd repo name {slug}"));
    }
    let json = gh_graphql(&history_query(owner, name))?;
    parse_history(&json).ok_or_else(|| format!("GitHub has no repo {slug}"))
}

fn history_query(owner: &str, name: &str) -> String {
    // The default branch comes with its own history too: it may be older
    // than the newest REMOTE_BRANCHES branches.
    let target = format!(
        "target{{...on Commit{{oid history(first:{REMOTE_DEPTH}){{nodes{{{COMMIT_FIELDS}}}}}}}}}"
    );
    format!(
        "query{{repository(owner:\"{owner}\",name:\"{name}\"){{defaultBranchRef{{name {target}}} \
         refs(refPrefix:\"refs/heads/\",first:{REMOTE_BRANCHES},\
         orderBy:{{field:TAG_COMMIT_DATE,direction:DESC}}){{nodes{{name {target}}}}}}}}}"
    )
}

fn parse_history(json: &Value) -> Option<RemoteHistory> {
    let repo = &json["data"]["repository"];
    if !repo.is_object() {
        return None;
    }
    let mut out = RemoteHistory {
        default_branch: repo["defaultBranchRef"]["name"]
            .as_str()
            .map(str::to_string),
        ..Default::default()
    };
    let mut seen = HashSet::new();
    let default = &repo["defaultBranchRef"];
    let refs = std::iter::once(default).chain(
        repo["refs"]["nodes"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|r| default["target"]["oid"].is_null() || r["name"] != default["name"]),
    );
    for r in refs {
        let (Some(branch), Some(tip)) = (r["name"].as_str(), r["target"]["oid"].as_str()) else {
            continue;
        };
        out.branches.push((branch.to_string(), tip.to_string()));
        commits_of(&r["target"]["history"], &mut seen, &mut out.commits);
    }
    out.commits = date_order(out.commits);
    Some(out)
}

fn gh_graphql(query: &str) -> Result<Value, String> {
    let mut command = Command::new("gh");
    command
        .args(["api", "graphql", "-f"])
        .arg(format!("query={query}"))
        .env("GH_PROMPT_DISABLED", "1")
        .env("GH_NO_UPDATE_NOTIFIER", "1")
        .env("NO_COLOR", "1");
    let out = git::run_quiet(command, GH_TIMEOUT).map_err(|e| {
        if e.contains("not found on PATH") {
            "GitHub CLI (gh) not found; install it and run gh auth login".to_string()
        } else {
            format!("gh: {e}")
        }
    })?;
    let stdout = String::from_utf8_lossy(&out.stdout);
    // A repo GitHub can't resolve fails the exit code but still returns the
    // others' data, so the JSON wins over the status.
    if let Ok(json) = serde_json::from_str::<Value>(&stdout)
        && json.get("data").is_some_and(|d| !d.is_null())
    {
        return Ok(json);
    }
    Err(gh_error(&String::from_utf8_lossy(&out.stderr), &stdout))
}

fn gh_error(stderr: &str, stdout: &str) -> String {
    let text = if stderr.trim().is_empty() {
        stdout
    } else {
        stderr
    };
    if text.contains("gh auth login") || text.contains("not logged") {
        return "gh isn't signed in; run gh auth login".to_string();
    }
    let line = text.lines().map(str::trim).find(|l| !l.is_empty());
    format!("gh: {}", line.unwrap_or("failed"))
}

/// The one GraphQL query for `slugs` (`owner/name`, already checked to be
/// plain names by `github_web`), each repo under alias `r<i>`. A read-only
/// `query`; see the module docs.
fn query(slugs: &[&str]) -> String {
    let mut q = String::from("query{viewer{login}");
    for (i, slug) in slugs.iter().enumerate() {
        let (owner, name) = slug.split_once('/').unwrap_or((slug, ""));
        q.push_str(&format!(
            "r{i}:repository(owner:\"{owner}\",name:\"{name}\"){{pushedAt \
             defaultBranchRef{{name target{{...on Commit{{oid statusCheckRollup{{state}}}}}}}} \
             open:pullRequests(states:OPEN,first:{MAX_OPEN},\
             orderBy:{{field:UPDATED_AT,direction:DESC}}){{nodes{{...pr}}}}\
             done:pullRequests(states:[MERGED,CLOSED],first:{MAX_DONE},\
             orderBy:{{field:UPDATED_AT,direction:DESC}}){{nodes{{...pr}}}}}}"
        ));
    }
    q.push('}');
    q.push_str(PR_FRAGMENT);
    q
}

/// Each alias's pull requests, `None` where GitHub returned no repo.
fn parse(json: &Value, count: usize) -> Vec<Option<Vec<Pr>>> {
    let data = &json["data"];
    let viewer = data["viewer"]["login"].as_str().unwrap_or("");
    (0..count)
        .map(|i| {
            let repo = &data[format!("r{i}")];
            if !repo.is_object() {
                return None;
            }
            Some(
                nodes(&repo["open"])
                    .chain(nodes(&repo["done"]))
                    .filter_map(|n| pr(n, viewer))
                    .collect(),
            )
        })
        .collect()
}

/// The open pull requests to list in the panel, most pressing first: a
/// review asked of the user, then other attention, then the rest, newest
/// activity first within each.
pub fn panel_order<'a>(prs: impl Iterator<Item = (&'a Path, &'a Pr)>) -> Vec<(&'a Path, &'a Pr)> {
    let mut open: Vec<(&Path, &Pr)> = prs.filter(|(_, p)| p.is_open()).collect();
    open.sort_by(|(_, a), (_, b)| {
        let rank = |p: &Pr| {
            (
                !p.review_requested,
                !p.needs_attention(),
                p.state == PrState::Draft,
            )
        };
        rank(a)
            .cmp(&rank(b))
            .then_with(|| b.updated_at.cmp(&a.updated_at))
    });
    open
}

/// An open pull request for other modules' tests.
#[cfg(test)]
pub use gitstat_core::github::tests_pr;

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn query_is_read_only_and_aliases_each_repo() {
        let q = query(&["oleroma/gitstat", "a-b/c.d"]);
        assert!(q.starts_with("query{"));
        assert!(!q.to_lowercase().contains("mutation"));
        assert!(q.contains("r0:repository(owner:\"oleroma\",name:\"gitstat\")"));
        assert!(q.contains("r1:repository(owner:\"a-b\",name:\"c.d\")"));
        // Braces balance, or GitHub rejects the whole batch.
        let open = q.matches('{').count();
        assert_eq!(open, q.matches('}').count());
    }

    fn node(number: u64, state: &str, draft: bool) -> Value {
        json!({
            "number": number, "title": format!("PR {number}"),
            "url": format!("https://github.com/o/r/pull/{number}"),
            "state": state, "isDraft": draft, "updatedAt": format!("2026-11-0{number}T00:00:00Z"),
            "author": {"login": "someone"}, "headRefName": format!("b{number}"),
            "headRefOid": "abc", "reviewDecision": null, "mergeable": "UNKNOWN",
            "reviewRequests": {"nodes": []},
            "commits": {"nodes": [{"commit": {"statusCheckRollup": null}}]}
        })
    }

    #[test]
    fn parses_states_reviews_checks_and_missing_repos() {
        let mut open = node(1, "OPEN", false);
        open["reviewDecision"] = json!("CHANGES_REQUESTED");
        open["mergeable"] = json!("CONFLICTING");
        open["reviewRequests"]["nodes"] = json!([
            {"requestedReviewer": {"login": "oleroma"}},
            {"requestedReviewer": {}}
        ]);
        open["commits"]["nodes"][0]["commit"]["statusCheckRollup"] = json!({"state": "FAILURE"});
        let mut draft = node(2, "OPEN", true);
        draft["commits"]["nodes"][0]["commit"]["statusCheckRollup"] = json!({"state": "PENDING"});
        let json = json!({"data": {
            "viewer": {"login": "oleroma"},
            "r0": {"open": {"nodes": [open, draft]},
                   "done": {"nodes": [node(3, "MERGED", false), node(4, "CLOSED", false)]}},
            "r1": null
        }});
        let parsed = parse(&json, 2);
        assert_eq!(parsed[1], None);
        let prs = parsed[0].as_ref().unwrap();
        let states: Vec<PrState> = prs.iter().map(|p| p.state).collect();
        assert_eq!(
            states,
            [
                PrState::Open,
                PrState::Draft,
                PrState::Merged,
                PrState::Closed
            ]
        );
        let p = &prs[0];
        assert!(p.review_requested);
        assert_eq!(p.review, Review::ChangesRequested);
        assert_eq!(p.mergeable, Mergeable::Conflicts);
        assert_eq!(p.checks, Checks::Failing);
        assert_eq!(p.head_branch, "b1");
        assert!(p.needs_attention());
        assert_eq!(prs[1].checks, Checks::Pending);
        assert!(!prs[1].review_requested);
        assert_eq!(prs[2].checks, Checks::None);
        assert!(!prs[2].needs_attention(), "merged is never pressing");
    }

    #[test]
    fn panel_order_puts_review_requests_first_and_drops_closed() {
        let base = pr(&node(1, "OPEN", false), "").unwrap();
        let mk = |n: u64, f: &dyn Fn(&mut Pr)| {
            let mut p = base.clone();
            p.number = n;
            p.updated_at = format!("2026-11-0{n}");
            f(&mut p);
            p
        };
        let prs = [
            mk(1, &|_| {}),
            mk(2, &|p| p.state = PrState::Draft),
            mk(3, &|p| p.checks = Checks::Failing),
            mk(4, &|p| p.review_requested = true),
            mk(5, &|p| p.state = PrState::Merged),
            mk(6, &|_| {}),
        ];
        let repo = Path::new("r");
        let order: Vec<u64> = panel_order(prs.iter().map(|p| (repo, p)))
            .into_iter()
            .map(|(_, p)| p.number)
            .collect();
        assert_eq!(order, [4, 3, 6, 1, 2]);
    }

    #[test]
    fn repos_query_is_read_only_and_pages() {
        for q in [repos_query(None), repos_query(Some("Y3Vyc29yOjEwMA=="))] {
            assert!(q.starts_with("query{"));
            assert!(!q.to_lowercase().contains("mutation"));
            assert_eq!(q.matches('{').count(), q.matches('}').count());
        }
        assert!(!repos_query(None).contains("after:"));
        assert!(repos_query(Some("Y3Vyc29yOjEwMA==")).contains(",after:\"Y3Vyc29yOjEwMA==\""));
        // Anything that could break out of the string is dropped.
        assert!(!repos_query(Some("x\"){evil}")).contains("after:"));
    }

    fn repo_node(slug: &str, pushed: &str) -> Value {
        json!({
            "nameWithOwner": slug, "url": format!("https://github.com/{slug}"),
            "isPrivate": true, "isFork": false, "pushedAt": pushed,
            "pullRequests": {"totalCount": 2},
            "defaultBranchRef": {"name": "main",
                "target": {"statusCheckRollup": {"state": "FAILURE"}}}
        })
    }

    #[test]
    fn parses_account_repos_and_pages() {
        let json = json!({"data": {"viewer": {"repositories": {
            "pageInfo": {"hasNextPage": true, "endCursor": "abc"},
            "nodes": [repo_node("o/a", "2026-10-01T00:00:00Z"), {"url": "no name"},
                      {"nameWithOwner": "o/empty", "defaultBranchRef": null}]
        }}}});
        let (page, next) = parse_repos(&json);
        assert_eq!(next.as_deref(), Some("abc"));
        assert_eq!(page.len(), 2);
        let a = &page[0];
        assert_eq!(a.slug, "o/a");
        assert!(a.private && !a.fork);
        assert_eq!(a.default_branch, "main");
        assert_eq!(a.checks, Checks::Failing);
        assert_eq!(a.open_prs, 2);
        let empty = &page[1];
        assert_eq!(empty.url, "https://github.com/o/empty");
        assert_eq!(empty.checks, Checks::None);
        assert_eq!(empty.pushed_at, "");

        let last = json!({"data": {"viewer": {"repositories": {
            "pageInfo": {"hasNextPage": false, "endCursor": "def"}, "nodes": []
        }}}});
        assert_eq!(parse_repos(&last), (Vec::new(), None));
    }

    #[test]
    fn not_cloned_drops_clones_ignoring_case_and_sorts_newest_first() {
        let all = ["o/Old", "o/cloned", "o/new", "o/new"]
            .iter()
            .zip(["2026-01", "2026-05", "2026-09", "2026-09"])
            .map(|(s, at)| parse_repo(&repo_node(s, at)).unwrap())
            .collect();
        let left: Vec<String> = not_cloned(all, &["O/Cloned"])
            .into_iter()
            .map(|r| r.slug)
            .collect();
        assert_eq!(left, ["o/new", "o/Old"]);
    }

    #[test]
    fn remote_paths_round_trip() {
        let p = remote_path("o/r");
        assert_eq!(remote_slug(&p), Some("o/r"));
        assert_eq!(remote_slug(Path::new("/dev/r")), None);
    }

    #[test]
    fn history_query_is_read_only() {
        let q = history_query("o", "r");
        assert!(q.starts_with("query{"));
        assert!(!q.to_lowercase().contains("mutation"));
        assert_eq!(q.matches('{').count(), q.matches('}').count());
        assert!(remote_history("o/r\"x").is_err());
    }

    #[test]
    fn parses_history_once_per_commit_children_first() {
        let c = |id: &str, t: &str, parents: &[&str]| {
            json!({"oid": id, "committedDate": t, "message": id,
                   "author": {"name": "a", "email": "a@x"},
                   "parents": {"nodes": parents.iter().map(|p| json!({"oid": p})).collect::<Vec<_>>()}})
        };
        // main: m2 <- m1 <- root; feat: f1 <- root, with a clock that puts
        // the child f1 before its parent root, which must still come after.
        let json = json!({"data": {"repository": {
            "defaultBranchRef": {"name": "main"},
            "refs": {"nodes": [
                {"name": "main", "target": {"oid": "m2", "history": {"nodes": [
                    c("m2", "2026-01-03T00:00:00Z", &["m1"]),
                    c("m1", "2026-01-02T00:00:00Z", &["root"]),
                    c("root", "2026-01-05T00:00:00Z", &[])]}}},
                {"name": "feat", "target": {"oid": "f1", "history": {"nodes": [
                    c("f1", "2026-01-04T00:00:00Z", &["root", "gone"]),
                    c("root", "2026-01-05T00:00:00Z", &[])]}}}
            ]}
        }}});
        let h = parse_history(&json).unwrap();
        assert_eq!(h.default_branch.as_deref(), Some("main"));
        assert_eq!(h.branches.len(), 2);
        let ids: Vec<&str> = h.commits.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(ids, ["f1", "m2", "m1", "root"]);
        assert_eq!(h.commits[0].parents, ["root", "gone"]);
        assert!(parse_history(&json!({"data": {"repository": null}})).is_none());

        // A default branch older than the newest branches comes with
        // defaultBranchRef, and isn't read twice when it is in both.
        let old_main = json!({"name": "main", "target": {"oid": "m1", "history": {"nodes": [
            c("m1", "2026-01-02T00:00:00Z", &[])]}}});
        for refs in [vec![], vec![old_main.clone()]] {
            let json = json!({"data": {"repository": {
                "defaultBranchRef": old_main.clone(),
                "refs": {"nodes": refs}
            }}});
            let h = parse_history(&json).unwrap();
            assert_eq!(h.branches, [("main".to_string(), "m1".to_string())]);
            assert_eq!(h.commits.len(), 1);
        }
    }

    /// A GitHub of two repos whose checks can be changed as it answers.
    #[derive(Clone)]
    struct Fake {
        checks: std::sync::Arc<std::sync::Mutex<&'static str>>,
        queries: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
        points: u64,
        offline: bool,
    }

    impl Fake {
        fn new(checks: &'static str) -> Fake {
            Fake {
                checks: std::sync::Arc::new(std::sync::Mutex::new(checks)),
                queries: Default::default(),
                points: 4_000,
                offline: false,
            }
        }

        fn start(&self) -> (Poller, mpsc::Receiver<Report>) {
            let (tx, rx) = mpsc::channel();
            let fake = self.clone();
            let reader = Reader {
                gh: Box::new(move |q: &str| fake.answer(q)),
                slug: Box::new(|p: &Path| match p.to_str().unwrap() {
                    "none" => Ok(None),
                    "bad" => Err("locked".into()),
                    name => Ok(Some(format!("o/{name}"))),
                }),
                settle: Duration::from_millis(400),
                after_push: Duration::ZERO,
            };
            (Poller::with(reader, move |r| tx.send(r).unwrap()), rx)
        }

        fn answer(&self, q: &str) -> Result<Value, String> {
            self.queries.lock().unwrap().push(q.to_string());
            if self.offline {
                return Err("offline".into());
            }
            let checks = *self.checks.lock().unwrap();
            let conclusion = (checks != "PENDING").then_some(checks);
            let status = if checks == "PENDING" {
                "IN_PROGRESS"
            } else {
                "COMPLETED"
            };
            let commit = json!({"oid": "h1", "statusCheckRollup": {"state": checks, "contexts": {
                "totalCount": 1, "nodes": [{"name": "lint", "status": status,
                    "conclusion": conclusion, "startedAt": "2026-11-01T10:00:00Z"}]}}});
            if q.contains("rateLimit") {
                return Ok(json!({"data": {
                    "rateLimit": {"remaining": self.points, "resetAt": "2099-01-01T00:00:00Z"},
                    "nodes": [{"mergeable": "CONFLICTING", "commits": {"nodes": [{"commit": commit}]}}],
                }}));
            }
            if q.contains("repositories(") {
                return Ok(json!({"data": {"viewer": {"repositories": {
                    "nodes": [repo_node("o/a", "2026"), repo_node("o/other", "2026")]}}}}));
            }
            let mut open = node(1, "OPEN", false);
            open["id"] = json!("PR_1");
            open["commits"]["nodes"][0]["commit"] = commit;
            let trunk = json!({"name": "main", "target": {"oid": "m1",
                "statusCheckRollup": {"state": "SUCCESS"}}});
            let one = json!({"pushedAt": "2026", "open": {"nodes": [open]}, "done": {"nodes": []},
                "defaultBranchRef": trunk});
            Ok(json!({"data": {"viewer": {"login": "me"}, "r0": one, "r1": null}}))
        }
    }

    const WAIT: Duration = Duration::from_secs(20);

    /// The parts of one poll.
    fn poll_of(rx: &mpsc::Receiver<Report>) -> Vec<Report> {
        let mut parts = vec![rx.recv_timeout(WAIT).unwrap()];
        while !parts.last().unwrap().last {
            parts.push(rx.recv_timeout(WAIT).unwrap());
        }
        parts
    }

    fn paths(names: &[&str]) -> Vec<PathBuf> {
        names.iter().map(PathBuf::from).collect()
    }

    const ALL: Wants = Wants {
        prs: true,
        remote_repos: true,
    };

    #[test]
    fn the_first_whole_list_is_read_at_once_and_in_parts() {
        let fake = Fake::new("SUCCESS");
        let (poller, rx) = fake.start();
        poller.settings(ALL, Duration::from_secs(3600));
        assert!(
            rx.recv_timeout(Duration::from_millis(50)).is_err(),
            "no repos yet"
        );
        let asked = Instant::now();
        poller.set_repos(paths(&["a", "gone", "none"]), true);
        let parts = poll_of(&rx);
        assert!(asked.elapsed() < Duration::from_millis(400), "no settling");
        assert_eq!(parts.len(), 3);
        let repos = parts.iter().find(|p| p.asked.len() == 2).unwrap();
        assert_eq!(repos.prs[Path::new("a")].len(), 1);
        assert!(!repos.prs.contains_key(Path::new("gone")));
        assert_eq!(repos.trunks[Path::new("a")].oid, "m1");
        assert_eq!(repos.pushed.len(), 1);
        let remote: Vec<RemoteRepo> = parts.iter().find_map(|p| p.remote_only.clone()).unwrap();
        assert_eq!(remote.len(), 1);
        let end = parts.last().unwrap();
        assert_eq!((&end.asked, &end.problem), (&paths(&["none"]), &None));
        // A later repo waits for more to come; a folder still being looked
        // through does too.
        let asked = Instant::now();
        poller.set_repos(paths(&["a", "b"]), true);
        poll_of(&rx);
        assert!(asked.elapsed() >= Duration::from_millis(400));
    }

    #[test]
    fn a_repo_git_cant_read_keeps_what_it_had_and_nothing_looks_uncloned() {
        let (poller, rx) = Fake::new("SUCCESS").start();
        poller.set_repos(paths(&["a", "bad"]), true);
        poller.settings(ALL, Duration::from_secs(3600));
        let parts = poll_of(&rx);
        assert!(parts.iter().all(|p| p.remote_only.is_none()));
        assert!(
            parts
                .iter()
                .all(|p| !p.asked.contains(&PathBuf::from("bad")))
        );
    }

    #[test]
    fn a_failed_poll_ends_with_its_reason() {
        let mut fake = Fake::new("SUCCESS");
        fake.offline = true;
        let (poller, rx) = fake.start();
        poller.set_repos(paths(&["a"]), true);
        poller.settings(ALL, Duration::from_secs(3600));
        let parts = poll_of(&rx);
        assert_eq!(parts.len(), 1);
        assert_eq!(parts[0].problem.as_deref(), Some("offline"));
        assert!(parts[0].asked.is_empty());
    }

    #[test]
    fn running_checks_are_asked_about_while_someone_looks() {
        let fake = Fake::new("PENDING");
        let (poller, rx) = fake.start();
        poller.set_repos(paths(&["a"]), true);
        poller.settings(ALL, Duration::from_secs(3600));
        poll_of(&rx);
        assert!(
            rx.recv_timeout(Duration::from_millis(100)).is_err(),
            "nobody looks"
        );
        poller.audience(Audience {
            view: true,
            notify: false,
        });
        let light = rx.recv_timeout(WAIT).unwrap();
        assert!(!light.last && light.asked.is_empty());
        assert_eq!(light.live.len(), 1);
        assert_eq!(
            (light.live[0].number, light.live[0].runs.runs.len()),
            (Some(1), 1)
        );
        let pr = &light.prs[Path::new("a")][0];
        assert_eq!(
            (pr.checks, pr.mergeable),
            (Checks::Pending, Mergeable::Conflicts)
        );
        assert_eq!(pr.title, "PR 1", "the rest as it was");
    }

    #[test]
    fn a_failure_is_asked_about_once_and_low_points_ask_nothing() {
        let fake = Fake::new("FAILURE");
        let (poller, rx) = fake.start();
        poller.set_repos(paths(&["a"]), true);
        poller.settings(ALL, Duration::from_secs(3600));
        poll_of(&rx);
        let light = rx.recv_timeout(WAIT).unwrap();
        assert_eq!(light.live[0].runs.runs[0].name, "lint");
        assert!(rx.recv_timeout(Duration::from_millis(100)).is_err());

        let mut polling = Polling::new(Reader {
            gh: Box::new(|_: &str| Err(String::new())),
            slug: Box::new(|_: &Path| Ok(None)),
            settle: SETTLE,
            after_push: SETTLE,
        });
        let now = Instant::now();
        let mut p = tests_pr();
        (p.id, p.checks) = ("x".into(), Checks::Pending);
        polling.prs.insert("a".into(), vec![p]);
        polling.wants.prs = true;
        assert_eq!(polling.light_at(now), None);
        polling.audience.view = true;
        assert_eq!(polling.light_at(now), Some(now));
        polling.light.asked = Some(now);
        assert_eq!(polling.light_at(now), Some(now + Duration::from_secs(20)));
        polling.light.points = Some(10);
        polling.light.reset = Some(now + SETTLE);
        polling.pushes.insert("a".into(), now);
        assert_eq!(polling.light_at(now), None);
        let later = now + Duration::from_secs(21);
        assert_eq!(polling.light_at(later), Some(now + LIGHT_GAP));
        polling.ask_light(later, &|_| panic!("no answer, no report"));
        assert_eq!(polling.light.failures, 1);
    }

    #[test]
    fn the_light_query_is_read_only_and_quotes_what_it_is_given() {
        let q = light_query(&Asked {
            prs: vec![("a".into(), 1, "PR_\"x".into())],
            trunks: vec![("a".into(), "o/r".into())],
            failed: Vec::new(),
        });
        assert!(q.starts_with("query{") && !q.to_lowercase().contains("mutation"));
        assert!(q.contains(r#"nodes(ids:["PR_\"x"])"#));
        assert_eq!(q.matches('{').count(), q.matches('}').count());
    }

    #[test]
    fn gh_errors_read_plainly() {
        assert_eq!(
            gh_error(
                "To get started with GitHub CLI, please run:  gh auth login",
                ""
            ),
            "gh isn't signed in; run gh auth login"
        );
        assert_eq!(
            gh_error("\nHTTP 502: Bad gateway\n", ""),
            "gh: HTTP 502: Bad gateway"
        );
        assert_eq!(gh_error("", ""), "gh: failed");
    }
}
