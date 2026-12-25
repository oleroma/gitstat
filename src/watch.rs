//! Turns raw filesystem events into "this repo needs a check" decisions:
//! the `Router` classifies paths, the `Debouncer` decides when to check.

use notify::EventKind;
use notify::event::{CreateKind, ModifyKind, RemoveKind};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Trailing quiet window after a git-dir event (HEAD, index, refs). A
/// commit's own writes come closer together than this.
pub const QUIET_META: Duration = Duration::from_millis(150);
/// Trailing quiet window after a worktree event: editors and builds write in bursts.
pub const QUIET_WORKTREE: Duration = Duration::from_secs(1);
/// Continuous churn still gets a check this often.
pub const MAX_WAIT: Duration = Duration::from_secs(5);
/// Minimum time between the end of one check of a repo and the start of the next.
pub const MIN_GAP: Duration = Duration::from_secs(2);
/// After a git-dir event the gap is this many times the last check's length,
/// so a stream of commits keeps git busy a quarter of the time at most, but
/// no shorter than [`MIN_META_GAP`] and no longer than [`MIN_GAP`].
const META_GAP_FACTOR: u32 = 3;
pub const MIN_META_GAP: Duration = Duration::from_millis(250);
/// A watcher overflow (rescan) checks every repo at most this often.
pub const RESCAN_MIN_GAP: Duration = Duration::from_secs(10);
/// While overflows keep coming (an `npm install`, a big checkout), the gap
/// doubles up to this, so the churn doesn't keep every repo rechecked.
pub const RESCAN_MAX_GAP: Duration = Duration::from_secs(120);
pub const REPOSET_QUIET: Duration = Duration::from_secs(1);
/// Folder churn that never pauses still gets a rediscovery this long after
/// its first event (or after the walk gap, if that ends later).
pub const REPOSET_MAX_WAIT: Duration = Duration::from_secs(5);
pub const CONFIG_QUIET: Duration = Duration::from_millis(300);
/// How long after a repo's `.gitstat/icon.svg` changes the folder icons
/// get another look: an editor's save is done by then.
pub const REPO_ICON_QUIET: Duration = Duration::from_millis(500);

/// What an event means for the repo it belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Class {
    Ignore,
    Worktree,
    GitMeta,
    RemoteRefs,
    RepoSet,
    Config,
    /// The repo's own folder icon, `.gitstat/icon.svg`, or its folder.
    RepoIcon,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RepoRoute {
    pub path: PathBuf,
    pub git_dir: PathBuf,
    pub common_dir: PathBuf,
    /// Ignored directory prefixes (with their trailing `/`) and ignored
    /// files, relative to `path`, from `git status --ignored`.
    pub ignored: Vec<String>,
}

/// A route with its paths folded for comparison.
struct Keyed {
    route: RepoRoute,
    path: String,
    git_dir: String,
    common_dir: String,
    /// Ignored directory prefixes, folded.
    ignored: Vec<String>,
    /// Ignored files outside those, folded.
    ignored_files: HashSet<String>,
}

impl Keyed {
    fn new(route: RepoRoute) -> Self {
        let mut keyed = Self {
            path: key(&route.path),
            git_dir: key(&route.git_dir),
            common_dir: key(&route.common_dir),
            ignored: Vec::new(),
            ignored_files: HashSet::new(),
            route,
        };
        keyed.fold_ignored();
        keyed
    }

    /// Splits the route's ignored paths into folder prefixes and files.
    fn fold_ignored(&mut self) {
        let (dirs, files): (Vec<String>, Vec<String>) = fold_ignored(&self.route.ignored)
            .into_iter()
            .partition(|p| p.ends_with('/'));
        self.ignored = dirs;
        self.ignored_files = files.into_iter().collect();
    }
}

