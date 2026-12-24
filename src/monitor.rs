//! The scheduler thread: watches the root, debounces events, runs checks on a
//! small worker pool and the periodic fetch sweep, and reports `Update`s.

use crate::config::Config;
use crate::git::{self, Look, RepoStatus};
use crate::watch::{
    self, CONFIG_QUIET, Class, Debouncer, Need, REPO_ICON_QUIET, REPOSET_MAX_WAIT, REPOSET_QUIET,
    RepoRoute, Room, Router,
};
use notify::{EventKindMask, RecommendedWatcher, RecursiveMode, Watcher};
use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime};

/// Every this many sweeps fetches every repo, pushed to or not.
const FULL_SWEEP_EVERY: u64 = 6;
/// Checks at once that fetch, as in `git::check_all`.
const MAX_FETCHES: usize = git::MAX_PARALLEL;
/// Checks at once that don't: as many as the PC has cores, within these.
/// Each runs two git calls side by side.
const MIN_LOCAL: usize = 4;
const MAX_LOCAL: usize = 8;
const HEALTH_EVERY: Duration = Duration::from_secs(60);
/// Without a working watch: a local sweep this often, and a new watch attempt.
const POLL_EVERY: Duration = Duration::from_secs(60);
const RETRY_WATCH_EVERY: Duration = Duration::from_secs(5 * 60);
/// A wall-clock jump this much larger than the monotonic one means the
/// machine slept.
const RESUME_JUMP: Duration = Duration::from_secs(30);
/// After resume the network needs a moment before a fetch can work.
const RESUME_FETCH_DELAY: Duration = Duration::from_secs(15);
/// Retry delays for a repo whose fetch failed, then the last one repeats.
const FETCH_BACKOFF: [Duration; 3] = [
    Duration::from_secs(60),
    Duration::from_secs(2 * 60),
    Duration::from_secs(5 * 60),
];
const SHUTDOWN_WAIT: Duration = Duration::from_secs(1);
/// A rediscovery the user didn't ask for (folder events, a rescan, a local
/// sweep) starts no sooner than this many walk durations after the last
/// walk ended, so folder churn on a big root (a whole drive) can't keep the
/// disk busy walking.
const WALK_GAP_FACTOR: u32 = 10;
/// A walk taking longer than this is logged.
const SLOW_WALK: Duration = Duration::from_secs(1);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WatchMode {
    Events,
    Polling {
        reason: String,
    },
    /// `watch: false`: interval sweeps only.
    Off,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    RefreshAll,
    /// A config the app changed in memory, e.g. a menu toggle that
    /// config.json (unparsable mid-edit) couldn't take. A later good reload
    /// of the file replaces it, as it does in the app.
    Apply(Box<Config>),
    /// Fetch this repo now, if this monitor watches it.
    Fetch(PathBuf),
    /// When GitHub last saw a push to each repo with a GitHub `origin`, from
    /// the pull request poll (ISO 8601).
    Pushed(HashMap<PathBuf, String>),
    /// The repos in the order the panel lists them: checks and fetches
    /// due together go in this order, so the top of the panel is first.
    Order(Vec<PathBuf>),
    Shutdown,
}

#[derive(Clone, Debug)]
pub enum Update {
    Config(Result<Config, String>),
    Repos {
        repos: Vec<PathBuf>,
        /// Why the list may be incomplete (see `Discovery::capped`).
        capped: Option<String>,
    },
    Started {
        repo: PathBuf,
        // The app shows every check alike; the tests tell fetches apart.
        #[cfg_attr(not(test), allow(dead_code))]
        fetch: bool,
    },
    /// A repo's status, and whether it comes right after gitstat's own
    /// fetch: only then did gitstat move its remote branches.
    Status(RepoStatus, bool),
    SweepStarted,
    /// Every repo has been looked at once without the network; the first
    /// fetches may still run.
    LocalDone,
    SweepDone,
    Mode(WatchMode),
    /// A repo's `.gitstat/icon.svg` changed: the folder icons need another
    /// look even if no status did.
    RepoIcons,
}

enum Msg {
    Cmd(Command),
    Fs(notify::Result<notify::Event>),
    Done(Box<Done>),
    Walked(Walked),
}

/// A repo walk's result, from the walk thread.
struct Walked {
    /// The root generation the walk was started for.
    generation: u64,
    /// Which walk this was (see `Scheduler::walks`).
    seq: u64,
    /// `None` if the walk panicked.
    discovery: Option<git::Discovery>,
    took: Duration,
}

struct Done {
    /// The root generation the check was started for.
    generation: u64,
    repo: PathBuf,
    need: Need,
    status: RepoStatus,
    ignored: Vec<String>,
}

pub struct Monitor {
    tx: mpsc::Sender<Msg>,
    thread: Option<JoinHandle<()>>,
}

impl Monitor {
    #[cfg(test)]
    pub fn start(config_file: PathBuf, sink: impl Fn(Update) + Send + 'static) -> Monitor {
        Self::start_slot(config_file, 0, None, sink)
    }

    /// A monitor for the folder at `slot` in the config's
    /// [`Config::roots`]. It starts from `config` when given (the app's,
    /// which may hold more than the file), else from the file. Every
    /// monitor rereads the config file itself; only slot 0 reports it. A
    /// slot past the list watches nothing.
    pub fn start_slot(
        config_file: PathBuf,
        slot: usize,
        config: Option<Config>,
        sink: impl Fn(Update) + Send + 'static,
    ) -> Monitor {
        let (tx, rx) = mpsc::channel();
        // Event paths come back in the form the watch was given; make it absolute
        // so they compare equal to the config file.
        let config_file = std::path::absolute(&config_file).unwrap_or(config_file);
        let scheduler_tx = tx.clone();
        let thread = thread::Builder::new()
            .name("gitstat-monitor".into())
            .spawn(move || {
                Scheduler::new(config_file, slot, config, Box::new(sink), scheduler_tx).run(rx)
            })
            .ok();
        Monitor { tx, thread }
    }

