//! Fetching repos and working out how each one compares to its upstream.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::{OnceLock, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use crate::repo_config::{self, Guard};

/// Parallel `git fetch`es. Enough to hide network latency without
/// hammering a remote that hosts most of the repos. The timeline caps its
/// history loads at this too.
pub(crate) const MAX_PARALLEL: usize = 6;
const FETCH_TIMEOUT: Duration = Duration::from_secs(60);
pub(crate) const LOCAL_TIMEOUT: Duration = Duration::from_secs(30);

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

    pub fn is_synced(&self) -> bool {
        self.error.is_none()
            && self.has_upstream
            && !self.dirty
            && self.ahead == 0
            && self.behind == 0
            && self.operation.is_none()
            && self.unpushed_branches.is_empty()
    }

    /// Short text for the other branches' unpushed work, such as
    /// `wip unpushed` or `3 branches unpushed`; empty when there is none.
    pub fn unpushed_branches_text(&self) -> String {
        match self.unpushed_branches.as_slice() {
            [] => String::new(),
            [(name, _)] => format!("{name} unpushed"),
            more => format!("{} branches unpushed", more.len()),
        }
    }

    pub fn is_diverged(&self) -> bool {
        self.ahead > 0 && self.behind > 0
    }

    /// Short status text such as `⬆2 ⬇1 diverged dirty` or `✓ current`.
    pub fn label(&self) -> String {
        if self.remote_only {
            return "on GitHub only".to_string();
        }
        if let Some(error) = &self.error {
            let first = error.lines().next().unwrap_or_default();
            if error.starts_with(repo_config::WARNING) {
                return format!("⚠ {first}");
            }
            return format!("error: {first}");
        }
        let mut parts = Vec::new();
        if let Some(op) = &self.operation {
            parts.push(op.clone());
        } else if let Some(oid) = &self.detached {
            parts.push(format!("detached at {oid}"));
        } else if !self.has_upstream {
            parts.push("no upstream".to_string());
        }
        if self.ahead > 0 {
            parts.push(format!("⬆{}", self.ahead));
        }
        if self.behind > 0 {
            parts.push(format!("⬇{}", self.behind));
        }
        if self.is_diverged() {
            parts.push("diverged".to_string());
        }
        if self.dirty {
            parts.push("dirty".to_string());
        }
        if !self.unpushed_branches.is_empty() {
            parts.push(self.unpushed_branches_text());
        }
        let stashed = (self.stashes > 0).then(|| format!("{} stashed", self.stashes));
        if parts.is_empty() {
            if let Some(stashed) = stashed {
                return format!("✓ current, {stashed}");
            }
            "✓ current".to_string()
        } else {
            parts.extend(stashed);
            parts.join(" ")
        }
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
    if let Guard::Blocked(_) = guard {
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
            if has_remotes {
                status.unpushed_branches =
                    unpushed_cached(repo, &status.tips, status.branch.as_deref());
            }
            status.fetch_failed = fetch_error.is_some();
            status.error = fetch_error;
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

/// [`unpushed_branches`], read again only when a ref or the checked-out
/// branch moved since the last check: otherwise its answer can't change,
/// and it can cost a `rev-list` per branch.
fn unpushed_cached(
    repo: &Path,
    tips: &[(String, String)],
    branch: Option<&str>,
) -> Vec<(String, u32)> {
    type Seen = (Vec<(String, String)>, Option<String>, Vec<(String, u32)>);
    static CACHE: OnceLock<std::sync::Mutex<HashMap<PathBuf, Seen>>> = OnceLock::new();
    let cache = CACHE.get_or_init(Default::default);
    if let Ok(c) = cache.lock()
        && let Some((t, b, found)) = c.get(repo)
        && t == tips
        && b.as_deref() == branch
    {
        return found.clone();
    }
    let found = unpushed_branches(repo);
    if let Ok(mut c) = cache.lock() {
        c.insert(
            repo.to_path_buf(),
            (tips.to_vec(), branch.map(str::to_string), found.clone()),
        );
    }
    found
}

/// At most this many never-pushed branches get a `rev-list` each.
const MAX_LOCAL_ONLY_CHECKS: usize = 30;

/// Local branches other than HEAD's with commits that no remote has: ahead
/// of their upstream, or with no upstream and commits on no remote branch.
/// A branch whose upstream is gone (deleted after a merge) is left out, and
/// a repo with no remote branches at all isn't asked, as it already shows
/// as having no upstream.
fn unpushed_branches(repo: &Path) -> Vec<(String, u32)> {
    let text = |args: &[&str]| -> Option<String> {
        let out = git(repo, args, LOCAL_TIMEOUT).ok()?;
        out.status
            .success()
            .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
    };
    let Some(heads) = text(&[
        "for-each-ref",
        // The full refname: `refname:short` gives `heads/x` when a tag is
        // also called x.
        "--format=%(HEAD)%1f%(refname)%1f%(upstream)%1f%(upstream:track)",
        "refs/heads",
    ]) else {
        return Vec::new();
    };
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
                let count = text(&["rev-list", "--count", &tip, "--not", "--remotes", "--"])
                    .and_then(|t| t.trim().parse().ok())
                    .unwrap_or(0);
                if count > 0 {
                    found.push((name, count));
                }
            }
            HeadLine::NoUpstream(_) => {}
        }
    }
    found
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
    let mut args = vec![
        "fetch",
        "--quiet",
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
    let out = git(repo, &args, FETCH_TIMEOUT)?;
    if out.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&out.stderr);
    let lines: Vec<&str> = stderr
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    Err(match lines.last() {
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
    })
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
    let out = run_git(None, &["--version"], LOCAL_TIMEOUT).ok()?;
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
    let guard = repo_config::guard(repo);
    match guard {
        Guard::Safe => run_git(Some(repo), args, timeout),
        Guard::Risky(_) => {
            let args = [&repo_config::SAFE_ARGS[..], args].concat();
            run_git(Some(repo), &args, timeout)
        }
        Guard::Blocked(_) => Err(guard.warning().unwrap_or_default()),
    }
}

