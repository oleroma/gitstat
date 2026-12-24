//! Fetching repos and working out how each one compares to its upstream.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use crate::repo_config::{self, Guard};

/// Parallel `git fetch`es. Enough to hide network latency without
/// hammering a remote that hosts most of the repos. The timeline caps its
/// history loads at this too.
pub(crate) const MAX_PARALLEL: usize = 6;
/// How long a git call may run before it is killed and counts as failed,
/// so a stuck one (a network drive, a lock) never holds the checks up.
/// The tests' git calls get longer: a busy PC can starve them for that
/// long, and none of the tests is about the timeout.
#[cfg(not(test))]
pub(crate) const LOCAL_TIMEOUT: Duration = Duration::from_secs(30);
/// How long a fetch may say nothing before it counts as stuck: a big one
/// takes minutes, but reports its progress about once a second.
#[cfg(not(test))]
const FETCH_SILENCE: Duration = Duration::from_secs(60);
/// The longest a fetch may take at all.
const FETCH_TIMEOUT: Duration = Duration::from_secs(3600);
#[cfg(test)]
const FETCH_SILENCE: Duration = Duration::from_secs(300);
#[cfg(test)]
pub(crate) const LOCAL_TIMEOUT: Duration = Duration::from_secs(300);

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RepoStatus {
    pub name: String,
    pub path: PathBuf,
    pub ahead: u32,
    pub behind: u32,
    pub dirty: bool,
    pub has_upstream: bool,
    pub error: Option<String>,
    /// `error` came from `git fetch`, so the local state is still worth keeping.
    pub fetch_failed: bool,
    /// The fetch failed, whether or not the local state could be read (then
    /// `fetch_failed` is false). Drives the retry backoff, and lets a later
    /// local-only recheck keep the fetch error.
    pub fetch_errored: bool,
    /// A GitHub repo with no clone here, listed after the cloned ones: no
    /// local state, and `path` is `github::remote_path`.
    pub remote_only: bool,
    /// The newest commit on any branch, local or remote, Unix seconds.
    pub last_commit: i64,
    /// When HEAD last moved (commit, checkout, pull, rebase), from its
    /// reflog, Unix seconds; 0 when unknown.
    pub last_worked: i64,
    /// Branches (by name, local and remote merged) whose commits aren't all
    /// in the default branch, which itself is left out.
    pub unmerged: Vec<String>,
    /// A rebase, merge, cherry-pick, revert or bisect left half done, such
    /// as `rebasing 3/7`.
    pub operation: Option<String>,
    /// HEAD isn't on a branch: its short commit id.
    pub detached: Option<String>,
    /// The checked-out branch's name.
    pub branch: Option<String>,
    /// The default branch's own name (`main`), when known.
    pub trunk: Option<String>,
    /// Local branches other than the checked-out one with commits no
    /// remote has: ahead of their upstream, or never pushed. Name and count.
    pub unpushed_branches: Vec<(String, u32)>,
    /// Stash entries. Shown, but they don't make a repo unsynced.
    pub stashes: u32,
    /// Every local and remote-tracking branch's full refname and commit,
    /// so the app can tell what a fetch brought in.
    pub tips: Vec<(String, String)>,
}

impl RepoStatus {
    /// Checked out on something other than the default branch: another
    /// branch, or no branch at all.
    pub fn off_trunk(&self) -> bool {
        if self.remote_only {
            return false;
        }
        match (&self.branch, &self.trunk) {
            _ if self.detached.is_some() => true,
            (Some(branch), Some(trunk)) => branch != trunk,
            _ => false,
        }
    }

    /// The state the shared core puts in words.
    fn state(&self) -> gitstat_core::status::State<'_> {
        gitstat_core::status::State {
            ahead: self.ahead,
            behind: self.behind,
            dirty: self.dirty,
            has_upstream: self.has_upstream,
            error: self.error.as_deref(),
            operation: self.operation.as_deref(),
            detached: self.detached.as_deref(),
            unpushed: self
                .unpushed_branches
                .iter()
                .map(|(n, _)| n.as_str())
                .collect(),
            stashes: self.stashes,
        }
    }

    pub fn is_synced(&self) -> bool {
        self.state().is_synced()
    }

    /// Short text for the other branches' unpushed work, such as
    /// `wip unpushed` or `3 branches unpushed`; empty when there is none.
    pub fn unpushed_branches_text(&self) -> String {
        self.state().unpushed_text()
    }

    pub fn is_diverged(&self) -> bool {
        self.ahead > 0 && self.behind > 0
    }

    /// Short status text such as `⬆2 ⬇1 diverged dirty` or `✓ current`.
    pub fn label(&self) -> String {
        if self.remote_only {
            return "on GitHub only".to_string();
        }
        self.state().label()
    }
}

/// How deep `find_repos` looks by default, and the most it will.
pub const DEFAULT_DEPTH: usize = 3;
pub const MAX_DEPTH: usize = 8;
/// A walk stops after examining this many folders...
const MAX_DIRS: usize = 50_000;
/// ...or finding this many repos, and says so.
const MAX_REPOS: usize = 500;

/// Folders the walk never descends into: build output, package caches and
/// system folders, where repos don't live and churn is heavy. Compared
/// case-insensitively. A folder holding `.git` is still a repo whatever its
/// name, so a repo called `build` or `bin` isn't lost.
const SKIP_DIRS: [&str; 13] = [
    // `$RECYCLE.BIN` on older Windows; the comparison ignores case.
    "$recycle.bin",
    "system volume information",
    "node_modules",
    "target",
    "build",
    "dist",
    "out",
    ".venv",
    "venv",
    "__pycache__",
    "vendor",
    "bin",
    "obj",
];