    pub fn send(&self, c: Command) {
        let _ = self.tx.send(Msg::Cmd(c));
    }
}

impl Drop for Monitor {
    /// Tells the scheduler to stop; running `git` workers are left to
    /// finish. The app drops a monitor on the UI thread, so the wait for
    /// the scheduler runs on a thread of its own; tests wait here, so a
    /// test's folder is let go before it is removed.
    fn drop(&mut self) {
        self.send(Command::Shutdown);
        let Some(thread) = self.thread.take() else {
            return;
        };
        let reap = move || {
            let deadline = Instant::now() + SHUTDOWN_WAIT;
            while !thread.is_finished() && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(10));
            }
            if thread.is_finished() {
                let _ = thread.join();
            }
        };
        if cfg!(test) {
            reap();
        } else {
            let _ = thread::Builder::new()
                .name("gitstat-monitor-reap".into())
                .spawn(reap);
        }
    }
}

struct Retry {
    failures: usize,
    at: Option<Instant>,
}

struct Scheduler {
    config_file: PathBuf,
    /// Which of the config's folders this one watches.
    slot: usize,
    /// What repo names are relative to (see `Config::name_base`).
    name_base: PathBuf,
    sink: Box<dyn Fn(Update) + Send>,
    tx: mpsc::Sender<Msg>,
    config: Config,
    /// The last reload result, so the sweep-time reload reports only changes.
    loaded: Result<Config, String>,
    root: PathBuf,
    /// `config.depth()` as of the last re-root.
    depth: usize,
    /// Bumped when the root or depth changes; results for an older root are
    /// dropped.
    generation: u64,
    watcher: Option<RecommendedWatcher>,
    /// Git dirs outside the root that need their own watch.
    external: Vec<PathBuf>,
    mode: WatchMode,
    router: Router,
    debouncer: Debouncer,
    repos: Vec<PathBuf>,
    /// The last walk's cap message, if a cap cut it short.
    capped: Option<String>,
    /// When the last repo walk ended and how long it took.
    walked: Option<(Instant, Duration)>,
    /// Walks started on the walk thread so far; each one's number.
    walks: u64,
    /// The walk running on the walk thread, if one is.
    walking: Option<u64>,
    /// Another walk was asked for while one ran: it starts when that ends.
    walk_again: bool,
    /// The running sweep's fetches wait for this walk (or a later one), so
    /// the repos it finds are fetched too.
    sweep_walk: Option<u64>,
    /// The last status sent per repo, for `keep_fetch_error`.
    statuses: HashMap<PathBuf, RepoStatus>,
    /// Linked worktrees whose git dirs couldn't be read; retried on every
    /// rediscovery until they can.
    unresolved: HashSet<PathBuf>,
    /// The checks running, by kind.
    running: Room,
    /// The most that may run at once.
    limits: Room,
    /// The last failed fetch per common dir, until one goes through.
    failed_fetches: HashMap<String, RepoStatus>,
    /// Repos the current fetch sweep still waits for.
    sweep: HashSet<PathBuf>,
    /// Worktrees of the sweep whose common dir another one fetches: they
    /// get a local check after it...
    followers: HashSet<PathBuf>,
    /// ...and those it has now been asked for.
    after_fetch: HashSet<PathBuf>,
    /// Repos of the sweep waiting on a local check before their fetch.
    local_first: HashSet<PathBuf>,
    sweeping: bool,
    sweeps: u64,
    /// GitHub's last push time per repo, from the latest poll.
    pushed: HashMap<PathBuf, String>,
    /// That time as it was when a fetch of the repo started...
    fetching_push: HashMap<PathBuf, String>,
    /// ...and as of the last fetch that went through. A sweep skips the
    /// fetch while it is unchanged.
    fetched_push: HashMap<PathBuf, String>,
    /// The next sweep fetches every repo: Refresh now asked for it.
    full_fetch: bool,
    /// `None` while a sweep runs: the next one is timed from its end.
    next_sweep: Option<Instant>,
    retries: HashMap<PathBuf, Retry>,
    next_health: Option<Instant>,
    poll_at: Option<Instant>,
    retry_watch_at: Option<Instant>,
    reposet_at: Option<Instant>,
    /// When the first event (or rescan) asking for the pending walk came,
    /// which bounds how far later ones can push it back.
    reposet_first: Option<Instant>,
    config_at: Option<Instant>,
    /// When to send `RepoIcons` for the icon.svg changes seen since the last.
    repo_icons_at: Option<Instant>,
    last_wall: SystemTime,
    last_mono: Instant,
    /// The deadline the loop last waited for, to notice oversleeping.
    waited_until: Option<Instant>,
    /// When that wait ended.
    woke: Option<Instant>,
}

impl Scheduler {
    fn new(
        config_file: PathBuf,
        slot: usize,
        start: Option<Config>,
        sink: Box<dyn Fn(Update) + Send>,
        tx: mpsc::Sender<Msg>,
    ) -> Self {
        let loaded = Config::load_or_create(&config_file);
        let config = start.unwrap_or_else(|| loaded.clone().unwrap_or_default());
        let root = config.root(slot).unwrap_or_default();
        let name_base = config.name_base(&root);
        let depth = config.depth();
        Self {
            router: Router::new(root.clone(), depth, config_file.clone()),
            config_file,
            slot,
            name_base,
            sink,
            tx,
            config,
            loaded,
            root,
            depth,
            generation: 0,
            watcher: None,
            external: Vec::new(),
            mode: WatchMode::Off,
            debouncer: Debouncer::default(),
            repos: Vec::new(),
            capped: None,
            walked: None,
            walks: 0,
            walking: None,
            walk_again: false,
            sweep_walk: None,
            statuses: HashMap::new(),
            unresolved: HashSet::new(),
            running: Room { local: 0, fetch: 0 },
            limits: Room {
                local: thread::available_parallelism()
                    .map_or(MIN_LOCAL, |n| n.get().clamp(MIN_LOCAL, MAX_LOCAL)),
                fetch: MAX_FETCHES,
            },
            failed_fetches: HashMap::new(),
            sweep: HashSet::new(),
            followers: HashSet::new(),
            after_fetch: HashSet::new(),
            local_first: HashSet::new(),
            sweeping: false,
            sweeps: 0,
            pushed: HashMap::new(),
            fetching_push: HashMap::new(),
            fetched_push: HashMap::new(),
            full_fetch: false,
            next_sweep: None,
            retries: HashMap::new(),
            next_health: None,
            poll_at: None,
            retry_watch_at: None,
            reposet_at: None,
            reposet_first: None,
            config_at: None,
            repo_icons_at: None,
            last_wall: SystemTime::now(),
            last_mono: Instant::now(),
            waited_until: None,
            woke: None,
        }
    }