/// Runs git in `repo` without checking its config, for reading the config.
pub(crate) fn git_unguarded(repo: &Path, args: &[&str]) -> Result<Output, String> {
    run_git(Some(repo), args, LOCAL_TIMEOUT)
}

/// `config --show-scope` arrived in 2.26.
pub(crate) fn supports_show_scope() -> bool {
    supports((2, 26))
}

/// Runs git (in `repo` when given) with no console window, no credential
/// prompts and no optional locks, killing it if it runs past `timeout`.
///
/// `GIT_OPTIONAL_LOCKS=0` stops `status` and `diff` from refreshing
/// `.git/index`: that write would wake the watcher and loop forever, and it
/// could collide with the user's own `index.lock`.
fn run_git(repo: Option<&Path>, args: &[&str], timeout: Duration) -> Result<Output, String> {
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
        .env("GCM_INTERACTIVE", "never");
    run_quiet(command, timeout)
}

/// Runs `command` with no console window and no stdin, killing it and
/// everything it started if it runs past `timeout`. Also runs `gh`.
pub(crate) fn run_quiet(mut command: Command, timeout: Duration) -> Result<Output, String> {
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
    let stdout = spawn_reader(child.stdout.take());
    let stderr = spawn_reader(child.stderr.take());

    let deadline = Instant::now() + timeout;
    // Most git calls take a few milliseconds, so poll fast at first and back
    // off to 50 ms: a fixed 50 ms sleep made every call take at least that.
    let mut pause = Duration::from_millis(1);
    let exit = loop {
        match child.try_wait() {
            Ok(Some(exit)) => break exit,
            Ok(None) if Instant::now() >= deadline => {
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

fn spawn_reader(pipe: Option<impl std::io::Read + Send + 'static>) -> mpsc::Receiver<Vec<u8>> {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut pipe) = pipe {
            let _ = pipe.read_to_end(&mut buf);
        }
        let _ = tx.send(buf);
    });
    rx
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The shared spec's status cases (`spec/status/labels.json`), whose text and sync the
    /// phone's `LocalStatus` must give word for word. `GITSTAT_BLESS=1` writes each `expect`.
    #[test]
    fn labels_the_shared_spec_cases() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("spec/status/labels.json");
        let mut cases: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        let bless = std::env::var_os("GITSTAT_BLESS").is_some();
        for case in cases.as_array_mut().unwrap() {
            let s = &case["status"];
            let n = |k: &str| s[k].as_u64().unwrap() as u32;
            let text = |k: &str| s[k].as_str().map(str::to_string);
            let status = RepoStatus {
                ahead: n("ahead"),
                behind: n("behind"),
                dirty: s["dirty"].as_bool().unwrap(),
                has_upstream: s["has_upstream"].as_bool().unwrap(),
                error: text("error"),
                fetch_failed: s["fetch_failed"].as_bool().unwrap(),
                operation: text("operation"),
                detached: text("detached"),
                unpushed_branches: s["unpushed"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|u| (u[0].as_str().unwrap().to_string(), u[1].as_u64().unwrap() as u32))
                    .collect(),
                stashes: n("stashes"),
                ..RepoStatus::default()
            };
            let got = serde_json::json!({ "label": status.label(), "synced": status.is_synced() });
            if bless {
                case["expect"] = got;
            } else {
                assert_eq!(case["expect"], got, "{}", case["about"]);
            }
        }
        if bless {
            std::fs::write(&path, serde_json::to_string_pretty(&cases).unwrap() + "\n").unwrap();
        }
    }

    #[test]
    fn off_trunk_is_another_branch_or_none() {
        let on = |branch: Option<&str>, trunk: Option<&str>, detached: bool| RepoStatus {
            branch: branch.map(String::from),
            trunk: trunk.map(String::from),
            detached: detached.then(|| "abc1234".to_string()),
            ..Default::default()
        };
        assert!(!on(Some("main"), Some("main"), false).off_trunk());
        assert!(on(Some("wip"), Some("main"), false).off_trunk());
        assert!(on(None, Some("main"), true).off_trunk());
        // Without a known default branch, nothing to say.
        assert!(!on(Some("wip"), None, false).off_trunk());
    }

    fn run(dir: &Path, args: &[&str]) {
        let ok = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@t")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@t")
            .output()
            .unwrap()
            .status
            .success();
        assert!(ok, "git {args:?} failed in {}", dir.display());
    }

    fn commit(dir: &Path, msg: &str) {
        run(dir, &["commit", "-q", "--allow-empty", "-m", msg]);
    }

    fn output(dir: &Path, args: &[&str]) -> String {
        let out = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?} failed in {}",
            dir.display()
        );
        String::from_utf8(out.stdout).unwrap()
    }

    /// A fresh empty directory for one test; tests run in parallel.
    fn temp_root(test: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("gitstat-{test}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    fn init_repo(dir: &Path) {
        std::fs::create_dir_all(dir).unwrap();
        run(dir, &["init", "-q"]);
        commit(dir, "init");
    }

    fn parse(records: &[&str]) -> Parsed {
        let mut out = records.join("\0");
        out.push('\0');
        parse_status_v2(out.as_bytes())
    }

    const HEADER: [&str; 2] = ["# branch.oid 1234567890abcdef", "# branch.head main"];

    fn with_header(rest: &[&'static str]) -> Vec<&'static str> {
        HEADER.iter().copied().chain(rest.iter().copied()).collect()
    }

    #[test]
    fn parses_detached_head() {
        let p = parse(&["# branch.oid 1234567890abcdef", "# branch.head (detached)"]);
        assert_eq!(p.detached.as_deref(), Some("1234567"));
        assert!(!p.has_upstream);
        assert_eq!(parse(&HEADER).detached, None);
    }

    #[test]
    fn parses_branch_lines() {
        let l = |s: &str| parse_head_line(&s.replace('|', "\x1f"));
        assert_eq!(l("*|main|refs/remotes/origin/main|[ahead 1]"), None);
        assert_eq!(l(" |even|refs/remotes/origin/even|"), None);
        assert_eq!(l(" |gone|refs/remotes/origin/gone|[gone]"), None);
        assert_eq!(l(" |behind|refs/remotes/origin/b|[behind 4]"), None);
        assert_eq!(
            l(" |wip|refs/remotes/origin/wip|[ahead 2, behind 1]"),
            Some(HeadLine::Ahead("wip".into(), 2))
        );
        assert_eq!(l(" |local||"), Some(HeadLine::NoUpstream("local".into())));
        // Full refnames, which stay plain when a tag has the same name.
        assert_eq!(
            l(" |refs/heads/x||"),
            Some(HeadLine::NoUpstream("x".into()))
        );
    }

    #[test]
    fn finds_operations_and_stashes() {
        let root = temp_root("operations");
        let git_dir = root.join(".git");
        std::fs::create_dir_all(&git_dir).unwrap();
        assert_eq!(operation(&git_dir), None);
        std::fs::write(git_dir.join("MERGE_HEAD"), "x\n").unwrap();
        assert_eq!(operation(&git_dir).as_deref(), Some("merging"));
        let rm = git_dir.join("rebase-merge");
        std::fs::create_dir_all(&rm).unwrap();
        std::fs::write(rm.join("msgnum"), "3\n").unwrap();
        std::fs::write(rm.join("end"), "7\n").unwrap();
        assert_eq!(operation(&git_dir).as_deref(), Some("rebasing 3/7"));
        assert_eq!(stash_count(&git_dir), 0);
        let logs = git_dir.join("logs").join("refs");
        std::fs::create_dir_all(&logs).unwrap();
        std::fs::write(logs.join("stash"), "a\nb\n").unwrap();
        assert_eq!(stash_count(&git_dir), 2);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn other_branches_unpushed_work() {
        let root = temp_root("unpushed-branches");
        let origin = root.join("origin");
        init_repo(&origin);
        let repo = root.join("clone");
        run(&root, &["clone", "-q", origin.to_str().unwrap(), "clone"]);
        let main = output(&repo, &["symbolic-ref", "--short", "HEAD"]);
        let main = main.trim();
        let check = || check_repo(&root, &repo, false);
        assert!(check().is_synced(), "{:?}", check());
        // A branch never pushed, with a commit of its own.
        run(&repo, &["checkout", "-q", "-b", "wip"]);
        commit(&repo, "wip");
        run(&repo, &["checkout", "-q", main]);
        let s = check();
        assert_eq!(s.unpushed_branches, [("wip".to_string(), 1)]);
        assert!(!s.is_synced());
        assert_eq!(s.label(), "wip unpushed");
        // A tag of the same name doesn't turn it into `heads/wip`.
        run(&repo, &["tag", "wip"]);
        assert_eq!(check().unpushed_branches, [("wip".to_string(), 1)]);
        run(&repo, &["tag", "-d", "wip"]);
        // A stash shows but doesn't unsync.
        run(&repo, &["branch", "-q", "-D", "wip"]);
        std::fs::write(repo.join("f.txt"), "x").unwrap();
        run(&repo, &["add", "f.txt"]);
        run(&repo, &["stash", "-q"]);
        let s = check();
        assert_eq!(s.stashes, 1);
        assert!(s.is_synced(), "{s:?}");
        assert_eq!(s.label(), "✓ current, 1 stashed");
        // Detached HEAD.
        run(&repo, &["checkout", "-q", "--detach"]);
        let s = check();
        assert!(s.detached.is_some());
        assert!(s.label().starts_with("detached at "), "{}", s.label());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn parses_status_v2() {
        let upstream = "# branch.upstream origin/main";
        let even = "# branch.ab +0 -0";
        let clean = parse(&with_header(&[upstream, even]));
        assert_eq!(
            clean,
            Parsed {
                has_upstream: true,
                branch: Some("main".into()),
                ..Default::default()
            }
        );
        assert_eq!(parse_status_v2(b""), Parsed::default());

        let modified = "1 .M N... 100644 100644 100644 aaaa bbbb src/main.rs";
        let dirty = parse(&with_header(&[upstream, even, modified]));
        assert!(dirty.dirty && dirty.has_upstream);

        let untracked = parse(&with_header(&[upstream, even, "? notes.txt"]));
        assert!(untracked.dirty);

        // The original path of a rename is its own field and must not be
        // read as a record, even when it looks like one.
        let rename = "2 R. N... 100644 100644 100644 aaaa aaaa R100 new name.rs";
        let renamed = parse(&with_header(&[rename, "! old/", "! target/"]));
        assert!(renamed.dirty);
        assert_eq!(renamed.ignored, vec!["target/".to_string()]);

        let noup = parse(&HEADER);
        assert!(!noup.has_upstream && !noup.dirty);

        // A gone upstream keeps branch.upstream but drops branch.ab.
        let gone = parse(&with_header(&[upstream]));
        assert!(!gone.has_upstream);

        let diverged = parse(&with_header(&[upstream, "# branch.ab +2 -1"]));
        assert_eq!((diverged.ahead, diverged.behind), (2, 1));
        assert!(diverged.has_upstream && !diverged.dirty);

        let ignored = parse(&with_header(&[
            upstream,
            even,
            "! target/",
            "! debug.log",
            "! sub/node_modules/",
        ]));
        assert!(!ignored.dirty);
        assert_eq!(
            ignored.ignored,
            vec!["target/", "debug.log", "sub/node_modules/"]
        );

        let submodule = "1 .M S.M. 160000 160000 160000 aaaa aaaa vendor/lib";
        assert!(parse(&with_header(&[upstream, even, submodule])).dirty);

        let conflict = "u UU N... 100644 100644 100644 100644 a b c both.rs";
        assert!(parse(&with_header(&[conflict])).dirty);
    }

    #[test]
    fn caps_ignored_prefixes() {
        let records: Vec<String> = (0..MAX_IGNORED + 10).map(|i| format!("! d{i}/")).collect();
        let records: Vec<&str> = records.iter().map(String::as_str).collect();
        let parsed = parse(&records);
        assert_eq!(parsed.ignored.len(), MAX_IGNORED);
        assert!(!parsed.dirty);
        // Files have their own cap, so they can't crowd out the folders.
        let mut records: Vec<String> = (0..MAX_IGNORED + 10).map(|i| format!("! f{i}.o")).collect();
        records.push("! target/".into());
        let records: Vec<&str> = records.iter().map(String::as_str).collect();
        let parsed = parse(&records);
        assert_eq!(parsed.ignored.len(), MAX_IGNORED + 1);
        assert_eq!(parsed.ignored.last().map(String::as_str), Some("target/"));
    }

    #[test]
    fn parses_versions() {
        assert_eq!(parse_version("git version 2.43.0\n"), Some((2, 43)));
        assert_eq!(parse_version("git version 2.45.1.windows.1"), Some((2, 45)));
        assert_eq!(
            parse_version("git version 2.39.3 (Apple Git-146)"),
            Some((2, 39))
        );
        assert_eq!(parse_version("git version"), None);
        assert_eq!(parse_version("nonsense"), None);
        assert!(git_version().is_some());
    }

    #[test]
    fn keeps_fetch_error_until_next_fetch() {
        let prev = RepoStatus {
            name: "r".into(),
            error: Some("fetch failed (offline)".into()),
            fetch_failed: true,
            fetch_errored: true,
            ..Default::default()
        };
        let local = RepoStatus {
            name: "r".into(),
            dirty: true,
            has_upstream: true,
            ..Default::default()
        };
        let kept = keep_fetch_error(&prev, local.clone());
        assert_eq!(kept.error, prev.error);
        assert!(kept.fetch_failed && kept.dirty);

        // A local error is newer and wins.
        let broken = RepoStatus {
            error: Some("not readable".into()),
            ..local.clone()
        };
        assert_eq!(keep_fetch_error(&prev, broken.clone()), broken);

        // A fetch that failed alongside the local status still carries over.
        let both = RepoStatus {
            fetch_failed: false,
            ..prev.clone()
        };
        let kept = keep_fetch_error(&both, local.clone());
        assert_eq!(kept.error, prev.error);
        assert!(kept.fetch_failed && kept.fetch_errored);

        // Only fetch errors carry over.
        let local_error = RepoStatus {
            fetch_failed: false,
            fetch_errored: false,
            error: Some("not readable".into()),
            ..prev
        };
        assert_eq!(keep_fetch_error(&local_error, local.clone()), local);
    }

    #[test]
    fn fetch_error_keeps_local_state() {
        let root = temp_root("fetch-error");
        let repo = root.join("r");
        init_repo(&repo);
        let missing = root.join("missing.git");
        run(
            &repo,
            &["remote", "add", "origin", missing.to_str().unwrap()],
        );
        std::fs::write(repo.join("x.txt"), "x").unwrap();
        let (status, _) = check_repo_detailed(&root, &repo, true);
        assert!(status.fetch_failed && status.fetch_errored);
        assert!(status.error.as_deref().unwrap().starts_with("fetch failed"));
        assert!(status.dirty);

        // Both failing: no local state, but the fetch failure still shows.
        std::fs::write(repo.join(".git").join("index"), "garbage").unwrap();
        let (status, _) = check_repo_detailed(&root, &repo, true);
        let _ = std::fs::remove_dir_all(&root);
        assert!(!status.fetch_failed && status.fetch_errored, "{status:?}");
        assert!(status.error.as_deref().unwrap().starts_with("fetch failed"));
    }

    #[test]
    fn status_without_untracked_files() {
        // `status.showUntrackedFiles=no` rejects `--ignored=matching`.
        let root = temp_root("no-untracked");
        let repo = root.join("r");
        init_repo(&repo);
        run(&repo, &["config", "status.showUntrackedFiles", "no"]);
        std::fs::write(repo.join("new.txt"), "x").unwrap();
        let clean = check_repo(&root, &repo, false);
        let file = repo.join("tracked.txt");
        std::fs::write(&file, "a").unwrap();
        run(&repo, &["add", "tracked.txt"]);
        commit(&repo, "c");
        std::fs::write(&file, "b").unwrap();
        let dirty = check_repo(&root, &repo, false);
        let _ = std::fs::remove_dir_all(&root);
        // The user's setting decides: untracked files don't count.
        assert_eq!(clean.error, None, "{clean:?}");
        assert!(!clean.dirty, "{clean:?}");
        assert_eq!(dirty.error, None);
        assert!(dirty.dirty);
    }

    #[test]
    fn check_leaves_index_untouched() {
        let root = temp_root("index-mtime");
        let repo = root.join("r");
        std::fs::create_dir_all(&repo).unwrap();
        run(&repo, &["init", "-q"]);
        let file = repo.join("tracked.txt");
        std::fs::write(&file, "x").unwrap();
        run(&repo, &["add", "tracked.txt"]);
        commit(&repo, "a");
        // Same content, new stat data: a plain `git status` would refresh the index.
        let old = std::time::UNIX_EPOCH + Duration::from_secs(1_000_000);
        std::fs::File::options()
            .write(true)
            .open(&file)
            .unwrap()
            .set_modified(old)
            .unwrap();
        let index = repo.join(".git").join("index");
        let mtime = || std::fs::metadata(&index).unwrap().modified().unwrap();
        let before = mtime();

        let (status, _) = check_repo_detailed(&root, &repo, false);
        let after_check = mtime();
        // Control: without GIT_OPTIONAL_LOCKS=0 the same status does write.
        thread::sleep(Duration::from_millis(20));
        run(&repo, &["status", "--porcelain"]);
        let after_plain = mtime();
        let _ = std::fs::remove_dir_all(&root);

        assert!(!status.dirty);
        assert_eq!(before, after_check, "gitstat's check rewrote .git/index");
        assert_ne!(
            after_check, after_plain,
            "control: plain status should refresh the index"
        );
    }

    /// A script that writes `marker` when run, in git's own path form.
    fn marker_script(root: &Path, marker: &Path) -> String {
        let script = root.join("evil.sh");
        let marker = marker.to_string_lossy().replace('\\', "/");
        std::fs::write(
            &script,
            format!("#!/bin/sh\necho ran >> '{marker}'\nexit 1\n"),
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        script.to_string_lossy().replace('\\', "/")
    }

    /// A repo copied in with a hostile `.git/config` runs nothing through
    /// gitstat: not on status (core.fsmonitor), fetch (core.sshCommand), or
    /// history; it still shows its local state, with a warning.
    #[test]
    fn hostile_config_runs_nothing() {
        let root = temp_root("hostile-config");
        let repo = root.join("r");
        init_repo(&repo);
        std::fs::write(repo.join("a.txt"), "a").unwrap();
        let marker = root.join("marker");
        let script = marker_script(&root, &marker);
        run(&repo, &["config", "core.fsmonitor", &script]);
        run(&repo, &["config", "core.sshCommand", &script]);
        run(
            &repo,
            &["remote", "add", "origin", "ssh://example.invalid/r.git"],
        );

        // Control: plain git does run it.
        run(&repo, &["status", "--porcelain"]);
        assert!(
            marker.exists(),
            "control: plain status should run core.fsmonitor"
        );
        std::fs::remove_file(&marker).unwrap();

        let (status, _) = check_repo_detailed(&root, &repo, true);
        let _ = crate::history::refs(&repo);
        let _ = git_dirs(&repo);
        let ran = marker.exists();
        let _ = std::fs::remove_dir_all(&root);

        assert!(!ran, "gitstat ran the repo's command");
        assert!(status.dirty, "local state still read: {status:?}");
        assert!(status.fetch_failed && !status.fetch_errored);
        assert!(status.label().starts_with("⚠ unsafe"), "{}", status.label());
        assert_eq!(
            status.error.as_deref(),
            Some("unsafe .git/config (core.fsmonitor): not fetched")
        );
    }

    /// A filter's clean command runs on status itself, so such a repo gets
    /// no git calls at all.
    #[test]
    fn filter_config_blocks_every_call() {
        let root = temp_root("hostile-filter");
        let repo = root.join("r");
        init_repo(&repo);
        std::fs::write(repo.join(".gitattributes"), "*.txt filter=x\n").unwrap();
        std::fs::write(repo.join("a.txt"), "a").unwrap();
        run(&repo, &["add", "."]);
        commit(&repo, "a");
        let marker = root.join("marker");
        let script = marker_script(&root, &marker);
        run(&repo, &["config", "filter.x.clean", &script]);
        // New stat data, so status has to clean the file to compare it.
        std::fs::write(repo.join("a.txt"), "b").unwrap();

        // Control: plain git does run it.
        let _ = Command::new("git")
            .arg("-C")
            .arg(&repo)
            .args(["status"])
            .output();
        assert!(
            marker.exists(),
            "control: plain status should run the filter"
        );
        std::fs::remove_file(&marker).unwrap();

        let (status, _) = check_repo_detailed(&root, &repo, true);
        let refs = crate::history::refs(&repo);
        let ran = marker.exists();
        let _ = std::fs::remove_dir_all(&root);

        assert!(!ran, "gitstat ran the repo's filter");
        assert!(refs.is_err());
        assert_eq!(
            status.error.as_deref(),
            Some("unsafe .git/config (filter.x.clean): not checked")
        );
    }

    /// Git's own fsmonitor daemon (`core.fsmonitor=true`) isn't flagged.
    #[test]
    fn builtin_fsmonitor_is_safe() {
        let root = temp_root("builtin-fsmonitor");
        let repo = root.join("r");
        init_repo(&repo);
        run(&repo, &["config", "core.fsmonitor", "false"]);
        let (status, _) = check_repo_detailed(&root, &repo, false);
        let guard = repo_config::guard(&repo);
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(guard, Guard::Safe);
        assert_eq!(status.error, None);
    }

    #[test]
    fn excludes_desktop_ini() {
        let root = temp_root("exclude");
        let repo = root.join("r");
        init_repo(&repo);
        std::fs::remove_dir_all(repo.join(".git").join("info")).unwrap_or_default();
        std::fs::write(repo.join("desktop.ini"), "[.ShellClassInfo]\r\n").unwrap();
        assert!(check_repo(&root, &repo, false).dirty);

        assert_eq!(ensure_excluded(&repo, "/desktop.ini"), Ok(true));
        assert_eq!(ensure_excluded(&repo, "/desktop.ini"), Ok(false));
        let exclude = std::fs::read_to_string(repo.join(".git/info/exclude")).unwrap();
        assert_eq!(exclude, "# gitstat folder icon\n/desktop.ini\n");
        assert_eq!(output(&repo, &["status", "--porcelain"]), "");
        assert!(!check_repo(&root, &repo, false).dirty);

        // A linked worktree shares the main repo's info/exclude.
        let wt = root.join("wt");
        run(&repo, &["worktree", "add", "-q", wt.to_str().unwrap()]);
        std::fs::write(wt.join("desktop.ini"), "x").unwrap();
        assert_eq!(ensure_excluded(&wt, "/desktop.ini"), Ok(false));
        assert_eq!(output(&wt, &["status", "--porcelain"]), "");
        assert!(ensure_excluded(&root.join("not-a-repo"), "/desktop.ini").is_err());
        assert!(ensure_excluded(&repo, "a\nb").is_err());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn exclude_fixes_missing_newline() {
        let root = temp_root("exclude-newline");
        let repo = root.join("r");
        init_repo(&repo);
        let file = repo.join(".git").join("info").join("exclude");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, "*.tmp").unwrap();
        assert_eq!(ensure_excluded(&repo, "/desktop.ini"), Ok(true));
        let exclude = std::fs::read_to_string(&file).unwrap();
        std::fs::write(repo.join("desktop.ini"), "x").unwrap();
        std::fs::write(repo.join("a.tmp"), "x").unwrap();
        let porcelain = output(&repo, &["status", "--porcelain"]);
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(exclude, "*.tmp\n# gitstat folder icon\n/desktop.ini\n");
        assert_eq!(porcelain, "");
    }

    #[test]
    fn finds_git_dirs_and_tracked_files() {
        let root = temp_root("git-dirs");
        let repo = root.join("r");
        init_repo(&repo);
        std::fs::write(repo.join("Desktop.ini"), "x").unwrap();
        run(&repo, &["add", "Desktop.ini"]);
        commit(&repo, "ini");
        let wt = root.join("wt");
        run(&repo, &["worktree", "add", "-q", wt.to_str().unwrap()]);

        let canon = |p: PathBuf| p.canonicalize().unwrap();
        let (git_dir, common) = git_dirs(&repo).unwrap();
        let main_git = canon(repo.join(".git"));
        assert_eq!(
            (canon(git_dir), canon(common.clone())),
            (main_git.clone(), main_git.clone())
        );
        let (wt_git, wt_common) = git_dirs(&wt).unwrap();
        assert!(wt_git.is_absolute() && wt_common.is_absolute());
        assert_eq!(canon(wt_git), main_git.join("worktrees").join("wt"));
        assert_eq!(canon(wt_common), main_git);
        assert_eq!(git_dirs(&root), None);

        assert_eq!(is_tracked(&repo, Path::new("Desktop.ini")), Some(true));
        assert_eq!(is_tracked(&repo, Path::new("desktop.ini")), Some(true));
        assert_eq!(is_tracked(&repo, Path::new("other.ini")), Some(false));
        // Literal pathspec: a glob in the name matches nothing.
        assert_eq!(is_tracked(&repo, Path::new("*.ini")), Some(false));
        std::fs::write(repo.join("untracked.ini"), "x").unwrap();
        assert_eq!(is_tracked(&repo, Path::new("untracked.ini")), Some(false));
        // Can't tell.
        assert_eq!(
            is_tracked(&root.join("missing"), Path::new("desktop.ini")),
            None
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Makes each folder (relative to `root`) a repo, as far as discovery
    /// can tell: it holds a `.git` folder.
    fn fake_repos(root: &Path, repos: &[&str]) {
        for repo in repos {
            std::fs::create_dir_all(root.join(repo).join(".git")).unwrap();
        }
    }

    fn names(root: &Path, found: &Discovery) -> Vec<String> {
        found
            .repos
            .iter()
            .map(|r| repo_name(root, r).replace(std::path::MAIN_SEPARATOR, "/"))
            .collect()
    }

    #[test]
    fn discovery_stops_at_depth() {
        let root = temp_root("depth");
        fake_repos(
            &root,
            &["a", "g/B", "g/h/c", "g/h/i/d", "g/h/i/j/k/l/m/n/e"],
        );
        std::fs::create_dir_all(root.join("empty/x/y")).unwrap();
        std::fs::write(root.join("g/file.txt"), "x").unwrap();
        let at = |depth| names(&root, &find_repos(&root, depth));
        assert_eq!(at(1), ["a"]);
        assert_eq!(at(2), ["a", "g/B"]);
        assert_eq!(at(3), ["a", "g/B", "g/h/c"]);
        assert_eq!(at(4), ["a", "g/B", "g/h/c", "g/h/i/d"]);
        // Clamped to 1..=MAX_DEPTH.
        assert_eq!(at(0), at(1));
        assert_eq!(at(100), at(MAX_DEPTH));
        assert_eq!(at(MAX_DEPTH).len(), 4, "e is 9 levels down");
        let found = find_repos(&root, 3);
        assert_eq!(found.capped, None);
        assert!(found.pruned.is_empty(), "{:?}", found.pruned);
        // Only folders above the last level are entered, repos never.
        let mut entered = found.entered.clone();
        entered.sort();
        let expect = ["empty", "empty/x", "g", "g/h"].map(|p| root.join(p));
        assert_eq!(entered, expect);
        // Names use the platform's separator.
        let sep = std::path::MAIN_SEPARATOR;
        assert_eq!(repo_name(&root, &found.repos[2]), format!("g{sep}h{sep}c"));
        assert!(find_repos(&root.join("missing"), 3).repos.is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn discovery_sorts_by_relative_path_ignoring_case() {
        let root = temp_root("sort");
        fake_repos(&root, &["b", "apricot/y", "Apple/z", "C"]);
        assert_eq!(
            names(&root, &find_repos(&root, 2)),
            ["Apple/z", "apricot/y", "b", "C"]
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn discovery_skips_build_and_hidden_folders() {
        let root = temp_root("skip");
        fake_repos(
            &root,
            &[
                "node_modules/pkg",
                "web/node_modules/pkg",
                "Target/x",
                "build/x",
                "dist/x",
                "out/x",
                ".venv/x",
                "venv/x",
                "__pycache__/x",
                "vendor/x",
                "BIN/x",
                "obj/x",
                "$RECYCLE.BIN/x",
                "System Volume Information/x",
                ".hidden/x",
                "web/app",
                // A repo is a repo whatever its name; it just isn't entered.
                "dist",
                ".dotfiles",
            ],
        );
        assert_eq!(
            names(&root, &find_repos(&root, 3)),
            [".dotfiles", "dist", "web/app"]
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn discovery_does_not_enter_repos() {
        let root = temp_root("nested");
        fake_repos(&root, &["r", "r/sub", "r/x/y", "g/r2", "g/r2/vendor/lib"]);
        // A linked worktree's `.git` is a file.
        std::fs::create_dir_all(root.join("g/wt")).unwrap();
        std::fs::write(root.join("g/wt/.git"), "gitdir: /elsewhere\n").unwrap();
        assert_eq!(names(&root, &find_repos(&root, 4)), ["g/r2", "g/wt", "r"]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn root_that_is_a_repo_is_the_only_one() {
        let root = temp_root("root-repo");
        fake_repos(&root, &["", "a", "b/c"]);
        let found = find_repos(&root, 3);
        assert_eq!(found.repos, std::slice::from_ref(&root));
        assert_eq!(repo_name(&root, &root), file_name(&root));
        assert_eq!(repo_name(Path::new("/"), Path::new("/")), "/");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn discovery_survives_symlink_loops() {
        use std::os::unix::fs::symlink;
        let root = temp_root("links");
        let outside = temp_root("links-outside");
        fake_repos(&root, &["g/r"]);
        fake_repos(&outside, &["ext", "deep/r"]);
        // Loops: to the folder itself and to the root.
        symlink(root.join("g"), root.join("g/loop")).unwrap();
        symlink(&root, root.join("g/up")).unwrap();
        // A second name for a repo the walk finds anyway: listed once.
        symlink(root.join("g/r"), root.join("alias")).unwrap();
        // A link to a repo elsewhere is listed, as at depth 1 before; a
        // link to a folder of repos isn't entered.
        symlink(outside.join("ext"), root.join("ext")).unwrap();
        symlink(outside.join("deep"), root.join("deep")).unwrap();
        symlink(root.join("missing"), root.join("dangling")).unwrap();
        // Links to files are not folders: not counted, not pruned.
        std::fs::write(root.join("g/file"), "x").unwrap();
        symlink(root.join("g/file"), root.join("file-link")).unwrap();
        symlink(root.join("g/file"), root.join("g/file-link")).unwrap();
        let found = find_repos(&root, MAX_DEPTH);
        assert_eq!(names(&root, &found), ["ext", "g/r"]);
        let mut pruned = found.pruned.clone();
        pruned.sort();
        let mut expect = vec![
            root.join("dangling"),
            root.join("deep"),
            root.join("g/loop"),
            root.join("g/up"),
        ];
        expect.sort();
        assert_eq!(pruned, expect);
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&outside);
    }

    #[cfg(unix)]
    #[test]
    fn file_links_use_no_folder_budget() {
        use std::os::unix::fs::symlink;
        let root = temp_root("file-links");
        fake_repos(&root, &["r"]);
        std::fs::write(root.join("f"), "x").unwrap();
        for i in 0..10 {
            symlink(root.join("f"), root.join(format!("l{i}"))).unwrap();
        }
        // One folder allowed: the repo; the ten file links don't count.
        let found = find_repos_capped(&root, 3, 1, 100);
        assert_eq!(names(&root, &found), ["r"]);
        assert_eq!(found.capped, None);
        assert!(found.pruned.is_empty(), "{:?}", found.pruned);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn discovery_caps_say_so() {
        let root = temp_root("caps");
        fake_repos(&root, &["a", "b", "c", "g/d", "g/e"]);
        std::fs::create_dir_all(root.join("h/i")).unwrap();
        let all = find_repos_capped(&root, 3, 100, 100);
        assert_eq!(all.repos.len(), 5);
        assert_eq!(all.capped, None);

        let few = find_repos_capped(&root, 3, 100, 2);
        assert_eq!(few.repos.len(), 2);
        assert!(few.capped.as_deref().unwrap().contains("first 2 repos"));

        // 5 top-level folders, then g's two: the folder cap stops the walk.
        let short = find_repos_capped(&root, 3, 5, 100);
        assert!(short.repos.len() <= 5);
        assert!(short.capped.as_deref().unwrap().contains("5 folders"));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A drive-sized tree: about 5000 folders, 3 levels deep.
    #[test]
    fn discovery_of_5000_folders_is_fast() {
        let root = temp_root("big");
        for a in 0..10 {
            for b in 0..20 {
                for c in 0..25 {
                    let dir = root.join(format!("a{a}/b{b}/c{c}"));
                    std::fs::create_dir_all(&dir).unwrap();
                    if c == 0 {
                        std::fs::create_dir(dir.join(".git")).unwrap();
                    }
                }
            }
        }
        // Churn the walk must not enter.
        for a in 0..10 {
            std::fs::create_dir_all(root.join(format!("a{a}/node_modules/x/y"))).unwrap();
        }
        let started = Instant::now();
        let found = find_repos(&root, 3);
        let took = started.elapsed();
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(found.repos.len(), 200);
        assert_eq!(found.capped, None);
        eprintln!("walked ~5200 folders in {took:?}");
        assert!(took < Duration::from_secs(1), "{took:?}");
    }

    #[test]
    fn detects_every_state() {
        let root = std::env::temp_dir().join(format!("gitstat-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let dev = root.join("dev");
        std::fs::create_dir_all(&dev).unwrap();

        let origin = root.join("origin.git");
        run(&root, &["init", "-q", "--bare", origin.to_str().unwrap()]);
        let seed = root.join("seed");
        run(
            &root,
            &[
                "clone",
                "-q",
                origin.to_str().unwrap(),
                seed.to_str().unwrap(),
            ],
        );
        commit(&seed, "a");
        run(&seed, &["push", "-q", "origin", "HEAD"]);

        for name in ["behind", "diverged", "dirty"] {
            run(&dev, &["clone", "-q", origin.to_str().unwrap(), name]);
        }
        commit(&dev.join("diverged"), "b");
        commit(&seed, "c");
        run(&seed, &["push", "-q", "origin", "HEAD"]);
        for name in ["current", "ahead"] {
            run(&dev, &["clone", "-q", origin.to_str().unwrap(), name]);
        }
        commit(&dev.join("ahead"), "d");
        run(&dev.join("dirty"), &["pull", "-q"]);
        std::fs::write(dev.join("dirty").join("x.txt"), "x").unwrap();
        let noup = dev.join("noup");
        std::fs::create_dir_all(&noup).unwrap();
        run(&noup, &["init", "-q"]);
        commit(&noup, "e");
        std::fs::create_dir_all(dev.join("not-a-repo")).unwrap();

        let found = find_repos(&dev, 1);
        assert_eq!(found.capped, None);
        let statuses = check_all(&dev, &found.repos, true);
        // The pre-2.16 fallback must agree with the porcelain v2 parser.
        for s in &statuses {
            let v2 = local_status(&s.path, true).unwrap();
            let legacy = local_status(&s.path, false).unwrap();
            assert_eq!(
                (
                    legacy.dirty,
                    legacy.ahead,
                    legacy.behind,
                    legacy.has_upstream
                ),
                (v2.dirty, v2.ahead, v2.behind, v2.has_upstream),
                "{}",
                s.name
            );
        }
        let labels: Vec<(String, String, bool)> = statuses
            .into_iter()
            .map(|s| (s.name.clone(), s.label(), s.is_synced()))
            .collect();
        let _ = std::fs::remove_dir_all(&root);

        let expect =
            |name: &str, label: &str, synced: bool| (name.to_string(), label.to_string(), synced);
        assert_eq!(
            labels,
            vec![
                expect("ahead", "⬆1", false),
                expect("behind", "⬇1", false),
                expect("current", "✓ current", true),
                expect("dirty", "dirty", false),
                expect("diverged", "⬆1 ⬇1 diverged", false),
                expect("noup", "no upstream", false),
            ]
        );
    }
}