/// The repos `find_repos` found, and why it stopped early if it did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Discovery {
    /// Sorted by name (see [`repo_name`]), case-insensitively.
    pub repos: Vec<PathBuf>,
    /// Set when a cap cut the walk short, so the list may be incomplete.
    pub capped: Option<String>,
    /// Folders above `depth` the walk didn't enter for a reason an event
    /// path doesn't show: links, and on Windows hidden, system and other
    /// reparse-point folders. The watcher ignores what happens inside them.
    pub pruned: Vec<PathBuf>,
    /// The folders below `root` the walk went into. Only removing or
    /// renaming one of these can take repos away, so the watcher ignores
    /// other removals (which Windows doesn't say are files or folders).
    pub entered: Vec<PathBuf>,
}

/// Every git repo in `root` or up to `depth` levels below it (1: direct
/// subfolders only), breadth-first. A repo is a folder holding `.git` (a
/// folder, or a file for a linked worktree); repos are not descended into,
/// so nested repos and submodules are not listed. If `root` is itself a repo
/// it is the only one.
///
/// Never descended into: names starting with `.` or in [`SKIP_DIRS`],
/// symlinks and junctions (no cycles), on Windows hidden or system folders
/// and other reparse points (OneDrive placeholders), and folders that can't
/// be read.
pub fn find_repos(root: &Path, depth: usize) -> Discovery {
    find_repos_capped(root, depth, MAX_DIRS, MAX_REPOS)
}

fn find_repos_capped(root: &Path, depth: usize, max_dirs: usize, max_repos: usize) -> Discovery {
    let depth = depth.clamp(1, MAX_DEPTH);
    let mut found: Vec<(PathBuf, bool)> = Vec::new();
    let mut capped = None;
    let mut pruned = Vec::new();
    let mut entered = Vec::new();
    if is_repo(root) {
        found.push((root.to_path_buf(), false));
    } else {
        let mut queue = VecDeque::from([(root.to_path_buf(), 1)]);
        let mut visited = 0;
        'walk: while let Some((dir, level)) = queue.pop_front() {
            // Unreadable (access denied, gone meanwhile): skipped silently.
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let Some(link) = folder_kind(&entry) else {
                    continue;
                };
                visited += 1;
                if visited > max_dirs {
                    capped = Some(format!(
                        "stopped looking after {max_dirs} folders; lower \"depth\" or \
                         point \"path\" at a smaller folder"
                    ));
                    break 'walk;
                }
                let path = entry.path();
                if is_repo(&path) {
                    if found.len() == max_repos {
                        capped = Some(format!("showing the first {max_repos} repos found"));
                        break 'walk;
                    }
                    found.push((path, link));
                } else if level < depth && walks_into(&entry.file_name().to_string_lossy()) {
                    if !link && plain_folder(&entry) {
                        entered.push(path.clone());
                        queue.push_back((path, level + 1));
                    } else {
                        pruned.push(path);
                    }
                }
            }
        }
    }
    let mut repos = drop_linked_duplicates(found);
    repos.sort_by_cached_key(|p| repo_name(root, p).to_lowercase());
    Discovery {
        repos,
        capped,
        pruned,
        entered,
    }
}

fn is_repo(dir: &Path) -> bool {
    dir.join(".git").exists()
}

/// `Some(is_link)` for a folder or a link that may point at one (a
/// dangling link too), `None` for anything else, a link to a file included.
fn folder_kind(entry: &std::fs::DirEntry) -> Option<bool> {
    let kind = entry.file_type().ok()?;
    // On Windows a junction is a symlink here too.
    if !kind.is_symlink() {
        return kind.is_dir().then_some(false);
    }
    #[cfg(windows)]
    {
        // From the directory listing: junctions and folder links are
        // symlink_dir. Following the link could block on an offline share.
        use std::os::windows::fs::FileTypeExt;
        (!kind.is_symlink_file()).then_some(true)
    }
    #[cfg(not(windows))]
    {
        match std::fs::metadata(entry.path()) {
            Ok(meta) if !meta.is_dir() => None,
            _ => Some(true),
        }
    }
}

/// A folder that isn't hidden, system or another kind of reparse point.
/// Always true off Windows, where hidden is the leading `.` [`walks_into`]
/// already checks.
fn plain_folder(entry: &std::fs::DirEntry) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_REPARSE_POINT, FILE_ATTRIBUTE_SYSTEM,
        };
        // From the directory listing itself: no extra file-system call.
        let skip = FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_SYSTEM | FILE_ATTRIBUTE_REPARSE_POINT;
        entry
            .metadata()
            .is_ok_and(|meta| meta.file_attributes() & skip == 0)
    }
    #[cfg(not(windows))]
    {
        let _ = entry;
        true
    }
}

/// Whether the walk goes into a (non-repo) folder with this name, by name
/// alone: what the watcher can tell from an event path.
pub fn walks_into(name: &str) -> bool {
    !name.starts_with('.') && !SKIP_DIRS.iter().any(|skip| name.eq_ignore_ascii_case(skip))
}