    fn run(mut self, rx: mpsc::Receiver<Msg>) {
        let now = Instant::now();
        if self.slot == 0 {
            (self.sink)(Update::Config(self.loaded.clone()));
        }
        // Here, not on the walk thread: there is nothing to do without it.
        self.walk_here(true, now);
        self.setup_watch(now);
        // `set_mode` reports only changes, and the mode starts out as Off.
        if self.mode == WatchMode::Off {
            self.emit(Update::Mode(WatchMode::Off));
        }
        self.start_sweep(false, now);

        loop {
            let now = Instant::now();
            self.detect_resume(now);
            self.run_timers(now);
            self.dispatch(now);
            let deadline = self.next_deadline();
            self.waited_until = deadline;
            let msg = match deadline {
                Some(at) => rx.recv_timeout(at.saturating_duration_since(Instant::now())),
                None => rx.recv().map_err(|_| RecvTimeoutError::Disconnected),
            };
            // Only how late the wait itself ended counts toward a resume,
            // not the work done for the message after it.
            self.woke = Some(Instant::now());
            match msg {
                Ok(Msg::Cmd(Command::Shutdown)) | Err(RecvTimeoutError::Disconnected) => break,
                Ok(Msg::Cmd(Command::RefreshAll)) => {
                    let now = Instant::now();
                    self.full_fetch = true;
                    self.poll_config(now);
                    self.start_sweep(true, now);
                }
                Ok(Msg::Cmd(Command::Fetch(repo))) => {
                    if self.repos.contains(&repo) {
                        self.retries.remove(&repo);
                        self.debouncer.request(&repo, Need::Fetch, Instant::now());
                    }
                }
                Ok(Msg::Cmd(Command::Pushed(pushed))) => self.on_pushed(pushed, Instant::now()),
                Ok(Msg::Cmd(Command::Order(order))) => self.debouncer.set_order(&order),
                Ok(Msg::Cmd(Command::Apply(config))) => {
                    if *config != self.config {
                        self.apply_config(*config, Instant::now());
                    }
                }
                Ok(Msg::Fs(event)) => self.on_fs(event, Instant::now()),
                Ok(Msg::Done(done)) => self.on_done(*done, Instant::now()),
                Ok(Msg::Walked(walked)) => self.on_walked(walked, Instant::now()),
                Err(RecvTimeoutError::Timeout) => {}
            }
        }
    }

    fn emit(&self, update: Update) {
        (self.sink)(update);
    }

    fn set_mode(&mut self, mode: WatchMode) {
        if self.mode != mode {
            self.mode = mode.clone();
            self.emit(Update::Mode(mode));
        }
    }

    fn next_deadline(&self) -> Option<Instant> {
        // With every place taken, the next `Done` is what frees one.
        let debounce = self.debouncer.next_deadline(self.room());
        [
            self.next_sweep,
            self.next_health,
            self.poll_at,
            self.retry_watch_at,
            self.reposet_at.filter(|_| self.walking.is_none()),
            self.config_at,
            self.repo_icons_at,
            debounce,
            self.retries.values().filter_map(|r| r.at).min(),
        ]
        .into_iter()
        .flatten()
        .min()
    }

    /// Sleep shows up as the wall clock running ahead of the monotonic one
    /// (Linux, macOS), or as a wait that ended far past its deadline
    /// (Windows, where `Instant` keeps counting through sleep).
    fn detect_resume(&mut self, now: Instant) {
        let wall = SystemTime::now();
        let mono = now.saturating_duration_since(self.last_mono);
        let wall_delta = wall.duration_since(self.last_wall).unwrap_or_default();
        let woke = self.woke.take().unwrap_or(now);
        let late = self
            .waited_until
            .map_or(Duration::ZERO, |at| woke.saturating_duration_since(at));
        self.last_wall = wall;
        self.last_mono = now;
        self.waited_until = None;
        if wall_delta > mono + RESUME_JUMP || late > RESUME_JUMP {
            self.local_sweep(now);
            self.next_sweep = Some(now + RESUME_FETCH_DELAY);
            if self.mode == WatchMode::Events {
                self.next_health = Some(now);
            }
        }
    }

    fn run_timers(&mut self, now: Instant) {
        let due = |at: Option<Instant>| at.is_some_and(|at| at <= now);
        if due(self.config_at) {
            self.config_at = None;
            self.reload_config(now);
        }
        if due(self.repo_icons_at) {
            self.repo_icons_at = None;
            self.emit(Update::RepoIcons);
        }
        // While a walk runs this waits for it, to keep the walk gap.
        if self.walking.is_none() && due(self.reposet_at) {
            self.spawn_walk();
        }
        if due(self.next_sweep) {
            self.poll_config(now);
            self.start_sweep(true, now);
        }
        if due(self.next_health) {
            self.next_health = Some(now + HEALTH_EVERY);
            self.health_check(now);
        }
        if due(self.poll_at) {
            self.poll_at = Some(now + POLL_EVERY);
            self.local_sweep(now);
        }
        if due(self.retry_watch_at) {
            self.retry_watch_at = Some(now + RETRY_WATCH_EVERY);
            self.setup_watch(now);
            if self.mode == WatchMode::Events {
                self.local_sweep(now);
            }
        }
        let imminent = self
            .next_sweep
            .is_some_and(|at| at <= now + FETCH_BACKOFF[0]);
        for (repo, retry) in &mut self.retries {
            if retry.at.is_some_and(|at| at <= now) {
                retry.at = None;
                // The sweep is about to fetch it anyway.
                if !imminent {
                    self.debouncer.request(repo, Need::Fetch, now);
                }
            }
        }
    }