pub struct Router {
    root: String,
    /// How many levels below the root the repo walk looks.
    depth: usize,
    config_file: String,
    routes: Vec<Keyed>,
    /// Folders the walk didn't enter, folded (see `Discovery::pruned`).
    pruned: HashSet<String>,
    /// Folders the walk went into, folded (see `Discovery::entered`).
    entered: HashSet<String>,
    /// A cap cut the last walk short: events outside the listed repos
    /// can't make the next walk find more, so only sweeps look again.
    capped: bool,
    /// Whether a path that just appeared is a folder (or a link to one).
    is_folder: fn(&Path) -> bool,
}

impl Router {
    pub fn new(root: PathBuf, depth: usize, config_file: PathBuf) -> Self {
        Self {
            root: key(&root),
            depth,
            config_file: key(&config_file),
            routes: Vec::new(),
            pruned: HashSet::new(),
            entered: HashSet::new(),
            capped: false,
            is_folder: folder_on_disk,
        }
    }

    pub fn set_repos(&mut self, routes: Vec<RepoRoute>) {
        self.routes = routes.into_iter().map(Keyed::new).collect();
    }

    pub fn set_pruned(&mut self, pruned: &[PathBuf]) {
        self.pruned = pruned.iter().map(|p| key(p)).collect();
    }

    pub fn set_entered(&mut self, entered: &[PathBuf]) {
        self.entered = entered.iter().map(|p| key(p)).collect();
    }

    pub fn set_capped(&mut self, capped: bool) {
        self.capped = capped;
    }

    pub fn set_ignored(&mut self, repo: &Path, ignored: Vec<String>) {
        if let Some(keyed) = self.routes.iter_mut().find(|r| r.route.path == repo) {
            keyed.route.ignored = ignored;
            keyed.fold_ignored();
        }
    }

    pub fn routes(&self) -> impl Iterator<Item = &RepoRoute> {
        self.routes.iter().map(|r| &r.route)
    }

    pub fn classify(&self, path: &Path, kind: &EventKind) -> Vec<(Option<PathBuf>, Class)> {
        let p = key(path);
        let mut out = Vec::new();
        // The config file may sit inside a repo, so keep classifying.
        if p == self.config_file {
            out.push((None, Class::Config));
        }
        let rel_root = under(&p, &self.root);

        // `<dir>/.git` appearing or going away adds or removes a repo. With
        // the list capped, only for a listed repo.
        if let Some(rel) = rel_root
            && structural(kind)
            && self.is_repo_marker(rel)
            && (!self.capped || self.repo_of(&p).is_some())
        {
            out.push((None, Class::RepoSet));
            return out;
        }

        if let Some(found) = self.git_meta(&p) {
            out.extend(found);
            return out;
        }

        let Some(rel) = rel_root.filter(|rel| !rel.is_empty()) else {
            return out;
        };
        let Some(route) = self.repo_of(&p) else {
            // Outside every repo only the folder tree the walk sees matters:
            // a folder appearing, going or renamed there may hold a repo.
            let class = if !self.capped && self.walked(rel) && self.folder_change(path, &p, kind) {
                Class::RepoSet
            } else {
                Class::Ignore
            };
            out.push((None, class));
            return out;
        };
        let inner = under(&p, &route.path).unwrap_or_default();
        if inner.is_empty() {
            // The repo folder itself. Modify is only attributes or
            // timestamps, such as our own PathMakeSystemFolder.
            let class = if structural(kind) {
                Class::RepoSet
            } else {
                Class::Ignore
            };
            out.push((None, class));
            return out;
        }
        let repo = Some(route.route.path.clone());
        // Whatever git thinks of it: it is often ignored, and a change to
        // a committed one may leave the status as it was. Our own writes
        // never go there.
        if is_repo_icon(inner) {
            out.push((repo.clone(), Class::RepoIcon));
        }
        // Our own folder-icon writes, and a linked worktree's `.git` file.
        let class = if inner.eq_ignore_ascii_case("desktop.ini")
            || inner.eq_ignore_ascii_case(".git")
            || is_ignored(route, inner)
        {
            Class::Ignore
        } else {
            Class::Worktree
        };
        out.push((repo, class));
        out
    }