/// A link to a repo is listed (as at depth 1 before), unless the walk also
/// found the repo it points at, or another link to it.
fn drop_linked_duplicates(found: Vec<(PathBuf, bool)>) -> Vec<PathBuf> {
    if !found.iter().any(|(_, link)| *link) {
        return found.into_iter().map(|(path, _)| path).collect();
    }
    let real = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
    let mut seen: HashSet<PathBuf> = found
        .iter()
        .filter(|(_, link)| !link)
        .map(|(path, _)| real(path))
        .collect();
    found
        .into_iter()
        .filter(|(path, link)| !link || seen.insert(real(path)))
        .map(|(path, _)| path)
        .collect()
}

/// A repo's display name: its path below `root` with the platform's
/// separator (`dev\gitstat`), or the root's own name when it is the root.
pub fn repo_name(root: &Path, repo: &Path) -> String {
    // No folder to be relative to: the whole path (`Config::name_base`).
    if root.as_os_str().is_empty() {
        return repo.display().to_string();
    }
    match repo.strip_prefix(root) {
        Ok(rel) if rel.as_os_str().is_empty() => {
            let name = file_name(root);
            if name.is_empty() {
                root.display().to_string()
            } else {
                name
            }
        }
        Ok(rel) => rel
            .components()
            .map(|c| c.as_os_str().to_string_lossy())
            .collect::<Vec<_>>()
            .join(std::path::MAIN_SEPARATOR_STR),
        Err(_) => file_name(repo),
    }
}

/// Checks `repos` (found under `root`), fetching first when `fetch` is set.
pub fn check_all(root: &Path, repos: &[PathBuf], fetch: bool) -> Vec<RepoStatus> {
    let mut results: Vec<Option<RepoStatus>> = vec![None; repos.len()];
    let (tx, rx) = mpsc::channel();
    let mut next = 0;
    let mut running = 0;
    while next < repos.len() || running > 0 {
        while running < MAX_PARALLEL && next < repos.len() {
            let tx = tx.clone();
            let (index, base, repo) = (next, root.to_path_buf(), repos[next].clone());
            let spawned = thread::Builder::new().spawn(move || {
                // Always report back, even if the check panics, so the loop can't wait forever.
                let status = std::panic::catch_unwind(|| check_repo(&base, &repo, fetch))
                    .unwrap_or_else(|_| failed(&base, &repo, "internal error"));
                let _ = tx.send((index, status));
            });
            if let Err(e) = spawned {
                results[index] = Some(failed(root, &repos[index], &e.to_string()));
                next += 1;
                continue;
            }
            next += 1;
            running += 1;
        }
        let Ok((index, status)) = rx.recv() else {
            break;
        };
        results[index] = Some(status);
        running -= 1;
    }
    results.into_iter().flatten().collect()
}

/// A repo whose check couldn't run.
pub fn failed(root: &Path, repo: &Path, error: &str) -> RepoStatus {
    RepoStatus {
        name: repo_name(root, repo),
        path: repo.to_path_buf(),
        error: Some(error.to_string()),
        ..Default::default()
    }
}

/// Checks `repo`, which `find_repos` found under `root` (for its name).
pub fn check_repo(root: &Path, repo: &Path, fetch: bool) -> RepoStatus {
    check_repo_detailed(root, repo, fetch).0
}

/// Like [`check_repo`], but also returns the ignored directory prefixes
/// (`target/`, `node_modules/`) the watcher uses to drop worktree noise.
///
/// A failed fetch still gets a local check, so the result carries fresh
/// local state alongside the fetch error (`fetch_failed`).
pub fn check_repo_detailed(root: &Path, repo: &Path, fetch: bool) -> (RepoStatus, Vec<String>) {
    let mut status = RepoStatus {
        name: repo_name(root, repo),
        path: repo.to_path_buf(),
        ..Default::default()
    };
    // Read before any other git call here, and again on every check, since
    // a change to `.git/config` triggers one.
    let guard = repo_config::guard(repo);
    if let Guard::Blocked(_) | Guard::Unread(_) = guard {
        status.error = guard.warning();
        return (status, Vec::new());
    }
    // A risky repo is never fetched; its warning takes the fetch error's
    // place, so the local state still shows.
    let fetch_error = match guard {
        Guard::Risky(_) => guard.warning(),
        _ if fetch => fetch_repo(repo).err(),
        _ => None,
    };
    status.fetch_errored = fetch && guard == Guard::Safe && fetch_error.is_some();

    match local_status(repo, supports(STATUS_V2)) {
        Ok(local) => {
            status.dirty = local.dirty;
            status.has_upstream = local.has_upstream;
            status.ahead = local.ahead;
            status.behind = local.behind;
            status.detached = local.detached;
            status.branch = local.branch;
            let dirs = quick_git_dirs(repo);
            if let Some((git_dir, common_dir)) = &dirs {
                status.operation = operation(git_dir);
                status.stashes = stash_count(common_dir);
            }
            status.tips = ref_tips(repo);
            let has_remotes = status
                .tips
                .iter()
                .any(|(r, _)| r.starts_with("refs/remotes/"));
            let unpushed = if has_remotes {
                unpushed_cached(repo, &status.tips, status.branch.as_deref())
            } else {
                Some(Vec::new())
            };
            status.fetch_failed = fetch_error.is_some();
            // Not known to have nothing unpushed isn't synced.
            status.error = fetch_error.or_else(|| {
                unpushed
                    .is_none()
                    .then(|| "branches not readable".to_string())
            });
            status.unpushed_branches = unpushed.unwrap_or_default();
            // For sorting; the command-line build doesn't sort.
            #[cfg(any(windows, test))]
            {
                let facts = crate::repo_info::sort_facts(repo);
                status.last_commit = facts.last_commit;
                status.last_worked = facts.last_worked;
                status.unmerged = facts.unmerged;
                status.trunk = facts.trunk;
            }
            (status, local.ignored)
        }
        // The fetch error usually says more (it carries git's stderr).
        Err(error) => {
            status.error = Some(fetch_error.unwrap_or(error));
            (status, Vec::new())
        }
    }
}