    fn room(&self) -> Room {
        Room {
            local: self.limits.local.saturating_sub(self.running.local),
            fetch: self.limits.fetch.saturating_sub(self.running.fetch),
        }
    }

    fn running(&mut self, need: Need) -> &mut usize {
        match need {
            Need::Local => &mut self.running.local,
            Need::Fetch => &mut self.running.fetch,
        }
    }

    fn dispatch(&mut self, now: Instant) {
        let due = self.debouncer.due(now, self.room());
        // A deferred rescan just ran; it may have missed new repos too.
        if self.debouncer.take_rescanned() {
            self.schedule_walk(now);
        }
        for (repo, need) in due {
            let fetch = need == Need::Fetch;
            if fetch {
                match self.pushed.get(&repo) {
                    Some(p) => self.fetching_push.insert(repo.clone(), p.clone()),
                    None => self.fetching_push.remove(&repo),
                };
            }
            let look = match need {
                Need::Fetch => Look::Fetch,
                Need::Local if self.debouncer.whole(&repo) => Look::Local,
                Need::Local => Look::Refs,
            };
            let tx = self.tx.clone();
            let generation = self.generation;
            let worker_repo = repo.clone();
            let root = self.name_base.clone();
            let spawned = thread::Builder::new()
                .name("gitstat-check".into())
                .spawn(move || {
                    // Always report back, even if the check panics, so the repo
                    // never stays in flight.
                    let (status, ignored) = std::panic::catch_unwind(|| {
                        git::check_repo_detailed(&root, &worker_repo, look)
                    })
                    .unwrap_or_else(|_| {
                        let status = git::failed(&root, &worker_repo, "internal error");
                        (status, Vec::new())
                    });
                    let _ = tx.send(Msg::Done(Box::new(Done {
                        generation,
                        repo: worker_repo,
                        need,
                        status,
                        ignored,
                    })));
                });
            self.emit(Update::Started {
                repo: repo.clone(),
                fetch,
            });
            *self.running(need) += 1;
            if let Err(e) = spawned {
                self.on_done(
                    Done {
                        generation,
                        status: git::failed(&self.name_base, &repo, &e.to_string()),
                        repo,
                        need,
                        ignored: Vec::new(),
                    },
                    now,
                );
            }
        }
    }

    fn on_done(&mut self, done: Done, now: Instant) {
        let Done {
            generation,
            repo,
            need,
            status,
            ignored,
        } = done;
        let running = self.running(need);
        *running = running.saturating_sub(1);
        // A check for an older root still held its repo; release it, then
        // drop the result.
        self.debouncer.finished(&repo, now);
        if generation != self.generation {
            return;
        }
        if !self.repos.contains(&repo) {
            return;
        }
        if status.error.is_none() || status.fetch_failed {
            self.router.set_ignored(&repo, ignored);
        }
        let group = self.debouncer.group(&repo);
        let status = match (need, self.failed_fetches.get(&group)) {
            (Need::Local, Some(failed)) => git::keep_fetch_error(failed, status),
            _ => status,
        };
        self.statuses.insert(repo.clone(), status.clone());
        let fetched = need == Need::Fetch && !status.fetch_errored;
        self.emit(Update::Status(status.clone(), fetched));
        match need {
            Need::Fetch => self.fetch_ended(&repo, &group, &status, now),
            Need::Local => self.look_ended(&repo, &group, now),
        }
    }

    /// A check that didn't fetch is in: what the sweep holds back for it.
    fn look_ended(&mut self, repo: &Path, group: &str, now: Instant) {
        if self.local_first.remove(repo) {
            // Its quick look done, the fetch the sweep holds it for, unless
            // that is in by now from another worktree.
            let shares = self.followers.contains(repo) || self.after_fetch.contains(repo);
            if self.sweep.contains(repo) && !shares {
                self.debouncer.request_next(repo, Need::Fetch, now);
            }
            self.report_local_done();
        }
        if self.after_fetch.remove(repo) {
            self.sweep.remove(repo);
            self.finish_sweep_if_done(now);
        } else if self.followers.contains(repo) && !self.fetch_pending(group) {
            self.follow_fetch(repo, now);
        }
    }

    /// A fetch is in. It covers every worktree that shares the common dir.
    fn fetch_ended(&mut self, repo: &Path, group: &str, status: &RepoStatus, now: Instant) {
        let pushed = self.fetching_push.remove(repo);
        let family: Vec<PathBuf> = self
            .repos
            .iter()
            .filter(|r| self.debouncer.group(r) == group)
            .cloned()
            .collect();
        self.sweep.remove(repo);
        self.followers.remove(repo);
        self.after_fetch.remove(repo);
        if self.local_first.remove(repo) {
            self.report_local_done();
        }
        // Even when the local status failed too: the fetch still did.
        if status.fetch_errored {
            self.failed_fetches
                .insert(group.to_string(), status.clone());
            let retry = self.retries.entry(repo.to_path_buf()).or_insert(Retry {
                failures: 0,
                at: None,
            });
            let delay = FETCH_BACKOFF[retry.failures.min(FETCH_BACKOFF.len() - 1)];
            retry.failures += 1;
            retry.at = Some(now + delay);
        } else {
            self.failed_fetches.remove(group);
        }
        for r in &family {
            match &pushed {
                Some(p) if !status.fetch_errored => self.fetched_push.insert(r.clone(), p.clone()),
                _ => self.fetched_push.remove(r),
            };
            if !status.fetch_errored {
                self.retries.remove(r);
            }
        }
        // Not fetched after all: its own config isn't trusted, say. Another
        // worktree's may be.
        if !status.fetch_errored && status.error.is_some() {
            self.lead_followers(now);
        }
        for r in family.iter().filter(|r| *r != repo) {
            if self.followers.contains(r) {
                // One being checked goes on from there.
                if !self.fetch_pending(group) && !self.debouncer.is_running(r) {
                    self.follow_fetch(r, now);
                }
                continue;
            }
            let differs = self
                .statuses
                .get(r)
                .is_some_and(|s| s.fetch_errored != status.fetch_errored);
            // With no watch, nothing else says that its refs moved.
            if differs || self.mode != WatchMode::Events {
                self.debouncer.recheck(r, now);
            }
        }
        self.finish_sweep_if_done(now);
    }

