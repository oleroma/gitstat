//! The app's shared state and the one input type the UI loop consumes.

use crate::config::{BadgeNumber, Category, Config, Filter};
use crate::git::RepoStatus;
use crate::icon::Badge;
use crate::monitor::WatchMode;
use crate::repo_graph::RepoGraph;
use crate::snapshot::{self, Snapshot};
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

// Only the Windows UI reads most fields; Linux builds this for its tests.
#[cfg_attr(not(windows), allow(dead_code))]
pub struct AppState {
    pub config_file: PathBuf,
    pub config: Config,
    pub config_error: Option<String>,
    /// Sorted by name (the path below the root), as `find_repos` returns
    /// them.
    pub statuses: Vec<RepoStatus>,
    /// Why the repo list may be incomplete: a discovery cap was hit.
    pub capped: Option<String>,
    /// Each watched folder's repos and cap message, by its slot in
    /// `config.roots()`; `statuses` holds the repos of all of them.
    slots: Vec<(Vec<PathBuf>, Option<String>)>,
    /// The folders (slots) whose repo list is in.
    listed: HashSet<usize>,
    /// Folders whose fetch sweep is running.
    sweeping_slots: HashSet<usize>,
    /// Each folder's watch mode; `mode` shows the worst.
    modes: Vec<WatchMode>,
    pub has_result: bool,
    /// Running on the defaults because config.json didn't parse at start
    /// and no good copy was kept: folder icons wait for a good config.
    pub config_held: bool,
    /// The folders (slots) whose repos have all been looked at once:
    /// `has_result` waits for all of them, so one fast folder can't show the
    /// rest as synced.
    known_slots: HashSet<usize>,
    /// The folders whose first sweep, with its fetches, is in.
    swept_slots: HashSet<usize>,
    /// What is known comes from before the first fetches: a repo unsynced
    /// is so for sure, but one that looks synced may turn out behind.
    pub provisional: bool,
    /// A fetch sweep is running.
    pub sweeping: bool,
    /// Repos with a check running, and since when.
    pub in_flight: HashMap<PathBuf, std::time::Instant>,
    /// Finished checks by repo, counted even when the status came back the
    /// same: a new tag or stash changes the timeline but not the status.
    checks: HashMap<PathBuf, u64>,
    pub last_checked: Option<String>,
    pub mode: WatchMode,
    /// Folders the folder-icon worker skipped, with the reason.
    pub folder_skips: Vec<(PathBuf, String)>,
    /// Each GitHub repo's pull requests from the last poll that could read
    /// it: open ones first, then recently merged and closed.
    pub prs: HashMap<PathBuf, Vec<crate::github::Pr>>,
    /// When GitHub last saw a push to each repo, from the same polls.
    pub pushed: HashMap<PathBuf, String>,
    /// The repos whose `prs` are still the last run's (snapshot.rs): what
    /// is new against those is no news.
    old_prs: HashSet<PathBuf>,
    /// No poll has ended since GitHub's lists were restored.
    pub github_old: bool,
    /// What is in flight, new and red across all repos, worked out off the
    /// UI thread: views read it as it is.
    pub fleet: std::sync::Arc<crate::fleet::Fleet>,
    /// Why the last GitHub poll read nothing.
    pub github_problem: Option<String>,
    /// The GitHub account's repos with no clone here, most recently pushed
    /// first.
    pub remote_repos: Vec<crate::github::RemoteRepo>,
    /// The same repos as statuses, by name, so the timeline can list them
    /// after the cloned ones. Never counted as unsynced.
    pub remote_statuses: Vec<RepoStatus>,
    /// What was typed into the panel or the window: only repos whose name
    /// or branch holds it are listed, with every section open. Not saved.
    pub filter: String,
}

impl AppState {
    pub fn new(config_file: PathBuf, config: Config, config_error: Option<String>) -> Self {
        let mode = if config.watch {
            WatchMode::Events
        } else {
            WatchMode::Off
        };
        Self {
            config_file,
            config,
            config_error,
            statuses: Vec::new(),
            capped: None,
            slots: Vec::new(),
            listed: HashSet::new(),
            sweeping_slots: HashSet::new(),
            modes: Vec::new(),
            has_result: false,
            config_held: false,
            known_slots: HashSet::new(),
            swept_slots: HashSet::new(),
            provisional: false,
            sweeping: false,
            in_flight: HashMap::new(),
            checks: HashMap::new(),
            last_checked: None,
            mode,
            folder_skips: Vec::new(),
            prs: HashMap::new(),
            pushed: HashMap::new(),
            old_prs: HashSet::new(),
            github_old: false,
            fleet: Default::default(),
            github_problem: None,
            remote_repos: Vec::new(),
            filter: String::new(),
            remote_statuses: Vec::new(),
        }
    }

    pub fn unsynced(&self) -> usize {
        self.statuses.iter().filter(|s| !s.is_synced()).count()
    }

    /// A problem worth showing instead of the repo summary.
    pub fn problem(&self) -> Option<String> {
        if let Some(e) = &self.config_error {
            return Some(e.clone());
        }
        if !self.has_result {
            return None;
        }
        self.config
            .roots()
            .into_iter()
            .find(|dir| !dir.is_dir())
            .map(|dir| format!("folder not found: {}", dir.display()))
    }

    /// Red with the configured count while any repo is unsynced; green
    /// with it, or a tick when it is 0, once all are synced and fetched.
    pub fn badge(&self) -> Badge {
        if !self.has_result {
            Badge::Checking
        } else if self.problem().is_some() {
            Badge::Problem
        } else if self.unsynced() == 0 && (self.provisional || self.counts_old_prs()) {
            Badge::Checking
        } else {
            match (self.unsynced(), self.badge_count()) {
                (0, 0) => Badge::AllSynced,
                (0, n) => Badge::Count(n),
                (_, n) => Badge::Unsynced(n),
            }
        }
    }

    /// Whether the badge's number goes by the last run's pull requests, or by none yet.
    fn counts_old_prs(&self) -> bool {
        let by_prs = |f: &Filter| {
            use Filter::{PullRequests, PullRequestsForYou, ReviewRequests};
            matches!(f, PullRequests | PullRequestsForYou | ReviewRequests)
        };
        let counted = match self.config.badge_number {
            BadgeNumber::PullRequests
            | BadgeNumber::PullRequestsForYou
            | BadgeNumber::ReviewRequests => true,
            BadgeNumber::Category(i) => {
                let categories = self.config.categories();
                // What an earlier category takes is not in this one.
                let mut seen = categories.iter().take(i as usize + 1);
                seen.any(|c| c.filters.iter().any(by_prs))
            }
            BadgeNumber::Unsynced
            | BadgeNumber::Dirty
            | BadgeNumber::Ahead
            | BadgeNumber::Behind => false,
            // It comes from the fleet, which says when it has them.
            BadgeNumber::NeedsYou => return !self.fleet.prs_known,
        };
        self.github_old && counted
    }

    /// What the badge's number counts, per config's `badge_number`.
    pub fn badge_count(&self) -> usize {
        let repos = |f: fn(&RepoStatus) -> bool| self.statuses.iter().filter(|s| f(s)).count();
        let prs = |f: fn(&crate::github::Pr) -> bool| {
            self.open_prs().into_iter().filter(|(_, p)| f(p)).count()
        };
        match self.config.badge_number {
            BadgeNumber::Unsynced => self.unsynced(),
            BadgeNumber::Dirty => repos(|s| s.dirty),
            BadgeNumber::Ahead => repos(|s| s.ahead > 0 || !s.unpushed_branches.is_empty()),
            BadgeNumber::Behind => repos(|s| s.behind > 0),
            BadgeNumber::PullRequests => {
                let remote: u64 = self.remote_repos.iter().map(|r| r.open_prs).sum();
                prs(|_| true) + remote as usize
            }
            BadgeNumber::PullRequestsForYou => prs(crate::github::Pr::needs_attention),
            BadgeNumber::ReviewRequests => prs(|p| p.review_requested),
            BadgeNumber::NeedsYou => self.fleet.flight.needs_you,
            BadgeNumber::Category(i) => self
                .categorized(self.statuses.iter().collect(), unix_now())
                .get(i as usize)
                .map_or(0, Vec::len),
        }
    }