    /// Whether a structural event at `path` (folded: `p`, outside every
    /// repo) may be a folder appearing or going. Windows reports every
    /// removal, and a creation whose path is already gone, without saying
    /// what it was, and renames don't say on any OS. So: a folder the walk
    /// went into going away (or being renamed away), or a path appearing
    /// (or renamed into place) that is a folder now.
    fn folder_change(&self, path: &Path, p: &str, kind: &EventKind) -> bool {
        use notify::event::RenameMode;
        let known = || self.entered.contains(p);
        let appeared = || (self.is_folder)(path);
        match kind {
            EventKind::Create(CreateKind::Folder) => true,
            EventKind::Create(CreateKind::File) | EventKind::Remove(RemoveKind::File) => false,
            EventKind::Create(_) | EventKind::Modify(ModifyKind::Name(RenameMode::To)) => {
                appeared()
            }
            EventKind::Remove(_) | EventKind::Modify(ModifyKind::Name(RenameMode::From)) => known(),
            // A rename of unknown direction (or both paths of one), or
            // anything at all.
            EventKind::Any | EventKind::Modify(ModifyKind::Name(_)) => known() || appeared(),
            _ => false,
        }
    }

    /// The repo `p` is in or is, by the longest repo path that holds it.
    fn repo_of(&self, p: &str) -> Option<&Keyed> {
        self.routes
            .iter()
            .filter(|r| under(p, &r.path).is_some())
            .max_by_key(|r| r.path.len())
    }

    /// Whether `rel` (below the root) is a folder's `.git` that the walk
    /// would look for: the folder is the root or a level the walk reaches,
    /// and not inside a repo (the repo itself is fine: its `.git` going
    /// away removes it).
    fn is_repo_marker(&self, rel: &str) -> bool {
        let dir = if rel.eq_ignore_ascii_case(".git") {
            ""
        } else {
            match rel.rsplit_once('/') {
                Some((dir, name)) if name.eq_ignore_ascii_case(".git") => dir,
                _ => return false,
            }
        };
        if dir.is_empty() {
            return true;
        }
        let full = format!("{}/{dir}", self.root.trim_end_matches('/'));
        let inside_repo = self
            .routes
            .iter()
            .any(|r| under(&full, &r.path).is_some_and(|inner| !inner.is_empty()));
        !inside_repo && self.walked(dir)
    }

    /// Whether the repo walk lists `rel` (below the root, not inside a
    /// repo): it is at most `depth` levels down, and every folder above it
    /// is one the walk enters. Its own name doesn't matter, since a folder
    /// holding `.git` is a repo whatever it is called.
    fn walked(&self, rel: &str) -> bool {
        if rel.split('/').count() > self.depth {
            return false;
        }
        let root = self.root.trim_end_matches('/');
        rel.match_indices('/').all(|(end, _)| {
            let parent = &rel[..end];
            let name = parent.rsplit('/').next().unwrap_or(parent);
            crate::git::walks_into(name)
                && (self.pruned.is_empty() || !self.pruned.contains(&format!("{root}/{parent}")))
        })
    }

    /// Whether an event at `path` moved a ref, which every worktree of the
    /// repo sees, and touched no worktree's own files.
    pub fn moves_only_refs(&self, path: &Path) -> bool {
        let p = key(path);
        self.routes
            .iter()
            .filter_map(|r| under(&p, &r.common_dir))
            .any(|rel| {
                rel.eq_ignore_ascii_case("packed-refs")
                    || ["refs/heads/", "refs/tags/", "refs/remotes/"]
                        .iter()
                        .any(|dir| starts_with_ci(rel, dir))
            })
    }