/// The repo's git dir and common dir read straight from disk, without
/// running git: `.git` is the git dir, or a file naming it (a linked
/// worktree), whose `commondir` file names the shared one.
pub(crate) fn quick_git_dirs(repo: &Path) -> Option<(PathBuf, PathBuf)> {
    let dot_git = repo.join(".git");
    let git_dir = if dot_git.is_dir() {
        dot_git
    } else {
        let text = std::fs::read_to_string(&dot_git).ok()?;
        let target = text.lines().next()?.strip_prefix("gitdir:")?.trim();
        let target = Path::new(target);
        if target.is_absolute() {
            target.to_path_buf()
        } else {
            repo.join(target)
        }
    };
    let common_dir = match std::fs::read_to_string(git_dir.join("commondir")) {
        Ok(text) => {
            let c = Path::new(text.trim());
            if c.is_absolute() {
                c.to_path_buf()
            } else {
                git_dir.join(c)
            }
        }
        Err(_) => git_dir.clone(),
    };
    Some((git_dir, common_dir))
}

/// The operation git has left half done in `git_dir`, if any, from the
/// files it keeps while one runs.
pub(crate) fn operation(git_dir: &Path) -> Option<String> {
    let read_num =
        |path: PathBuf| -> Option<u32> { std::fs::read_to_string(path).ok()?.trim().parse().ok() };
    let progress = |what: &str, step: Option<u32>, total: Option<u32>| match (step, total) {
        (Some(step), Some(total)) if total > 0 => format!("{what} {}/{total}", step.min(total)),
        _ => what.to_string(),
    };
    let merge = git_dir.join("rebase-merge");
    if merge.is_dir() {
        return Some(progress(
            "rebasing",
            read_num(merge.join("msgnum")),
            read_num(merge.join("end")),
        ));
    }
    let apply = git_dir.join("rebase-apply");
    if apply.is_dir() {
        let what = if apply.join("applying").exists() {
            "applying patches"
        } else {
            "rebasing"
        };
        return Some(progress(
            what,
            read_num(apply.join("next")),
            read_num(apply.join("last")),
        ));
    }
    [
        ("MERGE_HEAD", "merging"),
        ("CHERRY_PICK_HEAD", "cherry-picking"),
        ("REVERT_HEAD", "reverting"),
        ("BISECT_LOG", "bisecting"),
    ]
    .into_iter()
    .find(|(file, _)| git_dir.join(file).is_file())
    .map(|(_, what)| what.to_string())
}

/// Entries in the stash, from its reflog: one line each.
fn stash_count(common_dir: &Path) -> u32 {
    std::fs::read(common_dir.join("logs").join("refs").join("stash"))
        .map(|bytes| {
            bytes
                .split(|&b| b == b'\n')
                .filter(|l| !l.is_empty())
                .count() as u32
        })
        .unwrap_or(0)
}

/// Every branch, local and remote-tracking, with its commit.
fn ref_tips(repo: &Path) -> Vec<(String, String)> {
    let Ok(out) = git(
        repo,
        &[
            "for-each-ref",
            "--format=%(refname)%1f%(objectname)",
            "refs/heads",
            "refs/remotes",
        ],
        LOCAL_TIMEOUT,
    ) else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| {
            let (r, oid) = l.split_once('\x1f')?;
            (!r.ends_with("/HEAD")).then(|| (r.to_string(), oid.to_string()))
        })
        .collect()
}

/// [`unpushed_branches`], read again only when a ref, the checked-out
/// branch or the repo's config (which names each branch's upstream) changed
/// since the last check: otherwise its answer can't change, and it can cost
/// a `rev-list` per branch. A read that failed isn't kept, and answers as
/// the last good one did, or `None` before the first.
fn unpushed_cached(
    repo: &Path,
    tips: &[(String, String)],
    branch: Option<&str>,
) -> Option<Vec<(String, u32)>> {
    /// What an answer was read from: the refs, the branch and the config.
    type From = (
        Vec<(String, String)>,
        Option<String>,
        Option<repo_config::Stamp>,
    );
    type Seen = (From, Vec<(String, u32)>);
    static CACHE: OnceLock<Mutex<HashMap<PathBuf, Seen>>> = OnceLock::new();
    let cache = CACHE.get_or_init(Default::default);
    let from = (
        tips.to_vec(),
        branch.map(str::to_string),
        repo_config::stamp(repo),
    );
    let last = cache.lock().ok().and_then(|c| c.get(repo).cloned());
    if let Some((seen, found)) = &last
        && *seen == from
    {
        return Some(found.clone());
    }
    let Some(found) = unpushed_branches(repo) else {
        return last.map(|(_, found)| found);
    };
    if let Ok(mut c) = cache.lock() {
        c.insert(repo.to_path_buf(), (from, found.clone()));
    }
    Some(found)
}

/// At most this many never-pushed branches get a `rev-list` each.
const MAX_LOCAL_ONLY_CHECKS: usize = 30;