    /// Whether `s` passes `filter`, in a category that looks back `days`.
    pub fn passes(&self, filter: Filter, s: &RepoStatus, days: f64, now: i64) -> bool {
        if s.waiting {
            return false;
        }
        let prs = || {
            let all = self.prs.get(&s.path).into_iter().flatten();
            all.filter(|p| p.is_open())
        };
        let within = (days.max(0.0) * 86_400.0) as i64;
        match filter {
            Filter::Unsynced => !s.is_synced(),
            Filter::Synced => s.is_synced(),
            Filter::Dirty => s.dirty,
            Filter::Ahead => s.ahead > 0 || !s.unpushed_branches.is_empty(),
            Filter::Behind => s.behind > 0,
            Filter::NoUpstream => !s.has_upstream && s.error.is_none(),
            Filter::Erroring => s.error.is_some() || s.fetch_failed || s.fetch_errored,
            Filter::OffTrunk => s.off_trunk(),
            Filter::Stashes => s.stashes > 0,
            Filter::PullRequests => prs().next().is_some(),
            Filter::PullRequestsForYou => prs().any(crate::github::Pr::needs_attention),
            Filter::ReviewRequests => prs().any(|p| p.review_requested),
            Filter::Active => {
                let last = s.last_worked.max(s.last_commit);
                last > 0 && now - last <= within
            }
            Filter::Quiet => s.last_commit > 0 && now - s.last_commit > within,
        }
    }

    /// Whether `category` picks `s`: any of its filters, or all of them;
    /// one with none picks every repo.
    pub fn picks(&self, category: &Category, s: &RepoStatus, now: i64) -> bool {
        let pass = |f: &Filter| self.passes(*f, s, category.days, now);
        if category.filters.is_empty() {
            true
        } else if category.all {
            category.filters.iter().all(pass)
        } else {
            category.filters.iter().any(pass)
        }
    }