    /// Classifies a path inside some repo's git dir or common dir. Common-dir
    /// files (refs, config) belong to every repo sharing that dir; HEAD and
    /// index belong only to the repo whose git dir it is.
    fn git_meta(&self, p: &str) -> Option<Vec<(Option<PathBuf>, Class)>> {
        let dir = self
            .routes
            .iter()
            .flat_map(|r| [r.git_dir.as_str(), r.common_dir.as_str()])
            .filter(|dir| under(p, dir).is_some())
            .max_by_key(|dir| dir.len())?;
        let rel = under(p, dir)?;
        let class = git_class(rel);
        let per_worktree = is_per_worktree(rel) || !self.routes.iter().any(|r| r.common_dir == dir);
        let targets: Vec<PathBuf> = self
            .routes
            .iter()
            .filter(|r| {
                if per_worktree {
                    r.git_dir == dir
                } else {
                    r.common_dir == dir
                }
            })
            .map(|r| r.route.path.clone())
            .collect();
        if class == Class::Ignore || targets.is_empty() {
            return Some(vec![(targets.into_iter().next(), Class::Ignore)]);
        }
        Some(targets.into_iter().map(|t| (Some(t), class)).collect())
    }
}

/// A folder, or a link that may point at one, as found on disk now.
fn folder_on_disk(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|m| m.is_dir() || m.file_type().is_symlink())
}

fn structural(kind: &EventKind) -> bool {
    matches!(
        kind,
        EventKind::Any
            | EventKind::Create(_)
            | EventKind::Remove(_)
            | EventKind::Modify(ModifyKind::Name(_))
    )
}

/// The whitelist of git-dir files that change what `git status` reports.
fn git_class(rel: &str) -> Class {
    let ci = |name: &str| rel.eq_ignore_ascii_case(name);
    if ci("HEAD") || ci("index") || ci("config") || ci("packed-refs") || ci("refs/stash") {
        return Class::GitMeta;
    }
    if is_operation(rel) {
        return Class::GitMeta;
    }
    // Every lock ends in a rename to the real name, which is what counts.
    if ends_with_ci(rel, ".lock") {
        return Class::Ignore;
    }
    if starts_with_ci(rel, "refs/heads/") || starts_with_ci(rel, "refs/tags/") {
        Class::GitMeta
    } else if starts_with_ci(rel, "refs/remotes/") {
        Class::RemoteRefs
    } else {
        Class::Ignore
    }
}

/// `.gitstat/icon.svg` below a repo, or the `.gitstat` folder, which can
/// appear or go with the file inside (a checkout, a rename) and only
/// report itself. As exact as the file system: any case on Windows.
fn is_repo_icon(rel: &str) -> bool {
    let (dir, file) = (crate::repo_icon::DIR, crate::repo_icon::FILE);
    #[cfg(windows)]
    let same = |a: &str, b: &str| a.eq_ignore_ascii_case(b);
    #[cfg(not(windows))]
    let same = |a: &str, b: &str| a == b;
    match rel.split_once('/') {
        None => same(rel, dir),
        Some((d, f)) => same(d, dir) && same(f, file),
    }
}

fn is_per_worktree(rel: &str) -> bool {
    rel.eq_ignore_ascii_case("HEAD") || rel.eq_ignore_ascii_case("index") || is_operation(rel)
}

/// What git keeps in a worktree's git dir while a rebase, merge,
/// cherry-pick, revert or bisect is half done, and a rebase's step number.
/// Their coming and going is all `git::operation` reads.
fn is_operation(rel: &str) -> bool {
    [
        "MERGE_HEAD",
        "CHERRY_PICK_HEAD",
        "REVERT_HEAD",
        "BISECT_LOG",
        "rebase-merge",
        "rebase-apply",
        "rebase-merge/msgnum",
        "rebase-apply/next",
    ]
    .iter()
    .any(|name| rel.eq_ignore_ascii_case(name))
}

fn is_ignored(route: &Keyed, rel: &str) -> bool {
    if rel.is_empty() {
        return false;
    }
    if route.ignored_files.contains(rel) {
        return true;
    }
    // `target` itself (a directory timestamp) as well as `target/x`.
    let dir = format!("{rel}/");
    route.ignored.iter().any(|prefix| dir.starts_with(prefix))
}

fn starts_with_ci(s: &str, prefix: &str) -> bool {
    s.len() >= prefix.len()
        && s.is_char_boundary(prefix.len())
        && s[..prefix.len()].eq_ignore_ascii_case(prefix)
}