/// Local branches other than HEAD's with commits that no remote has: ahead
/// of their upstream, or with no upstream and commits on no remote branch.
/// A branch whose upstream is gone (deleted after a merge) is left out, and
/// a repo with no remote branches at all isn't asked, as it already shows
/// as having no upstream. `None` when git couldn't say.
fn unpushed_branches(repo: &Path) -> Option<Vec<(String, u32)>> {
    let text = |args: &[&str]| -> Option<String> {
        let out = git(repo, args, LOCAL_TIMEOUT).ok()?;
        out.status
            .success()
            .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
    };
    let heads = text(&[
        "for-each-ref",
        // The full refname: `refname:short` gives `heads/x` when a tag is
        // also called x.
        "--format=%(HEAD)%1f%(refname)%1f%(upstream)%1f%(upstream:track)",
        "refs/heads",
    ])?;
    let mut found = Vec::new();
    let mut checks = 0;
    for line in heads.lines() {
        let Some(branch) = parse_head_line(line) else {
            continue;
        };
        match branch {
            HeadLine::Ahead(name, n) => found.push((name, n)),
            HeadLine::NoUpstream(name) if checks < MAX_LOCAL_ONLY_CHECKS => {
                checks += 1;
                let tip = format!("refs/heads/{name}");
                let count = text(&["rev-list", "--count", &tip, "--not", "--remotes", "--"])?
                    .trim()
                    .parse()
                    .ok()?;
                if count > 0 {
                    found.push((name, count));
                }
            }
            HeadLine::NoUpstream(_) => {}
        }
    }
    Some(found)
}

#[derive(Debug, PartialEq, Eq)]
enum HeadLine {
    Ahead(String, u32),
    NoUpstream(String),
}

/// One `for-each-ref` line of `%(HEAD)`, name, upstream and its track. The
/// checked-out branch, branches in step and gone upstreams give `None`.
fn parse_head_line(line: &str) -> Option<HeadLine> {
    let mut f = line.split('\x1f');
    let (head, name, upstream, track) = (f.next()?, f.next()?, f.next()?, f.next().unwrap_or(""));
    let name = name.strip_prefix("refs/heads/").unwrap_or(name);
    if head.trim() == "*" || name.is_empty() {
        return None;
    }
    if upstream.is_empty() {
        return Some(HeadLine::NoUpstream(name.to_string()));
    }
    let ahead = track
        .trim_matches(|c| c == '[' || c == ']')
        .split(',')
        .find_map(|part| part.trim().strip_prefix("ahead ")?.parse().ok())
        .unwrap_or(0);
    (ahead > 0).then(|| HeadLine::Ahead(name.to_string(), ahead))
}

/// A local-only recheck can't tell whether the network is back, so it keeps
/// the last fetch error until the next fetch replaces it. Callers apply this
/// only to local results, never to fetch results.
#[cfg(any(windows, test))]
pub fn keep_fetch_error(prev: &RepoStatus, mut local: RepoStatus) -> RepoStatus {
    if prev.fetch_errored && local.error.is_none() {
        local.error = prev.error.clone();
        local.fetch_failed = true;
        local.fetch_errored = true;
    }
    local
}

/// `--no-write-fetch-head` and `--no-auto-maintenance` arrived in 2.29.
const FETCH_QUIET_FLAGS: (u32, u32) = (2, 29);
/// `status --porcelain=v2` is 2.11, `--ignored=matching` is 2.16.
const STATUS_V2: (u32, u32) = (2, 16);
/// `rev-parse --path-format=absolute`.
#[cfg(any(windows, test))]
const PATH_FORMAT: (u32, u32) = (2, 31);
/// Beyond this many ignored directories, and as many ignored files, nothing
/// extra is filtered; the watcher just does a few more checks.
const MAX_IGNORED: usize = 2048;

fn fetch_repo(repo: &Path) -> Result<(), String> {
    // Without these, every fetch writes FETCH_HEAD and may start a background
    // gc in the user's repo, both of which the watcher would see.
    // No submodules: a fetch that recurses runs git inside each submodule,
    // under that submodule's own config, which the guard never reads.
    // Progress even with no terminal: it shows a long fetch isn't stuck.
    let mut args = vec![
        "fetch",
        "--progress",
        "--all",
        "--prune",
        "--no-recurse-submodules",
    ];
    if supports(FETCH_QUIET_FLAGS) {
        args.extend(["--no-write-fetch-head", "--no-auto-maintenance"]);
    }
    // No hooks: a fetch updates refs, which runs a `reference-transaction`
    // hook from the repo. A folder that doesn't exist holds none.
    let no_hooks = format!(
        "core.hooksPath={}",
        std::env::temp_dir().join("gitstat-no-hooks").display()
    );
    let args = [&["-c", no_hooks.as_str()][..], &args].concat();
    let limit = Limit {
        total: FETCH_TIMEOUT,
        silence: FETCH_SILENCE,
    };
    let out = git_within(repo, &args, limit)?;
    if out.status.success() {
        return Ok(());
    }
    Err(fetch_error(&String::from_utf8_lossy(&out.stderr)))
}

/// Why a fetch failed, from what it printed: its progress and the refs it
/// did update are left out.
fn fetch_error(stderr: &str) -> String {
    let lines: Vec<&str> = stderr
        .lines()
        .filter(|l| !l.contains('\r') && !l.starts_with("From ") && !l.contains(" -> "))
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    match lines.last() {
        // The last line in the label, the few before it for the tooltip.
        Some(last) => {
            let mut text = format!("fetch failed ({last})");
            for line in &lines[lines.len().saturating_sub(4)..lines.len() - 1] {
                text.push('\n');
                text.push_str(line);
            }
            text
        }
        None => "fetch failed".to_string(),
    }
}