    /// `repos` sorted into the categories, in their order: each in the
    /// first that picks it; one no category picks is in none. One not looked
    /// at yet waits in the first the panel shows.
    pub fn categorized<'a>(
        &self,
        repos: Vec<&'a RepoStatus>,
        now: i64,
    ) -> Vec<Vec<&'a RepoStatus>> {
        let categories = self.config.categories();
        let mut out = vec![Vec::new(); categories.len()];
        for s in repos {
            let takes = |c: &Category| match s.waiting {
                true => c.panel,
                false => self.picks(c, s, now),
            };
            if let Some(i) = categories.iter().position(takes) {
                out[i].push(s);
            }
        }
        // A category with an order of its own.
        for (c, list) in categories.iter().zip(&mut out) {
            if c.sort.is_some() || c.reverse {
                self.sort_by(list, c.sort.unwrap_or(self.config.sort), c.reverse);
            }
        }
        out
    }

    /// The badge's number in words, when it counts something other than
    /// unsynced repos (which the summary already says).
    pub fn badge_note(&self) -> Option<String> {
        if !self.has_result || self.counts_old_prs() {
            return None;
        }
        let n = self.badge_count();
        let plural = |one: &str, many: &str| {
            if n == 1 {
                one.to_string()
            } else {
                many.to_string()
            }
        };
        let what = match self.config.badge_number {
            BadgeNumber::Unsynced => return None,
            BadgeNumber::Dirty => plural(
                "repo with uncommitted changes",
                "repos with uncommitted changes",
            ),
            BadgeNumber::Ahead => plural("repo to push", "repos to push"),
            BadgeNumber::Behind => plural("repo to pull", "repos to pull"),
            BadgeNumber::PullRequests => plural("open pull request", "open pull requests"),
            BadgeNumber::PullRequestsForYou => {
                plural("pull request needs you", "pull requests need you")
            }
            BadgeNumber::ReviewRequests => plural("review asked of you", "reviews asked of you"),
            BadgeNumber::NeedsYou => plural("thing needs you", "things need you"),
            BadgeNumber::Category(i) => {
                let label = self
                    .config
                    .categories()
                    .get(i as usize)
                    .map_or_else(String::new, |c| c.label.clone());
                format!("in {label}")
            }
        };
        Some(format!("{n} {what}"))
    }

    /// Replaces the status with the same path, or inserts it in name order
    /// (the order `find_repos` uses). A repo whose name changed (a new root
    /// above it) moves to its new place. Returns whether anything changed.
    pub fn merge_status(&mut self, status: RepoStatus) -> bool {
        if let Some(i) = self.statuses.iter().position(|s| s.path == status.path) {
            let existing = &mut self.statuses[i];
            if *existing == status {
                return false;
            }
            if existing.name == status.name {
                *existing = status;
                return true;
            }
            self.statuses.remove(i);
        }
        let key = status.name.to_lowercase();
        let at = self
            .statuses
            .partition_point(|s| s.name.to_lowercase() < key);
        self.statuses.insert(at, status);
        true
    }

    /// Counts a finished check of `path`.
    pub fn checked(&mut self, path: &Path) {
        *self.checks.entry(path.to_path_buf()).or_default() += 1;
    }

    /// How many checks of `path` have finished; the timeline reloads a
    /// strip when this moves past what it last loaded.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn checks(&self, path: &Path) -> u64 {
        self.checks.get(path).copied().unwrap_or(0)
    }

    /// `path`'s status from a check of this run: what news is told by. Not
    /// the last run's, which says nothing of when things happened.
    pub fn known(&self, path: &Path) -> Option<&RepoStatus> {
        self.checked_statuses().find(|s| s.path == path)
    }

    /// The statuses a check of this run brought.
    pub fn checked_statuses(&self) -> impl Iterator<Item = &RepoStatus> {
        self.statuses.iter().filter(|s| self.checks(&s.path) > 0)
    }

    /// The pull requests polls of this run read: what news is told by.
    pub fn polled_prs(&self) -> Cow<'_, HashMap<PathBuf, Vec<crate::github::Pr>>> {
        if self.old_prs.is_empty() {
            return Cow::Borrowed(&self.prs);
        }
        let polled = self.prs.iter().filter(|(p, _)| !self.old_prs.contains(*p));
        Cow::Owned(polled.map(|(p, prs)| (p.clone(), prs.clone())).collect())
    }

    /// Shows what the last run left, until this one's checks and polls
    /// bring their own. Returns the trees.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn restore(&mut self, last: Snapshot) -> Vec<(PathBuf, Arc<RepoGraph>)> {
        let mut trees = Vec::new();
        for repo in last.repos {
            let path = repo.status.path.clone();
            trees.extend(repo.tree.map(|t| (path.clone(), t)));
            if let Some(prs) = repo.prs {
                self.old_prs.insert(path.clone());
                self.prs.insert(path, prs);
            }
            self.merge_status(repo.status);
        }
        let mut remote = Vec::new();
        for (repo, tree) in last.remote {
            let path = crate::github::remote_path(&repo.slug);
            trees.extend(tree.map(|t| (path, t)));
            remote.push(repo);
        }
        self.set_remote_repos(remote);
        self.github_old = !self.prs.is_empty() || !self.remote_repos.is_empty();
        trees
    }

    /// What to show at the next start, from the top of the panel down, with
    /// each repo's tree from `tree`. `None` before this run knows better
    /// than the last.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn snapshot(&self, tree: impl Fn(&Path) -> Option<Arc<RepoGraph>>) -> Option<Snapshot> {
        if !self.has_result || self.config_held {
            return None;
        }
        let kept: HashMap<&Path, &RepoStatus> = self
            .statuses
            .iter()
            .filter(|s| !s.waiting && !self.config.is_ignored(&s.name))
            .map(|s| (s.path.as_path(), s))
            .collect();
        let order = self.panel_order();
        let repos = order.iter().filter_map(|p| kept.get(p.as_path()));
        Some(Snapshot {
            repos: repos
                .map(|&s| snapshot::Repo {
                    status: s.clone(),
                    prs: self.prs.get(&s.path).cloned(),
                    tree: tree(&s.path),
                })
                .collect(),
            remote: self
                .remote_repos
                .iter()
                .map(|r| (r.clone(), tree(&crate::github::remote_path(&r.slug))))
                .collect(),
        })
    }

    /// Takes in one folder's repo list. Until there is a result, the ones
    /// not looked at yet are listed as waiting. Returns (anything changed,
    /// a repo was dropped).
    pub fn set_slot_repos(
        &mut self,
        slot: usize,
        repos: Vec<PathBuf>,
        capped: Option<String>,
    ) -> (bool, bool) {
        if self.slots.len() <= slot {
            self.slots.resize_with(slot + 1, Default::default);
        }
        let known: HashSet<&Path> = self.statuses.iter().map(|s| s.path.as_path()).collect();
        let base = self
            .config
            .root(slot)
            .map(|root| self.config.name_base(&root))
            .unwrap_or_default();
        let new: Vec<RepoStatus> = repos
            .iter()
            .filter(|p| !self.has_result && !known.contains(p.as_path()))
            .map(|p| RepoStatus {
                name: crate::git::repo_name(&base, p),
                path: p.clone(),
                has_upstream: true,
                waiting: true,
                ..Default::default()
            })
            .collect();
        let found = !new.is_empty();
        for s in new {
            self.merge_status(s);
        }
        self.slots[slot] = (repos, capped);
        self.listed.insert(slot);
        let (changed, removed) = self.refresh_slots();
        (changed || found, removed)
    }

    /// A folder's repos have all been looked at, their fetches maybe not in
    /// yet. With every folder's, there is something to show.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn looked_at(&mut self, slot: usize) {
        self.known_slots.insert(slot);
        self.settle(self.config.roots().len().max(1));
    }

    /// A folder's sweep is done. True when this was the last folder to be
    /// swept for the first time.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn swept(&mut self, slot: usize) -> bool {
        let before = self.fetched();
        self.known_slots.insert(slot);
        self.swept_slots.insert(slot);
        self.settle(self.config.roots().len().max(1));
        !before && self.fetched()
    }

    /// Every repo has been fetched once: the folder icons may follow.
    pub fn fetched(&self) -> bool {
        self.has_result && !self.provisional
    }

    fn settle(&mut self, folders: usize) {
        let all = |slots: &HashSet<usize>| (0..folders).all(|s| slots.contains(&s));
        // A folder added later doesn't take back what is shown.
        if self.fetched() {
            return;
        }
        self.has_result |= all(&self.known_slots);
        self.provisional = !all(&self.swept_slots);
    }

    /// Forgets the folders from `count` on. Returns whether repos went.
    pub fn keep_slots(&mut self, count: usize) -> bool {
        self.sweeping_slots.retain(|&s| s < count);
        self.known_slots.retain(|&s| s < count);
        self.swept_slots.retain(|&s| s < count);
        self.listed.retain(|&s| s < count);
        // A removed folder may have been the last one still checking.
        self.settle(count);
        self.sweeping = !self.sweeping_slots.is_empty();
        self.modes.truncate(count);
        self.mode = worst_mode(&self.modes).unwrap_or_else(|| self.mode.clone());
        self.slots.truncate(count);
        self.refresh_slots().1
    }

    /// The repos of every watched folder.
    pub fn all_repos(&self) -> Vec<PathBuf> {
        self.slots
            .iter()
            .flat_map(|(r, _)| r.iter().cloned())
            .collect()
    }

    /// [`all_repos`](Self::all_repos), and until every folder has been looked through, also the
    /// last run's, which may be in one that hasn't.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn kept_repos(&self) -> Vec<PathBuf> {
        let listed = self.all_repos();
        let known: HashSet<&PathBuf> = listed.iter().collect();
        let paths = self.statuses.iter().map(|s| &s.path);
        let last: Vec<PathBuf> = paths.filter(|p| !known.contains(p)).cloned().collect();
        [listed, last].concat()
    }

    fn refresh_slots(&mut self) -> (bool, bool) {
        let mut all: HashSet<PathBuf> = self.all_repos().into_iter().collect();
        if !self.all_listed() {
            // The last run's may be in a folder still being looked through.
            let last = |s: &&RepoStatus| !s.waiting && self.checks(&s.path) == 0;
            all.extend(self.statuses.iter().filter(last).map(|s| s.path.clone()));
        }
        let before = self.statuses.len();
        self.retain_repos(|p| all.contains(p));
        let removed = self.statuses.len() != before;
        let capped = self.slots.iter().find_map(|(_, c)| c.clone());
        let capped_changed = self.capped != capped;
        self.capped = capped;
        (removed || capped_changed, removed)
    }

    /// A folder's sweep started or ended; `sweeping` is any folder's.
    pub fn set_sweeping(&mut self, slot: usize, on: bool) {
        if on {
            self.sweeping_slots.insert(slot);
        } else {
            self.sweeping_slots.remove(&slot);
        }
        self.sweeping = !self.sweeping_slots.is_empty();
    }

    /// A folder's watch mode; `mode` becomes the worst of them.
    pub fn set_mode(&mut self, slot: usize, mode: WatchMode) {
        if self.modes.len() <= slot {
            self.modes.resize(slot + 1, mode.clone());
        }
        self.modes[slot] = mode;
        self.mode = worst_mode(&self.modes).unwrap_or(WatchMode::Off);
    }

    /// Forgets repos no longer in the list.
    pub fn retain_repos(&mut self, keep: impl Fn(&Path) -> bool) {
        self.statuses.retain(|s| keep(&s.path));
        self.in_flight.retain(|p, _| keep(p));
        self.checks.retain(|p, _| keep(p));
        self.prs.retain(|p, _| keep(p));
        self.pushed.retain(|p, _| keep(p));
        self.old_prs.retain(|p| keep(p));
    }

    /// Folds in a part of a GitHub poll: it changes the repos it asked
    /// about alone. A failed poll keeps what the last good one read, so a
    /// network blip doesn't empty the list, but for the push times: ones
    /// GitHub no longer gives mustn't hold back the fetches.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn github_report(&mut self, report: crate::github::Report) {
        report.merge(&report.prs, &mut self.prs);
        report.merge(&report.pushed, &mut self.pushed);
        self.old_prs.retain(|p| !report.asked.contains(p));
        self.github_old &= !report.last;
        if let Some(remote) = report.remote_only {
            self.set_remote_repos(remote);
        }
        if report.last {
            if report.problem.is_some() {
                self.pushed.clear();
            }
            self.github_problem = report.problem;
        }
    }

    /// Whether every watched folder has been looked through for repos.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn all_listed(&self) -> bool {
        self.listed.len() >= self.config.roots().len().max(1)
    }

    /// Takes in the uncloned repos. One pushed to since the last list
    /// counts as checked, so its tree is read again.
    pub fn set_remote_repos(&mut self, mut remote: Vec<crate::github::RemoteRepo>) {
        remote.retain(|r| !self.config.is_ignored(&r.slug));
        for r in &remote {
            let pushed_before = self
                .remote_repos
                .iter()
                .find(|o| o.slug == r.slug)
                .map(|o| o.pushed_at.as_str());
            if pushed_before.is_some_and(|p| p != r.pushed_at) {
                self.checked(&crate::github::remote_path(&r.slug));
            }
        }
        let mut statuses: Vec<RepoStatus> = remote
            .iter()
            .map(|r| RepoStatus {
                name: r.slug.clone(),
                path: crate::github::remote_path(&r.slug),
                has_upstream: true,
                remote_only: true,
                last_commit: crate::github::unix_time(&r.pushed_at).unwrap_or(0),
                ..Default::default()
            })
            .collect();
        statuses.sort_by_cached_key(|s| s.name.to_lowercase());
        let listed: HashSet<PathBuf> = statuses.iter().map(|s| s.path.clone()).collect();
        self.checks
            .retain(|p, _| crate::github::remote_slug(p).is_none() || listed.contains(p));
        self.remote_statuses = statuses;
        self.remote_repos = remote;
    }

    /// Whether `section` of the repo list is folded; the panel and big
    /// mode share it, and config.json keeps it.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn folded(&self, section: crate::config::Section) -> bool {
        !self.filtering() && self.config.folded(section)
    }

    /// Whether a filter is typed.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn filtering(&self) -> bool {
        !self.filter.trim().is_empty()
    }

    /// The listed repos' open pull requests, most pressing first.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn open_prs(&self) -> Vec<(&RepoStatus, &crate::github::Pr)> {
        let order = crate::github::panel_order(
            self.prs
                .iter()
                .flat_map(|(path, prs)| prs.iter().map(move |p| (path.as_path(), p))),
        );
        order
            .into_iter()
            .filter_map(|(path, pr)| {
                let status = self.statuses.iter().find(|s| s.path == path)?;
                Some((status, pr))
            })
            .collect()
    }

    /// The name a repo is pinned, hidden or ignored by: as gitstat shows
    /// it, `owner/name` for one only on GitHub.
    pub fn listed_name(s: &RepoStatus) -> String {
        if s.remote_only {
            crate::github::remote_slug(&s.path)
                .unwrap_or(&s.name)
                .to_string()
        } else {
            s.name.clone()
        }
    }

    /// The floating view's repos at `now` (Unix seconds): the pinned ones
    /// in their order, then those worked on lately, the latest first,
    /// but for the ones taken out of it; the ones put in an order by hand
    /// before the rest. `lists` are the config's, or the ones the view
    /// holds until the config has them.
    pub fn float_repos_of(&self, lists: &FloatLists, now: i64) -> Vec<&RepoStatus> {
        use crate::config::same_name;
        let all = || self.statuses.iter().chain(&self.remote_statuses);
        let mut listed: Vec<&RepoStatus> = Vec::new();
        for name in &lists.pinned {
            if let Some(s) = all().find(|s| same_name(&Self::listed_name(s), name))
                && !listed.iter().any(|l| l.path == s.path)
            {
                listed.push(s);
            }
        }
        // The repos of the categories pinned to it, but for the ones
        // taken out of it.
        let pinned_categories: Vec<usize> = self
            .config
            .categories()
            .iter()
            .enumerate()
            .filter(|(_, c)| c.float)
            .map(|(i, _)| i)
            .collect();
        if !pinned_categories.is_empty() {
            let sorted = self.categorized(self.in_order(), now);
            for i in pinned_categories {
                for s in &sorted[i] {
                    let name = Self::listed_name(s);
                    let out = lists.hidden.iter().any(|h| same_name(h, &name))
                        || lists.taken_out.iter().any(|(k, _)| same_name(k, &name));
                    if !out && !listed.iter().any(|l| l.path == s.path) {
                        listed.push(s);
                    }
                }
            }
        }
        if let Some(within) = self.config.float_recent_secs() {
            let float = &self.config.float;
            let last = |s: &RepoStatus| {
                float.last_event(&Self::listed_name(s), s.last_worked.max(s.last_commit))
            };
            // Taken out, it stays out until something new happens in it;
            // one taken out before times were kept stays out.
            let out_since = |name: &str| -> Option<i64> {
                lists
                    .taken_out
                    .iter()
                    .find(|(k, _)| same_name(k, name))
                    .map(|(_, t)| *t)
                    .or_else(|| {
                        lists
                            .hidden
                            .iter()
                            .any(|h| same_name(h, name))
                            .then_some(i64::MAX)
                    })
            };
            let mut recent: Vec<(&RepoStatus, i64)> = self
                .statuses
                .iter()
                .map(|s| (s, last(s)))
                .filter(|&(s, t)| {
                    let name = Self::listed_name(s);
                    t > 0
                        && now - t <= within
                        && out_since(&name).is_none_or(|out| t > out)
                        && !listed.iter().any(|l| l.path == s.path)
                })
                .collect();
            recent.sort_by_cached_key(|&(s, t)| (std::cmp::Reverse(t), s.name.to_lowercase()));
            listed.extend(recent.into_iter().map(|(s, _)| s));
        }
        // Its own order, when it has one; then the rows put in an order
        // by hand first, in that order.
        let float = &self.config.float;
        if float.sort.is_some() || float.reverse {
            self.sort_by(
                &mut listed,
                float.sort.unwrap_or(self.config.sort),
                float.reverse,
            );
        }
        // Stable: the ones not put in an order keep theirs, after the rest.
        listed.sort_by_cached_key(|s| {
            let name = Self::listed_name(s);
            lists
                .order
                .iter()
                .position(|o| same_name(o, &name))
                .unwrap_or(usize::MAX)
        });
        listed
    }

    /// Whether `s` is pinned to the floating view.
    pub fn pinned(&self, s: &RepoStatus) -> bool {
        let name = Self::listed_name(s);
        self.config
            .float
            .pinned
            .iter()
            .any(|p| crate::config::same_name(p, &name))
    }

    /// Every cloned repo in the order the panel lists them: category by
    /// category, each in its own order, then those no category picks. The
    /// filter box is left out, so typing in it reorders nothing.
    pub fn panel_order(&self) -> Vec<PathBuf> {
        let all = self.in_order();
        let grouped = self.categorized(all.clone(), unix_now());
        let mut out: Vec<PathBuf> = grouped.iter().flatten().map(|s| s.path.clone()).collect();
        let picked: HashSet<&Path> = grouped.iter().flatten().map(|s| s.path.as_path()).collect();
        out.extend(
            all.iter()
                .filter(|s| !picked.contains(s.path.as_path()))
                .map(|s| s.path.clone()),
        );
        out
    }

    /// Every cloned repo in the configured order, whatever the filter box
    /// says: for what isn't filtered by it.
    pub fn in_order(&self) -> Vec<&RepoStatus> {
        let mut all: Vec<&RepoStatus> = self.statuses.iter().collect();
        self.sort_by(&mut all, self.config.sort, false);
        all
    }

    /// The first repo on screen, by the filter box: in the first category
    /// `shown` says is there, else on GitHub only.
    pub fn first_listed(&self, shown: fn(&Category) -> bool, now: i64) -> Option<&RepoStatus> {
        let categories = self.config.categories();
        self.categorized(self.sorted_for_panel(), now)
            .into_iter()
            .zip(&categories)
            .filter(|(_, c)| shown(c))
            .find_map(|(repos, _)| repos.first().copied())
            .or_else(|| self.sorted(&self.remote_statuses).first().copied())
    }

    /// The cloned repos in the configured order; the panel splits them
    /// into unsynced and synced keeping it.
    pub fn sorted_for_panel(&self) -> Vec<&RepoStatus> {
        self.sorted(&self.statuses)
    }

    /// `list` in the configured order, by name among equals.
    pub fn sorted<'a>(&self, list: &'a [RepoStatus]) -> Vec<&'a RepoStatus> {
        let mut sorted: Vec<&RepoStatus> = list.iter().filter(|s| self.matches(s)).collect();
        self.sort_by(&mut sorted, self.config.sort, false);
        sorted
    }

    /// Puts `list` in `sort`'s order, by name among equals; `reverse`,
    /// turned round, so what sorts first comes last.
    pub fn sort_by(&self, list: &mut [&RepoStatus], sort: crate::config::RepoSort, reverse: bool) {
        use crate::config::RepoSort;
        use std::cmp::Reverse;
        // Larger is earlier, then the name.
        list.sort_by_cached_key(|s| {
            let score: (i64, i64) = match sort {
                RepoSort::Name => (0, 0),
                RepoSort::Status => (-i64::from(severity(s)), 0),
                RepoSort::LastCommit => (s.last_commit, 0),
                RepoSort::LastWorked => (s.last_worked, 0),
                RepoSort::LastPullRequest => (self.last_pr_time(s), 0),
                RepoSort::OpenPullRequests => self.pr_counts(s),
                RepoSort::HangingBranches => (self.hanging(s) as i64, 0),
            };
            (Reverse(score), s.name.to_lowercase())
        });
        if reverse {
            list.reverse();
        }
    }

    /// Whether `s` passes the typed filter: its name or branch holds it,
    /// ignoring case. Everything passes an empty one.
    pub fn matches(&self, s: &RepoStatus) -> bool {
        let filter = self.filter.trim().to_lowercase();
        filter.is_empty()
            || s.name.to_lowercase().contains(&filter)
            || s.branch
                .as_deref()
                .is_some_and(|b| b.to_lowercase().contains(&filter))
    }

    /// When `s`'s newest pull request was last updated, Unix seconds.
    fn last_pr_time(&self, s: &RepoStatus) -> i64 {
        self.prs
            .get(&s.path)
            .into_iter()
            .flatten()
            .filter_map(|p| crate::github::unix_time(&p.updated_at))
            .max()
            .unwrap_or(0)
    }

    /// (needing you, open) pull requests of `s`.
    fn pr_counts(&self, s: &RepoStatus) -> (i64, i64) {
        if s.remote_only {
            // Compared as text: building a path per repo made sorting
            // hundreds of them quadratic in allocations.
            let slug = crate::github::remote_slug(&s.path);
            let open = self
                .remote_repos
                .iter()
                .find(|r| slug == Some(r.slug.as_str()))
                .map_or(0, |r| r.open_prs as i64);
            return (0, open);
        }
        let prs = self.prs.get(&s.path).map(Vec::as_slice).unwrap_or_default();
        let count = |f: fn(&crate::github::Pr) -> bool| prs.iter().filter(|p| f(p)).count() as i64;
        (
            count(crate::github::Pr::needs_attention),
            count(crate::github::Pr::is_open),
        )
    }

    /// `s`'s branches that aren't merged and have no open pull request; a
    /// merged pull request counts as merged (squash merges).
    pub fn hanging(&self, s: &RepoStatus) -> usize {
        let prs = self.prs.get(&s.path).map(Vec::as_slice).unwrap_or_default();
        s.unmerged
            .iter()
            .filter(|b| {
                !prs.iter().any(|p| {
                    p.is_for(b, &s.tips)
                        && (p.is_open() || p.state == crate::github::PrState::Merged)
                })
            })
            .count()
    }
}