fn ends_with_ci(s: &str, suffix: &str) -> bool {
    s.len() >= suffix.len()
        && s.is_char_boundary(s.len() - suffix.len())
        && s[s.len() - suffix.len()..].eq_ignore_ascii_case(suffix)
}

/// A path folded for comparison: on Windows case-insensitive and with `/`
/// and `\` alike, since git reports `C:/dev` and notify keeps `D:\dev`.
fn key(path: &Path) -> String {
    let text = path.to_string_lossy();
    #[cfg(windows)]
    let text = text.replace('\\', "/").to_lowercase();
    #[cfg(not(windows))]
    let text = text.into_owned();
    let trimmed = text.trim_end_matches('/');
    if trimmed.is_empty() {
        text
    } else {
        trimmed.to_string()
    }
}

fn fold_ignored(ignored: &[String]) -> Vec<String> {
    ignored
        .iter()
        .map(|prefix| {
            #[cfg(windows)]
            let prefix = prefix.replace('\\', "/").to_lowercase();
            prefix.to_string()
        })
        .collect()
}

/// `p` relative to `dir`, both folded: `Some("")` for `dir` itself.
fn under<'a>(p: &'a str, dir: &str) -> Option<&'a str> {
    if p == dir {
        return Some("");
    }
    let rest = p.strip_prefix(dir)?;
    if dir.ends_with('/') {
        Some(rest)
    } else {
        rest.strip_prefix('/')
    }
}

/// The same path, compared the way the router compares them.
pub fn same_path(a: &Path, b: &Path) -> bool {
    key(a) == key(b)
}

/// `path` is `dir` or inside it, compared the way the router compares them.
pub fn is_within(path: &Path, dir: &Path) -> bool {
    under(&key(path), &key(dir)).is_some()
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Need {
    Local,
    Fetch,
}

/// How many more checks may start: ones that fetch wait on the network, so
/// they have places of their own and never hold up the local ones.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Room {
    pub local: usize,
    pub fetch: usize,
}

#[derive(Default)]
struct Slot {
    pending: Option<Need>,
    /// First event of the current burst, for `MAX_WAIT`.
    first: Option<Instant>,
    /// End of the trailing quiet window.
    quiet_until: Option<Instant>,
    /// The same after a git-dir event. It stands on its own, so a commit
    /// doesn't wait for the files being written beside it.
    meta_until: Option<Instant>,
    in_flight: Option<Need>,
    /// When the running check started.
    started: Option<Instant>,
    /// How long the last local check took.
    took: Option<Duration>,
    /// Something happened during the running check.
    rerun: Option<Rerun>,
    /// Something other than shared refs may have changed since the last
    /// check, or since the running one started.
    whole: bool,
    /// The running check is a whole one.
    running_whole: bool,
    last_end: Option<Instant>,
    /// Removed from the repo list while its check ran; dropped when it ends.
    orphan: bool,
    /// The running check belongs to an earlier root. Its result is dropped,
    /// so requests made meanwhile run after it rather than counting on it.
    stale: bool,
    /// The pending check follows straight on from the last one, without
    /// `MIN_GAP`: a sweep's fetch after its quick local look.
    straight: bool,
}

/// A check to run after the running one, and whether a git-dir event asked.
#[derive(Clone, Copy)]
struct Rerun {
    need: Need,
    meta: bool,
}

impl Slot {
    fn rerun(&mut self, need: Need, meta: bool) {
        let last = self.rerun.take();
        self.rerun = Some(Rerun {
            need: last.map_or(need, |r| r.need.max(need)),
            meta: meta || last.is_some_and(|r| r.meta),
        });
    }

    fn ready_at(&self) -> Option<Instant> {
        self.pending?;
        if self.in_flight.is_some() {
            return None;
        }
        let gap_end = self.last_end.filter(|_| !self.straight);
        let work = self
            .quiet_until
            .map(|at| gap_end.map_or(at, |end| at.max(end + MIN_GAP)));
        work.into_iter().chain(self.meta_ready_at()).min()
    }