    /// The look at a worktree that follows the fetch it shares.
    fn follow_fetch(&mut self, repo: &Path, now: Instant) {
        self.followers.remove(repo);
        self.after_fetch.insert(repo.to_path_buf());
        self.debouncer.request_next(repo, Need::Local, now);
    }

    /// Whether the sweep has a fetch to come, or running, in this common dir.
    fn fetch_pending(&self, group: &str) -> bool {
        self.sweep.iter().any(|r| {
            !self.followers.contains(r)
                && !self.after_fetch.contains(r)
                && self.debouncer.group(r) == group
        })
    }

    /// Lets a worktree fetch for itself and the rest when the one that was
    /// to do it is gone.
    fn lead_followers(&mut self, now: Instant) {
        let waiting: Vec<PathBuf> = self
            .repos
            .iter()
            .filter(|r| self.followers.contains(*r))
            .cloned()
            .collect();
        for repo in waiting {
            if self.fetch_pending(&self.debouncer.group(&repo)) {
                continue;
            }
            self.followers.remove(&repo);
            // Its quick look, if still to come, asks for the fetch itself.
            if !self.local_first.contains(&repo) {
                self.debouncer.request_next(&repo, Need::Fetch, now);
            }
        }
    }

    fn report_local_done(&self) {
        if self.sweeping && self.local_first.is_empty() {
            self.emit(Update::LocalDone);
        }
    }

    /// A fetch of every repo. Every sweep looks for new repos first (`walk`,
    /// unless a walk just ran): events can be dropped silently (network
    /// shares), and `watch: false` has none. The fetches start once that
    /// walk is in, so the repos it finds are fetched too.
    fn start_sweep(&mut self, walk: bool, now: Instant) {
        if !self.sweeping {
            self.sweeping = true;
            self.emit(Update::SweepStarted);
        }
        self.next_sweep = None;
        self.sweeps += 1;
        // The sweep replaces any pending retry.
        for retry in self.retries.values_mut() {
            retry.at = None;
        }
        if walk {
            // The walk started now, or the one queued behind a running one.
            self.sweep_walk = Some(self.walks + 1);
            self.request_walk();
        } else {
            self.sweep_walk = None;
            self.fetch_all(now);
        }
    }

    /// Fetches every repo, except those GitHub has seen no push to since
    /// their last fetch: those get a local check. Every
    /// `FULL_SWEEP_EVERY`th sweep, and Refresh now, fetch them all, which
    /// also catches other remotes and deleted branches. A repo with no
    /// status yet gets a local check first, which needs no network, so
    /// the panel fills at once; its fetch follows. Worktrees of one repo
    /// share a fetch.
    fn fetch_all(&mut self, now: Instant) {
        // A sweep already running is part of this one.
        for repo in self.followers.drain().chain(self.after_fetch.drain()) {
            self.sweep.remove(&repo);
        }
        let mut groups = HashSet::new();
        let full = std::mem::take(&mut self.full_fetch) || self.sweeps % FULL_SWEEP_EVERY == 1;
        for repo in &self.repos {
            let unchanged = !full
                && self
                    .pushed
                    .get(repo)
                    .is_some_and(|p| self.fetched_push.get(repo) == Some(p));
            if unchanged {
                self.debouncer.request(repo, Need::Local, now);
                continue;
            }
            self.sweep.insert(repo.clone());
            let follows = !groups.insert(self.debouncer.group(repo));
            if follows {
                self.followers.insert(repo.clone());
            }
            if self.statuses.contains_key(repo) {
                if !follows {
                    self.debouncer.request(repo, Need::Fetch, now);
                }
            } else {
                self.local_first.insert(repo.clone());
                self.debouncer.request(repo, Need::Local, now);
            }
        }
        self.finish_sweep_if_done(now);
    }

    /// A GitHub poll's push times: a repo pushed to since its last fetch is
    /// fetched now, without waiting for the sweep; once for its worktrees.
    fn on_pushed(&mut self, pushed: HashMap<PathBuf, String>, now: Instant) {
        let mut groups = HashSet::new();
        for repo in &self.repos {
            let Some(p) = pushed.get(repo) else {
                continue;
            };
            let known = self.fetched_push.get(repo);
            if known.is_some_and(|k| k != p) && groups.insert(self.debouncer.group(repo)) {
                self.debouncer.request(repo, Need::Fetch, now);
            }
        }
        self.pushed = pushed;
    }

    fn finish_sweep_if_done(&mut self, now: Instant) {
        if self.sweeping && self.sweep_walk.is_none() && self.sweep.is_empty() {
            self.sweeping = false;
            let interval = jittered(self.config.interval(), &self.root, self.sweeps);
            // Keep an earlier one: the fetch a resume asked for while this
            // sweep was still running.
            let at = now + interval;
            self.next_sweep = Some(self.next_sweep.map_or(at, |n| n.min(at)));
            self.emit(Update::SweepDone);
        }
    }

    /// A Local check of every repo, and a fresh look for new ones. Events
    /// may have been missed (resume, no watch), so running checks rerun.
    fn local_sweep(&mut self, now: Instant) {
        self.schedule_walk(now);
        for repo in &self.repos {
            self.debouncer.recheck(repo, now);
        }
    }