fn local_status(repo: &Path, v2: bool) -> Result<Parsed, String> {
    if v2 {
        // `dirty` compares each submodule's HEAD only: a full check would
        // run `git status` inside it, under its own config (fsmonitor,
        // filters), which the guard never reads.
        let base = [
            "status",
            "--porcelain=v2",
            "-z",
            "--branch",
            "--ignore-submodules=dirty",
        ];
        let out = git(
            repo,
            &[&base[..], &["--ignored=matching"]].concat(),
            LOCAL_TIMEOUT,
        )?;
        let out = if out.status.success() {
            out
        } else {
            // `status.showUntrackedFiles=no` rejects `--ignored=matching`.
            // The ignored dirs only spare the watcher some checks.
            git(repo, &base, LOCAL_TIMEOUT)?
        };
        if !out.status.success() {
            return Err("not readable".to_string());
        }
        return Ok(parse_status_v2(&out.stdout));
    }

    let mut parsed = Parsed::default();
    let out = git(
        repo,
        &["status", "--porcelain", "--ignore-submodules=dirty"],
        LOCAL_TIMEOUT,
    )?;
    if !out.status.success() {
        return Err("not readable".to_string());
    }
    parsed.dirty = !out.stdout.trim_ascii().is_empty();
    let out = git(
        repo,
        &["rev-list", "--left-right", "--count", "HEAD...@{upstream}"],
        LOCAL_TIMEOUT,
    )?;
    if out.status.success() {
        let text = String::from_utf8_lossy(&out.stdout);
        let mut counts = text.split_whitespace().map(|n| n.parse().unwrap_or(0));
        parsed.has_upstream = true;
        parsed.ahead = counts.next().unwrap_or(0);
        parsed.behind = counts.next().unwrap_or(0);
    }
    Ok(parsed)
}

/// What one `git status --porcelain=v2 -z --branch --ignored=matching` says.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Parsed {
    pub dirty: bool,
    pub ahead: u32,
    pub behind: u32,
    /// `# branch.ab` is present only when the upstream exists, so a gone
    /// upstream counts as none, as `rev-list ...@{upstream}` failing did.
    pub has_upstream: bool,
    /// HEAD's short commit id when it isn't on a branch.
    pub detached: Option<String>,
    /// The checked-out branch.
    pub branch: Option<String>,
    /// Ignored directories, relative to the repo, with their trailing `/`,
    /// and ignored files outside them, such as `debug.log`.
    pub ignored: Vec<String>,
}

pub(crate) fn parse_status_v2(out: &[u8]) -> Parsed {
    let mut parsed = Parsed::default();
    let (mut dirs, mut files) = (0, 0);
    let (mut detached, mut oid_seen) = (false, String::new());
    let mut fields = out.split(|&b| b == 0);
    while let Some(field) = fields.next() {
        match field.first() {
            None => {}
            Some(b'#') => {
                if let Some(oid) = field.strip_prefix(b"# branch.oid ") {
                    oid_seen = String::from_utf8_lossy(oid).chars().take(7).collect();
                } else if field == b"# branch.head (detached)" {
                    detached = true;
                } else if let Some(head) = field.strip_prefix(b"# branch.head ") {
                    parsed.branch = Some(String::from_utf8_lossy(head).into_owned());
                } else if let Some(ab) = field.strip_prefix(b"# branch.ab ") {
                    let ab = String::from_utf8_lossy(ab);
                    let mut counts = ab.split_whitespace();
                    let mut count = |sign: char| {
                        counts
                            .next()
                            .and_then(|c| c.strip_prefix(sign))
                            .and_then(|c| c.parse().ok())
                            .unwrap_or(0)
                    };
                    parsed.ahead = count('+');
                    parsed.behind = count('-');
                    parsed.has_upstream = true;
                }
            }
            Some(b'!') => {
                if let Some(path) = field.strip_prefix(b"! ") {
                    let count = if path.ends_with(b"/") {
                        &mut dirs
                    } else {
                        &mut files
                    };
                    if *count < MAX_IGNORED {
                        *count += 1;
                        parsed
                            .ignored
                            .push(String::from_utf8_lossy(path).into_owned());
                    }
                }
            }
            Some(_) => {
                parsed.dirty = true;
                // A rename or copy carries its original path as the next
                // field, which could otherwise look like a `#` or `!` record.
                if field.starts_with(b"2 ") {
                    fields.next();
                }
            }
        }
    }
    if detached && !oid_seen.is_empty() {
        parsed.detached = Some(oid_seen);
    }
    parsed
}

/// The repo's git dir and common dir, both absolute. They differ for a
/// linked worktree, whose refs and config live in the main repo's git dir.
#[cfg(any(windows, test))]
pub fn git_dirs(repo: &Path) -> Option<(PathBuf, PathBuf)> {
    let modern = supports(PATH_FORMAT);
    let args: &[&str] = if modern {
        &[
            "rev-parse",
            "--path-format=absolute",
            "--absolute-git-dir",
            "--git-common-dir",
        ]
    } else {
        &["rev-parse", "--absolute-git-dir", "--git-common-dir"]
    };
    let out = git(repo, args, LOCAL_TIMEOUT).ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let mut lines = text.lines();
    let git_dir = git_path(repo, lines.next()?)?;
    let common_dir = git_path(repo, lines.next()?)?;
    Some((git_dir, common_dir))
}