    /// When a git-dir event's check may run.
    fn meta_ready_at(&self) -> Option<Instant> {
        let at = self.meta_until.filter(|_| self.in_flight.is_none())?;
        let gap = self.took.map_or(MIN_GAP, |took| {
            (took * META_GAP_FACTOR).clamp(MIN_META_GAP, MIN_GAP)
        });
        Some(self.last_end.map_or(at, |end| at.max(end + gap)))
    }
}

/// Keyed by path, never by index, so a changing repo list can't misroute.
#[derive(Default)]
pub struct Debouncer {
    slots: HashMap<PathBuf, Slot>,
    /// The repo list as of the last `retain`, for rescans.
    known: Vec<PathBuf>,
    last_rescan: Option<Instant>,
    /// How long after `last_rescan` the next one may run.
    rescan_gap: Duration,
    /// A rate-limited rescan waiting for its turn.
    rescan_at: Option<Instant>,
    /// A deferred rescan ran inside `due`; the scheduler rediscovers repos.
    rescanned: bool,
    /// Each repo's common dir, folded: repos sharing one share
    /// `refs/remotes`, and two fetches there race for the ref locks.
    groups: HashMap<PathBuf, String>,
    /// Each repo's place in the panel, top first (see [`Debouncer::due`]).
    order: HashMap<PathBuf, usize>,
}

impl Debouncer {
    /// The repos in the order the panel lists them.
    pub fn set_order(&mut self, order: &[PathBuf]) {
        self.order = order
            .iter()
            .enumerate()
            .map(|(i, p)| (p.clone(), i))
            .collect();
    }

    pub fn on_event(&mut self, repo: &Path, class: Class, now: Instant) {
        self.event(repo, class, true, now);
    }

    /// Like [`Debouncer::on_event`], for a ref the repo shares with its
    /// worktrees: on its own, it doesn't need the files looked at again.
    pub fn on_ref_event(&mut self, repo: &Path, class: Class, now: Instant) {
        self.event(repo, class, false, now);
    }

    fn event(&mut self, repo: &Path, class: Class, whole: bool, now: Instant) {
        let meta = match class {
            Class::GitMeta | Class::RemoteRefs => true,
            Class::Worktree => false,
            Class::Ignore | Class::RepoSet | Class::Config | Class::RepoIcon => return,
        };
        // Remote refs count even during our own fetch: a `git push` from a
        // terminal writes them too, and a Local recheck can't loop (it
        // never writes refs).
        let slot = self.slots.entry(repo.to_path_buf()).or_default();
        slot.whole |= whole;
        if slot.in_flight.is_some() {
            slot.rerun(Need::Local, meta);
            return;
        }
        slot.pending = slot.pending.max(Some(Need::Local));
        let latest = *slot.first.get_or_insert(now) + MAX_WAIT;
        let (until, quiet) = if meta {
            (&mut slot.meta_until, QUIET_META)
        } else {
            (&mut slot.quiet_until, QUIET_WORKTREE)
        };
        let at = until.map_or(now + quiet, |u| u.max(now + quiet));
        *until = Some(at.min(latest));
    }

    /// Sweep or manual refresh: due now, still after `MIN_GAP`. A running
    /// check of at least `need` already covers the request, unless it
    /// belongs to an earlier root.
    pub fn request(&mut self, repo: &Path, need: Need, now: Instant) {
        let slot = self.slots.entry(repo.to_path_buf()).or_default();
        if let Some(running) = slot.in_flight {
            if need > running || slot.stale {
                slot.whole = true;
                slot.rerun(need, false);
            }
            return;
        }
        slot.whole = true;
        slot.pending = slot.pending.max(Some(need));
        slot.first.get_or_insert(now);
        slot.quiet_until = Some(slot.quiet_until.map_or(now, |u| u.min(now)));
    }

    /// Like `request`, right after the check that just ended, with no
    /// `MIN_GAP`: what the scheduler asked for to follow it.
    pub fn request_next(&mut self, repo: &Path, need: Need, now: Instant) {
        self.request(repo, need, now);
        if let Some(slot) = self.slots.get_mut(repo)
            && slot.in_flight.is_none()
        {
            slot.straight = true;
        }
    }