    /// Lost events: a recheck of every repo and a fresh walk, rate-limited
    /// together. A deferred rescan rediscovers when it runs, in `dispatch`.
    fn rescan(&mut self, now: Instant) {
        if self.debouncer.rescan(now) {
            self.schedule_walk(now);
        }
    }

    fn on_fs(&mut self, event: notify::Result<notify::Event>, now: Instant) {
        let event = match event {
            Ok(event) => event,
            Err(_) => {
                // Lost events, and maybe a dead watch: the health check tells.
                if self.mode == WatchMode::Events {
                    self.rescan(now);
                    self.next_health = Some(now);
                }
                return;
            }
        };
        let events_on = self.mode == WatchMode::Events;
        if event.need_rescan() && events_on {
            self.rescan(now);
        }
        for path in &event.paths {
            // The root itself renamed or deleted: its watch is likely gone.
            if events_on && watch::same_path(path, &self.root) {
                self.next_health = Some(now);
            }
            let only_refs = self.router.moves_only_refs(path);
            for (repo, class) in self.router.classify(path, &event.kind) {
                match (class, repo) {
                    (Class::Config, _) => self.config_at = Some(now + CONFIG_QUIET),
                    // Only the config file's own watch is live outside Events mode.
                    _ if !events_on => {}
                    (Class::RepoSet, _) => self.schedule_walk(now),
                    // From the first change, so a steady stream of them
                    // still gets a look every `REPO_ICON_QUIET`.
                    (Class::RepoIcon, _) => {
                        self.repo_icons_at.get_or_insert(now + REPO_ICON_QUIET);
                    }
                    (Class::Ignore, _) | (_, None) => {}
                    (class, Some(repo)) if only_refs => {
                        self.debouncer.on_ref_event(&repo, class, now);
                    }
                    (class, Some(repo)) => self.debouncer.on_event(&repo, class, now),
                }
            }
        }
    }

    /// Asks for a walk the user didn't: after a trailing quiet window, at
    /// least `WALK_GAP_FACTOR` times the last walk's duration after it
    /// ended, and no later than `REPOSET_MAX_WAIT` after the first request
    /// (or that gap), however steady the churn.
    fn schedule_walk(&mut self, now: Instant) {
        let gap = self.walked.map(|(end, took)| end + took * WALK_GAP_FACTOR);
        let first = *self.reposet_first.get_or_insert(now);
        let quiet = (now + REPOSET_QUIET).max(gap.unwrap_or(now));
        let latest = first.max(gap.unwrap_or(first)) + REPOSET_MAX_WAIT;
        self.reposet_at = Some(quiet.min(latest));
    }

    /// Starts a walk on the walk thread, or queues one behind the walk
    /// running there.
    fn request_walk(&mut self) {
        if self.walking.is_some() {
            self.walk_again = true;
        } else {
            self.spawn_walk();
        }
    }

    /// The walk covers whatever asked for one so far.
    fn spawn_walk(&mut self) {
        self.walks += 1;
        self.walk_again = false;
        self.reposet_at = None;
        self.reposet_first = None;
        let (seq, generation) = (self.walks, self.generation);
        let (root, depth, tx) = (self.root.clone(), self.depth, self.tx.clone());
        let spawned = thread::Builder::new()
            .name("gitstat-walk".into())
            .spawn(move || {
                let started = Instant::now();
                let discovery = std::panic::catch_unwind(|| git::find_repos(&root, depth)).ok();
                let _ = tx.send(Msg::Walked(Walked {
                    generation,
                    seq,
                    discovery,
                    took: started.elapsed(),
                }));
            });
        self.walking = Some(seq);
        if spawned.is_err() {
            // No thread to spare: walk here instead.
            let started = Instant::now();
            let discovery = Some(git::find_repos(&self.root, self.depth));
            let walked = Walked {
                generation,
                seq,
                discovery,
                took: started.elapsed(),
            };
            self.on_walked(walked, Instant::now());
        }
    }

    fn on_walked(&mut self, walked: Walked, now: Instant) {
        let Walked {
            generation,
            seq,
            discovery,
            took,
        } = walked;
        if self.walking == Some(seq) {
            self.walking = None;
        }
        self.walk_took(took, now);
        // A walk for an older root is dropped; the new root walked already.
        if generation == self.generation
            && let Some(discovery) = discovery
        {
            self.apply_discovery(discovery, false, now);
        }
        if self.walking.is_none() {
            if self.walk_again {
                self.spawn_walk();
            } else if self.reposet_at.is_some() {
                // Asked for while this one ran: again, after the gap.
                self.schedule_walk(now);
            }
        }
        if self.sweep_walk.is_some_and(|wanted| seq >= wanted) {
            self.sweep_walk = None;
            self.fetch_all(now);
        }
    }

    fn walk_took(&mut self, took: Duration, now: Instant) {
        self.walked = Some((now, took));
        if took > SLOW_WALK {
            eprintln!(
                "gitstat: looking for repos in {} took {took:.1?}",
                self.root.display()
            );
        }
    }

    /// Walks on this thread, for a start or a new root, where nothing can
    /// go on without the repo list. `force` reports it even unchanged.
    fn walk_here(&mut self, force: bool, now: Instant) {
        let started = Instant::now();
        let discovery = git::find_repos(&self.root, self.depth);
        self.reposet_first = None;
        self.reposet_at = None;
        let end = Instant::now();
        self.walk_took(end - started, end);
        self.apply_discovery(discovery, force, now);
    }

    /// The sweep-time reload: a fallback for a missed config event, so it
    /// reports only a change.
    fn poll_config(&mut self, now: Instant) {
        if let Some(loaded) = read_config(&self.config_file)
            && loaded != self.loaded
        {
            self.apply_loaded(loaded, now);
        }
    }

    fn reload_config(&mut self, now: Instant) {
        if let Some(loaded) = read_config(&self.config_file) {
            self.apply_loaded(loaded, now);
        }
    }