/// Polling (watching failed somewhere) over interval only over events.
fn worst_mode(modes: &[WatchMode]) -> Option<WatchMode> {
    let rank = |m: &WatchMode| match m {
        WatchMode::Polling { .. } => 0,
        WatchMode::Off => 1,
        WatchMode::Events => 2,
    };
    modes.iter().min_by_key(|m| rank(m)).cloned()
}

/// 0 is worst: error, diverged, behind, ahead, dirty, no upstream, synced.
fn severity(s: &RepoStatus) -> u8 {
    if s.error.is_some() || s.operation.is_some() {
        0
    } else if s.is_diverged() {
        1
    } else if s.behind > 0 {
        2
    } else if s.ahead > 0 || !s.unpushed_branches.is_empty() {
        3
    } else if s.dirty {
        4
    } else if !s.has_upstream {
        5
    } else {
        6
    }
}

/// What the floating view lists, and how: see [`crate::config::FloatConfig`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FloatLists {
    pub pinned: Vec<String>,
    pub hidden: Vec<String>,
    pub taken_out: std::collections::BTreeMap<String, i64>,
    pub order: Vec<String>,
}

impl FloatLists {
    pub fn of(config: &Config) -> Self {
        let float = &config.float;
        Self {
            pinned: float.pinned.clone(),
            hidden: float.hidden.clone(),
            taken_out: float.taken_out.clone(),
            order: float.order.clone(),
        }
    }