    /// Like `request(repo, Local)`, for when events may have been lost: a
    /// running check may have read the status before them, so it reruns.
    pub fn recheck(&mut self, repo: &Path, now: Instant) {
        let slot = self.slots.entry(repo.to_path_buf()).or_default();
        if slot.in_flight.is_some() {
            slot.whole = true;
            slot.rerun(Need::Local, false);
        } else {
            self.request(repo, Need::Local, now);
        }
    }

    /// The watcher lost events: a Local check of every known repo, at most
    /// once per `RESCAN_MIN_GAP`, backing off to `RESCAN_MAX_GAP` while
    /// overflows keep coming. Returns false when it was deferred.
    pub fn rescan(&mut self, now: Instant) -> bool {
        let gap = self.rescan_gap.max(RESCAN_MIN_GAP);
        if let Some(last) = self.last_rescan
            && now < last + gap
        {
            self.rescan_at = Some(last + gap);
            return false;
        }
        // Another overflow soon after the last rescan means the churn goes
        // on; after a quiet spell, start again from the shortest gap.
        self.rescan_gap = match self.last_rescan {
            Some(last) if now < last + gap * 2 => (gap * 2).min(RESCAN_MAX_GAP),
            _ => RESCAN_MIN_GAP,
        };
        self.last_rescan = Some(now);
        self.rescan_at = None;
        for repo in self.known.clone() {
            self.recheck(&repo, now);
        }
        true
    }

    /// Whether a deferred rescan ran inside `due` since the last call.
    pub fn take_rescanned(&mut self) -> bool {
        std::mem::take(&mut self.rescanned)
    }

    /// Whether `repo`'s check, just handed out by [`Debouncer::due`], must
    /// look at its files: anything but a shared ref asked for it.
    pub fn whole(&self, repo: &Path) -> bool {
        self.slots.get(repo).is_none_or(|s| s.running_whole)
    }

    pub fn is_running(&self, repo: &Path) -> bool {
        self.slots.get(repo).is_some_and(|s| s.in_flight.is_some())
    }

    /// The common dir `repo` shares with its worktrees, folded; its own path
    /// before the routes are known.
    pub fn group(&self, repo: &Path) -> String {
        self.groups.get(repo).cloned().unwrap_or_else(|| key(repo))
    }

    /// Sets which repos share a common dir.
    pub fn set_groups(&mut self, routes: &[RepoRoute]) {
        self.groups = routes
            .iter()
            .map(|r| (r.path.clone(), key(&r.common_dir)))
            .collect();
    }

    /// Common dirs a fetch is running in.
    fn fetching_groups(&self) -> HashSet<&str> {
        self.slots
            .iter()
            .filter(|(_, slot)| slot.in_flight == Some(Need::Fetch))
            .filter_map(|(path, _)| self.groups.get(path).map(String::as_str))
            .collect()
    }

    /// A pending fetch waits while another fetch runs in its common dir.
    fn held(&self, path: &Path, slot: &Slot, fetching: &HashSet<&str>) -> bool {
        slot.pending == Some(Need::Fetch)
            && self
                .groups
                .get(path)
                .is_some_and(|g| fetching.contains(g.as_str()))
    }