    fn apply_loaded(&mut self, loaded: Result<Config, String>, now: Instant) {
        self.loaded = loaded.clone();
        if self.slot == 0 {
            self.emit(Update::Config(loaded.clone()));
        }
        // A broken file keeps the last good config running.
        if let Ok(config) = loaded
            && config != self.config
        {
            self.apply_config(config, now);
        }
    }

    fn apply_config(&mut self, config: Config, now: Instant) {
        let old = std::mem::replace(&mut self.config, config);
        let root = self.config.root(self.slot).unwrap_or_default();
        let name_base = self.config.name_base(&root);
        let depth = self.config.depth();
        // New names (a folder added or removed elsewhere) need every status
        // again, as a new root does.
        if !same_root(&root, &self.root) || depth != self.depth || name_base != self.name_base {
            self.generation += 1;
            self.root = root;
            self.name_base = name_base;
            self.depth = depth;
            self.router = Router::new(self.root.clone(), depth, self.config_file.clone());
            // Checks still running for the old root keep their repos busy.
            self.debouncer.next_root();
            self.repos.clear();
            self.capped = None;
            self.statuses.clear();
            self.unresolved.clear();
            self.retries.clear();
            self.failed_fetches.clear();
            self.sweep.clear();
            self.local_first.clear();
            self.followers.clear();
            self.after_fetch.clear();
            self.sweep_walk = None;
            self.external.clear();
            self.watcher = None;
            self.walk_here(true, now);
            self.setup_watch(now);
            self.start_sweep(false, now);
            return;
        }
        if old.ignore != self.config.ignore {
            self.walk_here(false, now);
        }
        if old.watch != self.config.watch {
            self.setup_watch(now);
            if self.mode == WatchMode::Events {
                // Changes made while not watching.
                self.local_sweep(now);
            }
        }
        if old.interval() != self.config.interval() && self.next_sweep.is_some() {
            self.next_sweep = Some(now + jittered(self.config.interval(), &self.root, self.sweeps));
        }
    }

    /// Takes in a walk's repo list and rebuilds the routes. `force` reports
    /// it even unchanged. Routes are rebuilt when the list changed or a
    /// worktree's git dirs couldn't be read last time.
    fn apply_discovery(&mut self, discovery: git::Discovery, force: bool, now: Instant) {
        let git::Discovery {
            repos: found,
            capped,
            pruned,
            entered,
        } = discovery;
        let found: Vec<PathBuf> = found
            .into_iter()
            .filter(|r| !self.config.is_ignored(&git::repo_name(&self.name_base, r)))
            .collect();
        self.router.set_pruned(&pruned);
        self.router.set_entered(&entered);
        self.router.set_capped(capped.is_some());
        let changed = found != self.repos || capped != self.capped;
        self.capped = capped;
        if !changed && !force && self.unresolved.is_empty() {
            return;
        }
        let added: Vec<PathBuf> = found
            .iter()
            .filter(|r| !self.repos.contains(r))
            .cloned()
            .collect();
        self.repos = found;
        let repos = &self.repos;
        self.debouncer.retain(repos);
        self.statuses.retain(|path, _| repos.contains(path));
        self.retries.retain(|path, _| repos.contains(path));
        self.sweep.retain(|path| repos.contains(path));
        let looking = !self.local_first.is_empty();
        self.local_first.retain(|path| repos.contains(path));
        self.followers.retain(|path| repos.contains(path));
        self.after_fetch.retain(|path| repos.contains(path));

        // A linked worktree's dirs may take a git call to find, so the ones
        // already found are kept; only new and unresolved repos ask again.
        let unresolved = std::mem::take(&mut self.unresolved);
        let known: HashMap<PathBuf, RepoRoute> = self
            .router
            .routes()
            .filter(|r| !force && !unresolved.contains(&r.path))
            .map(|r| (r.path.clone(), r.clone()))
            .collect();
        let ignored: HashMap<PathBuf, Vec<String>> = self
            .router
            .routes()
            .map(|r| (r.path.clone(), r.ignored.clone()))
            .collect();
        let mut routes: Vec<RepoRoute> = Vec::new();
        for repo in &self.repos {
            // A `.git` folder costs nothing to route, and may have just
            // replaced a `.git` file.
            let (mut route, resolved) = match known.get(repo) {
                Some(route) if !repo.join(".git").is_dir() => (route.clone(), true),
                _ => route_for(repo, &self.root),
            };
            route.ignored = ignored.get(repo).cloned().unwrap_or_default();
            if !resolved {
                self.unresolved.insert(repo.clone());
            }
            routes.push(route);
        }
        self.update_external(&routes);
        self.debouncer.set_groups(&routes);
        self.router.set_repos(routes);
        let groups: HashSet<String> = self.repos.iter().map(|r| self.debouncer.group(r)).collect();
        self.failed_fetches
            .retain(|group, _| groups.contains(group));

        // The startup sweep or a root change covers every repo already.
        if !force {
            for repo in &added {
                self.debouncer.request(repo, Need::Local, now);
            }
        }
        if changed || force {
            self.emit(Update::Repos {
                repos: self.repos.clone(),
                capped: self.capped.clone(),
            });
        }
        if looking {
            self.report_local_done();
        }
        self.lead_followers(now);
        self.finish_sweep_if_done(now);
    }

    /// Watches git dirs that live outside the root (linked worktrees of a
    /// repo elsewhere).
    fn update_external(&mut self, routes: &[RepoRoute]) {
        let mut dirs: Vec<PathBuf> = Vec::new();
        for dir in routes.iter().flat_map(|r| [&r.git_dir, &r.common_dir]) {
            if !watch::is_within(dir, &self.root) && !dirs.iter().any(|d| watch::same_path(d, dir))
            {
                dirs.push(dir.clone());
            }
        }
        // A common dir covers the worktree dirs inside it.
        let all = dirs.clone();
        dirs.retain(|d| {
            !all.iter()
                .any(|other| !watch::same_path(other, d) && watch::is_within(d, other))
        });
        if let Some(watcher) = &mut self.watcher
            && self.mode == WatchMode::Events
        {
            for gone in self.external.iter().filter(|d| !dirs.contains(d)) {
                let _ = watcher.unwatch(gone);
            }
            for new in dirs.iter().filter(|d| !self.external.contains(d)) {
                let _ = watcher.watch(new, RecursiveMode::Recursive);
            }
        }
        self.external = dirs;
    }