/// Makes sure `pattern` is in the repo's `info/exclude`, so a file gitstat
/// writes into the worktree (desktop.ini) never shows up as untracked.
/// Returns whether it added the lines.
#[cfg(any(windows, test))]
pub fn ensure_excluded(repo: &Path, pattern: &str) -> Result<bool, String> {
    use std::io::Write;

    if pattern.trim().is_empty() || pattern.contains(['\n', '\r']) {
        return Err(format!("bad exclude pattern {pattern:?}"));
    }
    // `--git-path` follows `.git` files and linked worktrees to the right file.
    let out = git(
        repo,
        &["rev-parse", "--git-path", "info/exclude"],
        LOCAL_TIMEOUT,
    )?;
    if !out.status.success() {
        return Err("not a git repo".to_string());
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let file = text
        .lines()
        .next()
        .and_then(|l| git_path(repo, l))
        .ok_or("no info/exclude path")?;

    let existing = match std::fs::read(&file) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(e) => return Err(format!("{}: {e}", file.display())),
    };
    let present = String::from_utf8_lossy(&existing)
        .lines()
        .any(|l| l.trim_end() == pattern);
    if present {
        return Ok(false);
    }

    // The comment has to be its own line: git has no trailing comments, so
    // `/desktop.ini # gitstat` would be a pattern that matches nothing.
    let mut add = String::new();
    if !existing.is_empty() && !existing.ends_with(b"\n") {
        add.push('\n');
    }
    add.push_str("# gitstat folder icon\n");
    add.push_str(pattern);
    add.push('\n');

    let fail = |e: std::io::Error| format!("{}: {e}", file.display());
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir).map_err(fail)?;
    }
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&file)
        .and_then(|mut f| f.write_all(add.as_bytes()))
        .map_err(fail)?;
    Ok(true)
}

/// Whether git tracks `rel` (relative to the repo), case-insensitively.
/// None when git couldn't say (a timeout, dubious ownership, a corrupt
/// index): a caller that writes treats that as tracked, one that would
/// forget its own changes treats it as "try again later".
#[cfg(any(windows, test))]
pub fn is_tracked(repo: &Path, rel: &Path) -> Option<bool> {
    let rel = rel.to_string_lossy().replace('\\', "/");
    let spec = format!(":(literal,icase){rel}");
    match git(
        repo,
        &["ls-files", "--error-unmatch", "--", &spec],
        LOCAL_TIMEOUT,
    ) {
        Ok(out) => match out.status.code() {
            Some(0) => Some(true),
            Some(1) => Some(false),
            _ => None,
        },
        Err(_) => None,
    }
}

/// A path git printed, made absolute against `repo` and given native
/// separators so it compares cleanly with paths from the watcher.
#[cfg(any(windows, test))]
fn git_path(repo: &Path, line: &str) -> Option<PathBuf> {
    if line.is_empty() {
        return None;
    }
    #[cfg(windows)]
    let line = line.replace('/', "\\");
    // Older git prints the common dir and `--git-path` relative to the repo.
    Some(repo.join(line))
}

/// Whether the installed git is at least `min`. An unknown version counts
/// as old, since the old commands work everywhere.
fn supports(min: (u32, u32)) -> bool {
    git_version().is_some_and(|v| v >= min)
}

/// Cached once known; a failure (git not on PATH yet) is retried next time.
fn git_version() -> Option<(u32, u32)> {
    static VERSION: OnceLock<(u32, u32)> = OnceLock::new();
    if let Some(v) = VERSION.get() {
        return Some(*v);
    }
    let out = run_git(None, &["--version"], &[], Limit::total(LOCAL_TIMEOUT)).ok()?;
    if !out.status.success() {
        return None;
    }
    let v = parse_version(&String::from_utf8_lossy(&out.stdout))?;
    Some(*VERSION.get_or_init(|| v))
}

/// `git version 2.45.1.windows.1` -> `(2, 45)`.
fn parse_version(text: &str) -> Option<(u32, u32)> {
    let version = text.split_whitespace().nth(2)?;
    let mut parts = version.split('.').map(|p| p.parse::<u32>().ok());
    Some((parts.next()??, parts.next()??))
}

/// Runs git in `repo`; see [`run_git`]. Checks the repo's config first:
/// see [`repo_config::guard`].
pub(crate) fn git(repo: &Path, args: &[&str], timeout: Duration) -> Result<Output, String> {
    git_within(repo, args, Limit::total(timeout))
}

fn git_within(repo: &Path, args: &[&str], limit: Limit) -> Result<Output, String> {
    let guard = repo_config::guard(repo);
    match guard {
        Guard::Safe => run_git(Some(repo), args, &[], limit),
        Guard::Risky(_) => {
            let args = [&repo_config::SAFE_ARGS[..], args].concat();
            run_git(Some(repo), &args, &repo_config::OFFLINE_ENV, limit)
        }
        Guard::Blocked(_) | Guard::Unread(_) => Err(guard.warning().unwrap_or_default()),
    }
}

/// Runs git in `repo` without checking its config, for reading the config.
pub(crate) fn git_unguarded(repo: &Path, args: &[&str]) -> Result<Output, String> {
    run_git(Some(repo), args, &[], Limit::total(LOCAL_TIMEOUT))
}

/// The sections of the config the installed git reads, lowercased, from its
/// own list of settings. `None` when it can't list them (before 2.18).
pub(crate) fn config_sections() -> Option<HashSet<String>> {
    let out = run_git(
        None,
        &["help", "--config"],
        &[],
        Limit::total(LOCAL_TIMEOUT),
    )
    .ok()?;
    let sections: HashSet<String> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|line| Some(line.trim().split_once('.')?.0.to_ascii_lowercase()))
        .collect();
    (out.status.success() && sections.contains("core")).then_some(sections)
}