    /// These lists with one change undone, the one that made `after` of
    /// `before`: what else has changed since stays.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn undone(&self, before: &Self, after: &Self) -> Self {
        let mut taken_out = self.taken_out.clone();
        for name in before.taken_out.keys().chain(after.taken_out.keys()) {
            let (was, became) = (before.taken_out.get(name), after.taken_out.get(name));
            if was == became || self.taken_out.get(name) != became {
                continue;
            }
            match was {
                Some(at) => taken_out.insert(name.clone(), *at),
                None => taken_out.remove(name),
            };
        }
        Self {
            pinned: undone_names(&self.pinned, &before.pinned, &after.pinned),
            hidden: undone_names(&self.hidden, &before.hidden, &after.hidden),
            taken_out,
            order: undone_names(&self.order, &before.order, &after.order),
        }
    }
}

/// `now` without the names a change from `before` to `after` added, and
/// with the ones it took away, each back near where it was.
fn undone_names(now: &[String], before: &[String], after: &[String]) -> Vec<String> {
    if now == after {
        return before.to_vec();
    }
    let has = |list: &[String], name: &str| list.iter().any(|n| crate::config::same_name(n, name));
    let mut names: Vec<String> = now
        .iter()
        .filter(|n| has(before, n) || !has(after, n))
        .cloned()
        .collect();
    for (i, name) in before.iter().enumerate() {
        if !has(after, name) && !has(&names, name) {
            names.insert(i.min(names.len()), name.clone());
        }
    }
    names
}

/// What happened in a repo, between its last status and `new`, that
/// brings it into the floating view: a branch it didn't have, local or
/// fetched, or files starting to change. None on its first status.
pub fn float_events(old: Option<&RepoStatus>, new: &RepoStatus) -> Vec<crate::config::FloatEvent> {
    use crate::config::FloatEvent;
    let Some(old) = old.filter(|o| !o.tips.is_empty()) else {
        return Vec::new();
    };
    let branch = |r: &str| {
        (r.starts_with("refs/heads/") || r.starts_with("refs/remotes/")) && !r.ends_with("/HEAD")
    };
    let mut events = Vec::new();
    if new
        .tips
        .iter()
        .any(|(r, _)| branch(r) && !old.tips.iter().any(|(o, _)| o == r))
    {
        events.push(FloatEvent::Branch);
    }
    if new.dirty && !old.dirty {
        events.push(FloatEvent::Changes);
    }
    events
}

/// The repos, by path, a pull request was opened in between two polls.
/// A repo the last poll didn't cover counts nothing.
pub fn new_pr_repos(
    old: &HashMap<PathBuf, Vec<crate::github::Pr>>,
    new: &HashMap<PathBuf, Vec<crate::github::Pr>>,
) -> Vec<PathBuf> {
    new.iter()
        .filter(|(path, prs)| {
            old.get(*path).is_some_and(|before| {
                // Only the newest open ones are read: numbers only grow,
                // so a new one is past every number seen before.
                let newest = before.iter().map(|b| b.number).max().unwrap_or(0);
                prs.iter().any(|p| p.is_open() && p.number > newest)
            })
        })
        .map(|(path, _)| path.clone())
        .collect()
}

/// Everything the UI loop reacts to, funnelled through one channel.
#[cfg(windows)]
pub enum Input {
    Tray(tray_icon::TrayIconEvent),
    Menu(tray_icon::menu::MenuEvent),
    /// A monitor's update, with the slot of the folder it watches.
    Monitor(usize, Box<crate::monitor::Update>),
    /// A click on the badge.
    Overlay,
    /// The badge was asked to grow into the floating view, or back.
    OverlayGrown(bool),
    /// The badge was dragged and dropped with its disc here (physical px).
    OverlayMoved(crate::layout::Rect),
    /// The floating view's rows were put in an order, or one was taken
    /// out, or that was undone.
    FloatLists(FloatLists),
    /// The floating view was made this wide, logical px.
    FloatWidth(f32),
    /// The folder-icon worker's report: skipped folders and why.
    FolderSkips(Vec<(PathBuf, String)>),
    /// A part of a GitHub poll.
    Github(crate::github::Report),
    /// The fleet's new state, and what became ready for you.
    Fleet(std::sync::Arc<crate::fleet::Fleet>, Vec<String>),
    /// The panel or the window opened with none open before (true), or the
    /// last of them closed: "since you looked", and how often running
    /// checks are asked about.
    Looking(bool),
    /// An in flight row (its id) set aside until it changes, or brought
    /// back.
    SetAside(String, bool),
    /// An install left a new build next to the exe (self_update.rs).
    NewBuild,
    /// A change made in the settings window.
    Action(crate::tray::TrayAction),
}