    /// Checks that are due and there is room for, marked in flight. Never
    /// two fetches in one common dir at once.
    pub fn due(&mut self, now: Instant, mut room: Room) -> Vec<(PathBuf, Need)> {
        if self.rescan_at.is_some_and(|at| at <= now) {
            self.rescanned |= self.rescan(now);
        }
        let mut fetching: HashSet<String> = self
            .fetching_groups()
            .into_iter()
            .map(str::to_string)
            .collect();
        let mut ready: Vec<(Instant, &PathBuf, &Slot)> = self
            .slots
            .iter()
            .filter_map(|(path, slot)| {
                let at = slot.ready_at().filter(|at| *at <= now)?;
                Some((at, path, slot))
            })
            .collect();
        // Local checks first, as they need no network and show at once,
        // then from the top of the panel down.
        ready.sort_by_key(|&(at, path, slot)| {
            let rank = self.order.get(path).copied().unwrap_or(usize::MAX);
            (slot.pending, rank, at, path)
        });
        let mut picked: Vec<(PathBuf, Need)> = Vec::new();
        for (_, path, slot) in ready {
            let wants_fetch = slot.pending == Some(Need::Fetch);
            let fetch = wants_fetch
                && room.fetch > 0
                && self
                    .groups
                    .get(path)
                    .is_none_or(|group| fetching.insert(group.clone()));
            // A commit doesn't wait for the fetch its repo is queued for.
            let local = !wants_fetch || slot.meta_ready_at().is_some_and(|at| at <= now);
            if fetch {
                room.fetch -= 1;
                picked.push((path.clone(), Need::Fetch));
            } else if local && room.local > 0 {
                room.local -= 1;
                picked.push((path.clone(), Need::Local));
            }
        }
        for (path, need) in &picked {
            let Some(slot) = self.slots.get_mut(path) else {
                continue;
            };
            slot.in_flight = Some(*need);
            slot.started = Some(now);
            slot.running_whole = std::mem::take(&mut slot.whole);
            slot.meta_until = None;
            slot.straight = false;
            slot.first = None;
            // A fetch still to come keeps its place.
            if slot.pending == Some(*need) {
                slot.pending = None;
                slot.quiet_until = None;
            }
        }
        picked
    }

    pub fn finished(&mut self, repo: &Path, now: Instant) {
        let Some(slot) = self.slots.get_mut(repo) else {
            return;
        };
        let ran = slot.in_flight.take();
        if ran == Some(Need::Local) {
            slot.took = slot.started.map(|at| now.saturating_duration_since(at));
        }
        slot.stale = false;
        slot.last_end = Some(now);
        if slot.orphan {
            self.slots.remove(repo);
            return;
        }
        if let Some(rerun) = slot.rerun.take() {
            slot.pending = slot.pending.max(Some(rerun.need));
            slot.first = Some(now);
            if rerun.meta {
                slot.meta_until = Some(now + QUIET_META);
            } else {
                slot.quiet_until = Some(now + QUIET_META);
            }
        }
    }

    /// Drops repos that are gone. A running check keeps its slot until it
    /// finishes, so a repo can't get a second concurrent check if it returns.
    pub fn retain(&mut self, repos: &[PathBuf]) {
        self.known = repos.to_vec();
        self.slots.retain(|path, slot| {
            if repos.contains(path) {
                slot.orphan = false;
                true
            } else if slot.in_flight.is_some() {
                slot.orphan = true;
                slot.pending = None;
                slot.rerun = None;
                true
            } else {
                false
            }
        });
    }

    /// The root changed: forget everything but the checks still running,
    /// which keep their repo from starting a second one until they end.
    pub fn next_root(&mut self) {
        let slots = std::mem::take(&mut self.slots)
            .into_iter()
            .filter_map(|(path, slot)| {
                let running = Slot {
                    in_flight: Some(slot.in_flight?),
                    orphan: true,
                    stale: true,
                    ..Default::default()
                };
                Some((path, running))
            })
            .collect();
        *self = Debouncer {
            slots,
            order: std::mem::take(&mut self.order),
            ..Default::default()
        };
    }

    /// A held fetch, or a check there is no room for, has no deadline of its
    /// own: the end of the check it waits for wakes the scheduler.
    pub fn next_deadline(&self, room: Room) -> Option<Instant> {
        let fetching = self.fetching_groups();
        self.slots
            .iter()
            .filter_map(|(path, slot)| match slot.pending? {
                Need::Fetch if room.fetch > 0 && !self.held(path, slot, &fetching) => {
                    slot.ready_at()
                }
                Need::Fetch => slot.meta_ready_at().filter(|_| room.local > 0),
                Need::Local => slot.ready_at().filter(|_| room.local > 0),
            })
            .chain(self.rescan_at)
            .min()
    }
}

#[cfg(test)]
mod tests;