/// `config --show-scope` arrived in 2.26.
pub(crate) fn supports_show_scope() -> bool {
    supports((2, 26))
}

/// Runs git (in `repo` when given) with no console window, no credential
/// prompts and no optional locks, killing it if it runs past `limit`.
///
/// `GIT_OPTIONAL_LOCKS=0` stops `status` and `diff` from refreshing
/// `.git/index`: that write would wake the watcher and loop forever, and it
/// could collide with the user's own `index.lock`.
fn run_git(
    repo: Option<&Path>,
    args: &[&str],
    env: &[(&str, &str)],
    limit: Limit,
) -> Result<Output, String> {
    let mut command = Command::new("git");
    if let Some(repo) = repo {
        command.arg("-C").arg(repo);
    }
    // gitstat's log and show never want a signature checked, which would
    // run the repo's `gpg.program`.
    command
        .args(["-c", "log.showSignature=false"])
        .args(args)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GCM_INTERACTIVE", "never")
        .envs(env.iter().copied());
    run_within(command, limit)
}

/// How long a program may run before it counts as stuck and is killed.
#[derive(Clone, Copy)]
struct Limit {
    total: Duration,
    /// And how long it may print nothing.
    silence: Duration,
}

impl Limit {
    fn total(total: Duration) -> Self {
        Limit {
            total,
            silence: total,
        }
    }
}

/// Runs `command` with no console window and no stdin, killing it and
/// everything it started if it runs past `timeout`. Also runs `gh`.
pub(crate) fn run_quiet(command: Command, timeout: Duration) -> Result<Output, String> {
    run_within(command, Limit::total(timeout))
}

fn run_within(mut command: Command, limit: Limit) -> Result<Output, String> {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }

    let program = command.get_program().to_string_lossy().into_owned();
    let mut child = command.spawn().map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => format!("{program} not found on PATH"),
        _ => e.to_string(),
    })?;
    #[cfg(windows)]
    let job = job::Job::assign(&child);

    // Drain the pipes on helper threads so a chatty git can't block on a full pipe.
    let start = Instant::now();
    let heard = Arc::new(Mutex::new(start));
    let stdout = spawn_reader(child.stdout.take(), heard.clone());
    let stderr = spawn_reader(child.stderr.take(), heard.clone());
    let stuck = || {
        let heard = heard.lock().map_or(start, |t| *t);
        start.elapsed() >= limit.total || heard.elapsed() >= limit.silence
    };
    // Most git calls take a few milliseconds, so poll fast at first and back
    // off to 50 ms: a fixed 50 ms sleep made every call take at least that.
    let mut pause = Duration::from_millis(1);
    let exit = loop {
        match child.try_wait() {
            Ok(Some(exit)) => break exit,
            Ok(None) if stuck() => {
                // The whole tree: Git for Windows' `cmd\git.exe` is a
                // launcher, and `fetch --all` starts a fetch per remote.
                #[cfg(windows)]
                if let Some(job) = &job {
                    job.terminate();
                }
                let _ = child.kill();
                let _ = child.wait();
                return Err("timed out".to_string());
            }
            Ok(None) => {
                thread::sleep(pause);
                pause = (pause * 2).min(Duration::from_millis(50));
            }
            Err(e) => return Err(e.to_string()),
        }
    };
    // Something git started (an ssh master, a credential helper) can keep the
    // pipes open after git exits, so don't wait on them for long.
    let collect =
        |rx: mpsc::Receiver<Vec<u8>>| rx.recv_timeout(Duration::from_secs(1)).unwrap_or_default();
    Ok(Output {
        status: exit,
        stdout: collect(stdout),
        stderr: collect(stderr),
    })
}

/// A job object holding one git child and everything it starts, so a
/// timeout can end them all. No kill-on-close: what git leaves running on
/// purpose (an fsmonitor daemon, a credential cache) outlives a normal exit.
#[cfg(windows)]
mod job {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, TerminateJobObject,
    };

    pub struct Job(HANDLE);

    impl Job {
        /// `None` if the job can't be made or joined; a timeout then kills
        /// only the child. The launcher starts the real git only once it
        /// has loaded, well after this runs.
        pub fn assign(child: &std::process::Child) -> Option<Job> {
            let handle = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
            if handle.is_null() {
                return None;
            }
            let job = Job(handle);
            let process = child.as_raw_handle() as HANDLE;
            (unsafe { AssignProcessToJobObject(job.0, process) } != 0).then_some(job)
        }

        pub fn terminate(&self) {
            unsafe { TerminateJobObject(self.0, 1) };
        }
    }

    impl Drop for Job {
        fn drop(&mut self) {
            unsafe { CloseHandle(self.0) };
        }
    }
}

/// Reads all of `pipe` on a thread of its own, noting in `heard` each time
/// something came.
fn spawn_reader(
    pipe: Option<impl std::io::Read + Send + 'static>,
    heard: Arc<Mutex<Instant>>,
) -> mpsc::Receiver<Vec<u8>> {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let mut all = Vec::new();
        let mut chunk = [0; 8192];
        if let Some(mut pipe) = pipe {
            loop {
                match pipe.read(&mut chunk) {
                    Ok(0) => break,
                    Ok(n) => all.extend_from_slice(&chunk[..n]),
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(_) => break,
                }
                if let Ok(mut heard) = heard.lock() {
                    *heard = Instant::now();
                }
            }
        }
        let _ = tx.send(all);
    });
    rx
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests;