/// Now, Unix seconds.
pub fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn undoing_a_change_to_the_floating_view_keeps_what_came_after() {
        let names = |list: &[&str]| list.iter().map(|n| n.to_string()).collect::<Vec<_>>();
        let before = FloatLists {
            pinned: names(&["a", "b", "c"]),
            order: names(&["c", "b", "a"]),
            ..Default::default()
        };
        // "b" is taken out.
        let after = FloatLists {
            pinned: names(&["a", "c"]),
            hidden: names(&["b"]),
            taken_out: [("b".to_string(), 5)].into(),
            order: names(&["c", "a"]),
        };
        assert_eq!(after.undone(&before, &after), before);
        // "d" is pinned from its menu, and "e" taken out, before the undo.
        let mut now = after.clone();
        now.pinned.push("d".into());
        now.hidden.push("e".into());
        now.taken_out.insert("e".into(), 9);
        now.order.push("d".into());
        assert_eq!(
            now.undone(&before, &after),
            FloatLists {
                pinned: names(&["a", "b", "c", "d"]),
                hidden: names(&["e"]),
                taken_out: [("e".to_string(), 9)].into(),
                order: names(&["c", "b", "a", "d"]),
            }
        );
    }

    fn repo(name: &str) -> RepoStatus {
        RepoStatus {
            name: name.into(),
            path: PathBuf::from(name),
            has_upstream: true,
            ..Default::default()
        }
    }

    #[test]
    fn float_lists_pinned_then_lately_worked() {
        let day = 86_400;
        let now = 100 * day;
        let mut old = repo("old");
        old.last_worked = now - 10 * day;
        let mut today = repo("today");
        today.last_commit = now - 60;
        let mut yesterday = repo("Yesterday");
        yesterday.last_worked = now - day;
        let mut gone = repo("gone");
        gone.last_worked = now - 30;
        let mut s = state(vec![old, today, yesterday, gone, repo("never")]);
        s.config.float.pinned = vec!["OLD".into(), "missing".into(), "yesterday".into()];
        s.config.float.hidden = vec!["gone".into()];
        let names = |s: &AppState| -> Vec<String> {
            s.float_repos_of(&FloatLists::of(&s.config), now)
                .iter()
                .map(|r| r.name.clone())
                .collect()
        };
        assert_eq!(names(&s), ["old", "Yesterday", "today"]);
        // Lately worked on turned off: the pinned ones alone.
        s.config.float.recent_days = 0.0;
        assert_eq!(names(&s), ["old", "Yesterday"]);
        assert!(s.pinned(&s.statuses[0]) && !s.pinned(&s.statuses[1]));
        // Put in an order by hand: those first, the rest as they were.
        s.config.float.recent_days = 3.0;
        s.config.float.order = vec!["today".into(), "nowhere".into(), "yesterday".into()];
        assert_eq!(names(&s), ["today", "Yesterday", "old"]);
    }

    #[test]
    fn float_brings_repos_in_on_what_happens_and_keeps_taken_out_ones_out() {
        use crate::config::FloatEvent;
        let day = 86_400;
        let now = 100 * day;
        let mut patched = repo("patched");
        patched.last_commit = now - 3600;
        let mut quiet = repo("quiet");
        quiet.last_commit = now - 30 * day;
        let mut s = state(vec![patched, quiet]);
        let names = |s: &AppState| -> Vec<String> {
            s.float_repos_of(&FloatLists::of(&s.config), now)
                .iter()
                .map(|r| r.name.clone())
                .collect()
        };
        assert_eq!(names(&s), ["patched"]);
        // Taken out after its commit: out, until something new happens.
        s.config.float.hidden = vec!["patched".into()];
        s.config.float.taken_out.insert("patched".into(), now - 60);
        assert_eq!(names(&s), Vec::<String>::new());
        s.config.float.note("Patched", FloatEvent::Branch, now - 10);
        assert_eq!(names(&s), ["patched"]);
        // Branches don't count when switched off; commits alone don't
        // either when those are off.
        s.config.float.on_branch = false;
        assert_eq!(names(&s), Vec::<String>::new());
        // A new pull request in a quiet repo brings it in.
        s.config.float.note("quiet", FloatEvent::Pr, now - 5);
        assert_eq!(names(&s), ["quiet"]);
        s.config.float.on_pr = false;
        s.config.float.on_commit = false;
        assert_eq!(names(&s), Vec::<String>::new());
    }

    #[test]
    fn float_events_are_new_branches_and_changes_starting() {
        use crate::config::FloatEvent;
        let mut old = repo("r");
        old.tips = vec![
            ("refs/heads/main".into(), "a".into()),
            ("refs/remotes/origin/main".into(), "a".into()),
        ];
        // The first status is no news.
        assert!(float_events(None, &old).is_empty());
        let mut new = old.clone();
        new.tips[0].1 = "b".into();
        new.tips
            .push(("refs/remotes/origin/HEAD".into(), "a".into()));
        assert!(float_events(Some(&old), &new).is_empty());
        new.tips
            .push(("refs/remotes/origin/feature".into(), "c".into()));
        assert_eq!(float_events(Some(&old), &new), [FloatEvent::Branch]);
        new.dirty = true;
        assert_eq!(
            float_events(Some(&old), &new),
            [FloatEvent::Branch, FloatEvent::Changes]
        );
        // Still changing is no news.
        assert!(float_events(Some(&new), &new).is_empty());
    }

    fn state(statuses: Vec<RepoStatus>) -> AppState {
        let config = Config {
            path: std::env::temp_dir().to_string_lossy().into_owned(),
            ..Default::default()
        };
        let mut state = AppState::new(PathBuf::from("config.json"), config, None);
        state.statuses = statuses;
        state.has_result = true;
        state
    }

    #[test]
    fn the_filter_box_leaves_the_floating_view_alone() {
        let mut s = state(vec![repo("a"), repo("b")]);
        s.config.float.recent_days = 0.0;
        s.config.categories = vec![Category {
            float: true,
            ..Default::default()
        }];
        s.filter = "a".into();
        let listed = s.float_repos_of(&FloatLists::of(&s.config), 0);
        assert_eq!(listed.len(), 2);
    }

    #[test]
    fn enter_opens_the_first_repo_on_screen() {
        let mut dirty = repo("z-api");
        dirty.dirty = true;
        let mut s = state(vec![repo("a-api"), dirty]);
        s.filter = "api".into();
        let first = |s: &AppState, shown| s.first_listed(shown, 0).map(|r| r.name.clone());
        // "need you" is above "synced".
        assert_eq!(first(&s, |c| c.panel).as_deref(), Some("z-api"));
        let mut categories = s.config.categories();
        categories[0].panel = false;
        s.config.categories = categories;
        assert_eq!(first(&s, |c| c.panel).as_deref(), Some("a-api"));
        assert_eq!(first(&s, |c| c.window).as_deref(), Some("z-api"));
    }

    #[test]
    fn closed_pull_requests_pass_no_filter() {
        let mut s = state(vec![repo("a")]);
        let mut pr = crate::github::tests_pr();
        pr.review_requested = true;
        pr.state = crate::github::PrState::Merged;
        let passes = |s: &AppState, f| s.passes(f, &s.statuses[0], 1.0, 0);
        s.prs.insert(PathBuf::from("a"), vec![pr.clone()]);
        assert!(!passes(&s, Filter::PullRequests));
        assert!(!passes(&s, Filter::ReviewRequests));
        pr.state = crate::github::PrState::Open;
        s.prs.insert(PathBuf::from("a"), vec![pr]);
        assert!(passes(&s, Filter::PullRequests));
        assert!(passes(&s, Filter::ReviewRequests));
    }

    #[test]
    fn sorts_by_the_configured_key_then_name() {
        use crate::config::RepoSort;
        let mk = |name: &str, f: &dyn Fn(&mut RepoStatus)| {
            let mut r = repo(name);
            f(&mut r);
            r
        };
        let list = vec![
            mk("b", &|r| {
                r.last_commit = 30;
                r.last_worked = 1;
                r.unmerged = vec!["x".into(), "y".into()];
            }),
            mk("a", &|r| {
                r.last_commit = 10;
                r.last_worked = 3;
                r.dirty = true;
            }),
            mk("c", &|r| {
                r.last_commit = 20;
                r.last_worked = 2;
                r.unmerged = vec!["z".into()];
            }),
        ];
        let mut s = state(Vec::new());
        let order = |s: &AppState| -> Vec<String> {
            s.sorted(&list).iter().map(|r| r.name.clone()).collect()
        };
        assert_eq!(order(&s), ["a", "b", "c"]);
        s.filter = "B".into();
        assert_eq!(order(&s), ["b"]);
        assert!(!s.folded(crate::config::Section::Category(1)));
        s.filter.clear();
        assert!(s.folded(crate::config::Section::Category(1)));
        s.config.sort = RepoSort::Status;
        assert_eq!(order(&s), ["a", "b", "c"]);
        s.config.sort = RepoSort::LastCommit;
        assert_eq!(order(&s), ["b", "c", "a"]);
        s.config.sort = RepoSort::LastWorked;
        assert_eq!(order(&s), ["a", "c", "b"]);
        s.config.sort = RepoSort::HangingBranches;
        assert_eq!(order(&s), ["b", "c", "a"]);
        // An open PR on y leaves b one hanging branch, tied with c: by name.
        let mut pr = crate::github::tests_pr();
        pr.head_branch = "y".into();
        s.prs.insert(PathBuf::from("b"), vec![pr]);
        assert_eq!(s.hanging(&list[0]), 1);
        assert_eq!(order(&s), ["b", "c", "a"]);
        s.config.sort = RepoSort::OpenPullRequests;
        assert_eq!(order(&s), ["b", "a", "c"]);
        s.config.sort = RepoSort::LastPullRequest;
        assert_eq!(order(&s), ["b", "a", "c"]);
    }

    #[test]
    fn folders_combine_their_repos_sweeps_and_modes() {
        let mut s = state(vec![repo("a"), repo("b"), repo("c")]);
        let (a, b, c) = (PathBuf::from("a"), PathBuf::from("b"), PathBuf::from("c"));
        assert_eq!(
            s.set_slot_repos(0, vec![a.clone(), b.clone()], None),
            (true, true)
        );
        assert_eq!(s.statuses.len(), 2, "c belongs to no folder yet");
        s.merge_status(repo("c"));
        assert_eq!(
            s.set_slot_repos(1, vec![c.clone()], Some("cap".into())),
            (true, false)
        );
        assert_eq!(s.capped.as_deref(), Some("cap"));
        assert_eq!(s.all_repos(), [a, b, c]);
        // Folder 0 losing b drops it; folder 1's c stays.
        assert_eq!(
            s.set_slot_repos(0, vec![PathBuf::from("a")], None),
            (true, true)
        );
        assert_eq!(s.statuses.len(), 2);

        s.set_sweeping(0, true);
        s.set_sweeping(1, true);
        s.set_sweeping(0, false);
        assert!(s.sweeping);
        s.set_mode(0, WatchMode::Events);
        s.set_mode(1, WatchMode::Polling { reason: "x".into() });
        assert!(matches!(s.mode, WatchMode::Polling { .. }));

        // Folder 1 removed: its repo, sweep and mode go with it.
        assert!(s.keep_slots(1));
        assert_eq!(s.statuses.len(), 1);
        assert!(!s.sweeping && s.capped.is_none());
        assert_eq!(s.mode, WatchMode::Events);
        assert!(!s.keep_slots(1));
    }

    #[test]
    fn badge_counts_what_config_says_and_colours_by_sync() {
        use crate::config::BadgeNumber;
        let mut dirty = repo("dirty");
        dirty.dirty = true;
        let mut ahead = repo("ahead");
        ahead.ahead = 2;
        let mut both = repo("both");
        both.ahead = 1;
        both.behind = 1;
        let mut s = state(vec![dirty, ahead, both, repo("synced")]);
        s.has_result = true;
        let count = |s: &mut AppState, n: BadgeNumber| {
            s.config.badge_number = n;
            (s.badge_count(), s.badge())
        };
        assert_eq!(
            count(&mut s, BadgeNumber::Unsynced),
            (3, Badge::Unsynced(3))
        );
        assert_eq!(count(&mut s, BadgeNumber::Dirty), (1, Badge::Unsynced(1)));
        assert_eq!(count(&mut s, BadgeNumber::Ahead), (2, Badge::Unsynced(2)));
        assert_eq!(count(&mut s, BadgeNumber::Behind), (1, Badge::Unsynced(1)));
        // No PRs read: still red, since repos are unsynced.
        assert_eq!(
            count(&mut s, BadgeNumber::PullRequests),
            (0, Badge::Unsynced(0))
        );
        assert_eq!(s.badge_note().as_deref(), Some("0 open pull requests"));
        s.config.badge_number = BadgeNumber::Unsynced;
        assert_eq!(s.badge_note(), None);

        // All synced: green with a count, or the tick at 0.
        let mut s = state(vec![repo("a")]);
        s.has_result = true;
        s.remote_repos.push(crate::github::RemoteRepo {
            slug: "o/r".into(),
            url: String::new(),
            private: false,
            fork: false,
            pushed_at: String::new(),
            default_branch: String::new(),
            checks: crate::github::Checks::None,
            open_prs: 3,
        });
        assert_eq!(
            count(&mut s, BadgeNumber::PullRequests),
            (3, Badge::Count(3))
        );
        assert_eq!(
            count(&mut s, BadgeNumber::ReviewRequests),
            (0, Badge::AllSynced)
        );
        assert_eq!(count(&mut s, BadgeNumber::Unsynced), (0, Badge::AllSynced));
    }

    #[test]
    fn github_report_keeps_remote_repos_when_unread() {
        let mut s = state(Vec::new());
        assert!(s.folded(crate::config::Section::GithubOnly));
        let repo = crate::github::RemoteRepo {
            slug: "o/a".into(),
            url: "https://github.com/o/a".into(),
            private: false,
            fork: false,
            pushed_at: String::new(),
            default_branch: "main".into(),
            checks: crate::github::Checks::None,
            open_prs: 0,
        };
        s.github_report(crate::github::Report {
            remote_only: Some(vec![repo.clone()]),
            ..Default::default()
        });
        assert_eq!(s.remote_repos, std::slice::from_ref(&repo));
        // A failed poll reads no list: the last one stays.
        s.pushed.insert("r".into(), "2026".into());
        s.github_report(crate::github::Report {
            last: true,
            problem: Some("offline".into()),
            ..Default::default()
        });
        assert_eq!(s.remote_repos, [repo]);
        assert!(s.pushed.is_empty(), "the sweeps fetch every repo again");
        assert_eq!(s.github_problem.as_deref(), Some("offline"));
        s.github_report(crate::github::Report {
            remote_only: Some(Vec::new()),
            ..Default::default()
        });
        assert!(s.remote_repos.is_empty());
        assert!(s.github_problem.is_some(), "until a poll ends well");
        s.github_report(crate::github::Report {
            last: true,
            ..Default::default()
        });
        assert!(s.github_problem.is_none());
    }

    #[test]
    fn a_part_of_a_poll_changes_only_the_repos_it_asked_about() {
        let mut s = state(Vec::new());
        let prs = |names: &[&str]| -> HashMap<PathBuf, Vec<crate::github::Pr>> {
            let one = |n: &&str| (PathBuf::from(n), vec![crate::github::tests_pr()]);
            names.iter().map(one).collect()
        };
        s.prs = prs(&["kept", "gone", "read"]);
        s.pushed = HashMap::from([("gone".into(), "1".into()), ("kept".into(), "2".into())]);
        s.github_report(crate::github::Report {
            asked: vec!["gone".into(), "read".into(), "new".into()],
            prs: prs(&["read", "new"]),
            ..Default::default()
        });
        let mut left: Vec<&Path> = s.prs.keys().map(PathBuf::as_path).collect();
        left.sort_unstable();
        assert_eq!(left, ["kept", "new", "read"].map(Path::new));
        assert_eq!(s.pushed.len(), 1);
    }

    #[test]
    fn every_folder_is_listed_once_each_has_reported() {
        let mut s = state(Vec::new());
        s.config.path = "/a".into();
        s.config.more_paths = vec!["/b".into()];
        s.set_slot_repos(1, vec!["/b/r".into()], None);
        assert!(!s.all_listed());
        s.set_slot_repos(0, Vec::new(), None);
        assert!(s.all_listed());
        s.keep_slots(1);
        assert!(!s.all_listed());
        s.config.more_paths.clear();
        assert!(s.all_listed());
    }

    /// Folders report one after the other: what is known of the last run's repos in the others
    /// must not go with the first one's list.
    #[test]
    fn the_last_runs_repos_are_kept_until_every_folder_is_listed() {
        let mut s = state(vec![repo("/a/old"), repo("/b/r"), repo("/b/gone")]);
        s.config.path = "/a".into();
        s.config.more_paths = vec!["/b".into()];
        let paths = |all: &[&str]| all.iter().map(PathBuf::from).collect::<Vec<_>>();
        s.set_slot_repos(0, paths(&["/a/new"]), None);
        let mut kept = s.kept_repos();
        kept.sort();
        assert_eq!(kept, paths(&["/a/new", "/a/old", "/b/gone", "/b/r"]));
        s.set_slot_repos(1, paths(&["/b/r"]), None);
        assert_eq!(s.kept_repos(), paths(&["/a/new", "/b/r"]));
    }

    #[test]
    fn the_badge_can_count_what_needs_you() {
        let mut s = state(Vec::new());
        s.config.badge_number = BadgeNumber::NeedsYou;
        let mut fleet = crate::fleet::Fleet::default();
        fleet.flight.needs_you = 2;
        s.has_result = true;
        assert_eq!(s.badge(), Badge::Checking, "GitHub wasn't read yet");
        s.statuses.push(RepoStatus {
            ahead: 1,
            ..repo("a")
        });
        assert_eq!(
            s.badge(),
            Badge::Unsynced(0),
            "to push, whatever GitHub says"
        );
        fleet.prs_known = true;
        s.fleet = std::sync::Arc::new(fleet);
        assert_eq!(s.badge_count(), 2);
        assert_eq!(s.badge_note().as_deref(), Some("2 things need you"));
    }

    #[test]
    fn status_order_is_worst_first_then_name() {
        let synced = repo("a-synced");
        let dirty = RepoStatus {
            dirty: true,
            ..repo("B-dirty")
        };
        let ahead = RepoStatus {
            ahead: 1,
            ..repo("c-ahead")
        };
        let error = RepoStatus {
            error: Some("x".into()),
            ..repo("d-error")
        };
        let diverged = RepoStatus {
            ahead: 1,
            behind: 1,
            ..repo("e-diverged")
        };
        let dirty2 = RepoStatus {
            dirty: true,
            ..repo("a-dirty")
        };
        let mut s = state(vec![synced, dirty, ahead, error, diverged, dirty2]);
        s.config.sort = crate::config::RepoSort::Status;
        let names: Vec<&str> = s
            .sorted_for_panel()
            .iter()
            .map(|r| r.name.as_str())
            .collect();
        assert_eq!(
            names,
            [
                "d-error",
                "e-diverged",
                "c-ahead",
                "a-dirty",
                "B-dirty",
                "a-synced"
            ]
        );
    }

    #[test]
    fn merge_replaces_by_path_and_inserts_in_name_order() {
        let mut s = state(vec![repo("a"), repo("C")]);
        assert!(s.merge_status(repo("b")));
        assert!(!s.merge_status(repo("b")));
        assert!(s.merge_status(RepoStatus {
            dirty: true,
            ..repo("C")
        }));
        assert!(s.merge_status(repo("d")));
        let names: Vec<&str> = s.statuses.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, ["a", "b", "C", "d"]);
        assert!(s.statuses[2].dirty);
        // A new root renames a repo: it moves rather than staying put.
        assert!(s.merge_status(RepoStatus {
            name: "z".into(),
            ..repo("a")
        }));
        let names: Vec<&str> = s.statuses.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, ["b", "C", "d", "z"]);
        assert_eq!(s.statuses.len(), 4);
    }

    #[test]
    fn every_check_counts_even_when_the_status_is_unchanged() {
        let mut s = state(vec![repo("a")]);
        let a = Path::new("a");
        assert_eq!(s.checks(a), 0);
        assert!(!s.merge_status(repo("a")));
        s.checked(a);
        s.checked(a);
        assert_eq!(s.checks(a), 2);
        assert_eq!(s.checks(Path::new("b")), 0);
        s.retain_repos(|p| p != a);
        assert_eq!(s.checks(a), 0);
        assert!(s.statuses.is_empty());
    }

    /// The local results show as soon as they are in, but nothing is called
    /// synced before the fetches.
    #[test]
    fn local_results_show_before_the_fetches() {
        let config = Config {
            path: std::env::temp_dir().to_string_lossy().into_owned(),
            ..Default::default()
        };
        let mut s = AppState::new(PathBuf::from("config.json"), config, None);
        s.statuses = vec![repo("a")];
        assert_eq!(s.badge(), Badge::Checking);
        s.looked_at(0);
        assert!(s.has_result && !s.fetched());
        assert_eq!(s.badge(), Badge::Checking, "maybe behind");
        s.statuses[0].dirty = true;
        assert_eq!(s.badge(), Badge::Unsynced(1), "dirty for sure");
        assert!(s.swept(0));
        assert!(s.fetched());
        s.statuses[0].dirty = false;
        assert_eq!(s.badge(), Badge::AllSynced);
        // Once shown, a later sweep takes nothing back.
        s.looked_at(0);
        assert!(!s.swept(0));
        assert!(s.fetched());

        // With two folders, both must be in.
        let mut s = AppState::new(PathBuf::from("config.json"), s.config.clone(), None);
        s.config.more_paths = vec!["/gitstat-no-such-folder".into()];
        assert_eq!(s.config.roots().len(), 2);
        s.swept(0);
        assert!(!s.has_result);
        s.looked_at(1);
        assert!(s.has_result && !s.fetched());
        // The slow one is taken off the list.
        s.keep_slots(1);
        assert!(s.fetched());
    }

    /// With no snapshot, what discovery finds is listed at once.
    #[test]
    fn found_repos_wait_for_their_check_and_count_as_nothing() {
        let mut s = state(Vec::new());
        s.has_result = false;
        let root = s.config.root(0).unwrap();
        let (a, b) = (root.join("a"), root.join("b"));
        let found = vec![a.clone(), b.clone()];
        assert_eq!(s.set_slot_repos(0, found.clone(), None), (true, false));
        let row = &s.statuses[0];
        assert_eq!(
            (row.name.as_str(), row.label().as_str()),
            ("a", "checking…")
        );
        assert_eq!(s.badge(), Badge::Checking);
        for filter in [Filter::Unsynced, Filter::Synced, Filter::NoUpstream] {
            assert!(!s.passes(filter, row, 1.0, 0));
        }
        // On screen: in the first section the panel shows, not in "synced",
        // which starts folded.
        assert_eq!(s.categorized(s.in_order(), 0)[0].len(), 2);
        assert_eq!(s.panel_order(), found);
        assert!(s.known(&a).is_none());

        s.checked(&a);
        s.merge_status(RepoStatus {
            path: a.clone(),
            ..repo("a")
        });
        assert!(s.known(&a).is_some_and(|a| !a.waiting));
        assert_eq!(s.checked_statuses().count(), 1);
        // Kept for the next start: only what was looked at.
        s.swept(0);
        let kept = s.snapshot(|_| None).unwrap();
        assert_eq!(kept.repos.len(), 1);
        // Later finds are listed when their check is in, as before.
        s.set_slot_repos(0, vec![a, b, root.join("c")], None);
        assert_eq!(s.statuses.len(), 2);
    }

    #[test]
    fn badge_follows_results_and_problems() {
        let mut s = state(vec![repo("a")]);
        assert_eq!(s.badge(), Badge::AllSynced);
        s.statuses.push(RepoStatus {
            behind: 2,
            ..repo("b")
        });
        assert_eq!(s.badge(), Badge::Unsynced(1));
        s.config_error = Some("bad".into());
        assert_eq!(s.badge(), Badge::Problem);
        s.has_result = false;
        assert_eq!(s.badge(), Badge::Checking);
    }
}