    /// (Re)creates the watcher: the root recursively when watching is on,
    /// the config file's folder when the root doesn't cover it, and the
    /// external git dirs.
    fn setup_watch(&mut self, now: Instant) {
        self.watcher = None;
        let tx = self.tx.clone();
        let handler = move |event| {
            let _ = tx.send(Msg::Fs(event));
        };
        let options = notify::Config::default().with_event_kinds(EventKindMask::CORE);
        let mut watcher = match RecommendedWatcher::new(handler, options) {
            Ok(watcher) => watcher,
            Err(e) => {
                self.enter_polling(format!("can't watch: {e}"), now);
                return;
            }
        };
        let root_result = if self.config.watch {
            Some(watcher.watch(&self.root, RecursiveMode::Recursive))
        } else {
            None
        };
        let root_ok = matches!(root_result, Some(Ok(())));
        let config_dir = match self.config_file.parent() {
            Some(dir) if !dir.as_os_str().is_empty() => dir.to_path_buf(),
            _ => PathBuf::from("."),
        };
        if !(root_ok && watch::is_within(&config_dir, &self.root)) {
            // Best effort: the sweep-time reload still catches edits.
            let _ = watcher.watch(&config_dir, RecursiveMode::NonRecursive);
        }
        if root_ok {
            for dir in &self.external {
                let _ = watcher.watch(dir, RecursiveMode::Recursive);
            }
        }
        self.watcher = Some(watcher);
        match root_result {
            None => {
                self.poll_at = None;
                self.retry_watch_at = None;
                self.next_health = None;
                self.set_mode(WatchMode::Off);
            }
            Some(Ok(())) => {
                self.poll_at = None;
                self.retry_watch_at = None;
                self.next_health = Some(now + HEALTH_EVERY);
                self.set_mode(WatchMode::Events);
            }
            Some(Err(e)) => self.enter_polling(format!("{}: {e}", self.root.display()), now),
        }
    }

    fn enter_polling(&mut self, reason: String, now: Instant) {
        if !self.config.watch {
            self.set_mode(WatchMode::Off);
            return;
        }
        self.next_health = None;
        self.poll_at.get_or_insert(now + POLL_EVERY);
        self.retry_watch_at.get_or_insert(now + RETRY_WATCH_EVERY);
        self.set_mode(WatchMode::Polling { reason });
    }

    /// A watch can die quietly (a network share dropping). Re-watch, and
    /// check everything if events may have been missed.
    fn health_check(&mut self, now: Instant) {
        if self.mode != WatchMode::Events {
            return;
        }
        let alive = self.watcher.as_ref().is_some_and(|w| {
            w.watched_paths().map_or(true, |paths| {
                paths.iter().any(|(p, _)| watch::same_path(p, &self.root))
            })
        });
        if !alive {
            // Events may have been lost whether or not the new watch works.
            self.setup_watch(now);
            self.rescan(now);
        }
    }
}

/// Reads the config file for a reload. A missing file (mid-save, or
/// deleted) is not reported: re-creating it here would fight the editor.
pub fn read_config(file: &Path) -> Option<Result<Config, String>> {
    if !file.exists() {
        return None;
    }
    Some(Config::load_or_create(file))
}

/// The routing entry for a repo, and whether its git dirs are known. A
/// `.git` folder is its own answer; a `.git` file (linked worktree) names
/// its dirs, and git is asked only when what it names doesn't look like
/// them. They are mapped back under the root's spelling when they are
/// inside it. If git can't say, the route falls back to `.git` (false).
fn route_for(repo: &Path, root: &Path) -> (RepoRoute, bool) {
    let dot_git = repo.join(".git");
    let (git_dir, common_dir, resolved) = if dot_git.is_dir() {
        (dot_git.clone(), dot_git, true)
    } else {
        match git::named_git_dirs(repo).or_else(|| git::git_dirs(repo)) {
            Some((git_dir, common)) => (respell(&git_dir, root), respell(&common, root), true),
            None => (dot_git.clone(), dot_git, false),
        }
    };
    let route = RepoRoute {
        path: repo.to_path_buf(),
        git_dir,
        common_dir,
        ignored: Vec::new(),
    };
    (route, resolved)
}

/// `D:/dev` and `D:\dev` are the same root, and so are two spellings of
/// one existing folder (`D:\dev\.`, a junction, a subst drive).
fn same_root(a: &Path, b: &Path) -> bool {
    if watch::same_path(a, b) {
        return true;
    }
    matches!((a.canonicalize(), b.canonicalize()), (Ok(x), Ok(y)) if x == y)
}

/// git reports resolved paths; events use the root as configured (maybe
/// through a symlink, or an 8.3 name on Windows).
fn respell(path: &Path, root: &Path) -> PathBuf {
    let (Ok(real_path), Ok(real_root)) = (path.canonicalize(), root.canonicalize()) else {
        return path.to_path_buf();
    };
    match real_path.strip_prefix(&real_root) {
        Ok(rel) => root.join(rel),
        Err(_) => path.to_path_buf(),
    }
}

/// `interval` give or take up to 10%, so many gitstats (or many sweeps)
/// don't hit a shared remote in lockstep. Derived from the root and the
/// sweep count: no randomness crate needed.
fn jittered(interval: Duration, root: &Path, sweep: u64) -> Duration {
    let mut hasher = DefaultHasher::new();
    root.hash(&mut hasher);
    sweep.hash(&mut hasher);
    let unit = (hasher.finish() % 2001) as f64 / 1000.0 - 1.0;
    interval.mul_f64(1.0 + 0.1 * unit)
}

#[cfg(test)]
mod tests;
