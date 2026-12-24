//! What gitstat showed last, kept on disk so the next start shows it at
//! once: each repo's status, its pull requests and the top of its tree, and
//! the GitHub repos not cloned here. All of it counts as not checked yet
//! (`AppState::restore`): each part is replaced as its own check or poll
//! comes in.
//!
//! The file holds commit messages and pull request titles of private repos,
//! so it stays in gitstat's own data folder, and what is turned off or
//! hidden is neither kept nor shown.
//!
//! It is JSON, a value per line: what the file is, a line per repo, then
//! their trees. Only the whole of it counts. One that is torn, too big, from
//! another [`FORMAT`] or about other folders is as good as none.

use crate::config::Config;
use crate::git::RepoStatus;
use crate::github::{Checks, Mergeable, Pr, PrState, RemoteRepo, Review};
use crate::repo_graph::RepoGraph;
use crate::repo_graph::saved::Saved;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[cfg_attr(not(windows), allow(dead_code))]
pub const FILE: &str = "snapshot.jsonl";
/// Goes up with every change to what the lines hold.
const FORMAT: u32 = 1;
/// The most the file holds. Past it the repos at the bottom of the panel go
/// without their trees.
const MAX_BYTES: usize = 8 * 1024 * 1024;
/// The most one tree takes: a repo with thousands of tags goes without.
const MAX_TREE: usize = 512 * 1024;
/// The most threads that read it.
const MAX_THREADS: usize = 8;

#[derive(Clone, Default)]
pub struct Snapshot {
    /// From the top of the panel down.
    pub repos: Vec<Repo>,
    /// The GitHub repos with no clone here, each with its tree.
    pub remote: Vec<(RemoteRepo, Option<Arc<RepoGraph>>)>,
}

#[derive(Clone)]
pub struct Repo {
    pub status: RepoStatus,
    /// `None` when they weren't read.
    pub prs: Option<Vec<Pr>>,
    pub tree: Option<Arc<RepoGraph>>,
}

/// The first line.
#[derive(Serialize, Deserialize)]
struct Head {
    format: u32,
    /// The watched folders.
    roots: Vec<PathBuf>,
    /// The lines that follow.
    lines: usize,
}

#[derive(Serialize, Deserialize)]
enum Item {
    Repo(StatusRow, Option<Vec<PrRow>>),
    Remote(RemoteRow),
    Tree(PathBuf, Saved),
}

#[derive(Serialize, Deserialize)]
struct StatusRow(#[serde(with = "StatusDef")] RepoStatus);
#[derive(Serialize, Deserialize)]
struct PrRow(#[serde(with = "PrDef")] Pr);
#[derive(Serialize, Deserialize)]
struct RemoteRow(#[serde(with = "RemoteDef")] RemoteRepo);

// The types as they are kept. A field added to one of them doesn't compile
// until it is added here, and `FORMAT` raised.

#[derive(Serialize, Deserialize)]
#[serde(remote = "RepoStatus")]
struct StatusDef {
    name: String,
    path: PathBuf,
    ahead: u32,
    behind: u32,
    dirty: bool,
    has_upstream: bool,
    error: Option<String>,
    fetch_failed: bool,
    fetch_errored: bool,
    #[serde(skip)]
    remote_only: bool,
    #[serde(skip)]
    waiting: bool,
    last_commit: i64,
    last_worked: i64,
    unmerged: Vec<String>,
    operation: Option<String>,
    detached: Option<String>,
    branch: Option<String>,
    trunk: Option<String>,
    unpushed_branches: Vec<(String, u32)>,
    stashes: u32,
    /// The tree has them.
    #[serde(skip)]
    tips: Vec<(String, String)>,
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "Pr")]
struct PrDef {
    number: u64,
    title: String,
    url: String,
    #[serde(with = "PrStateDef")]
    state: PrState,
    author: String,
    head_branch: String,
    head_oid: String,
    cross_repo: bool,
    #[serde(with = "ReviewDef")]
    review: Review,
    reviewers: Vec<String>,
    review_requested: bool,
    #[serde(with = "ChecksDef")]
    checks: Checks,
    #[serde(with = "MergeableDef")]
    mergeable: Mergeable,
    updated_at: String,
    id: String,
    merged_at: String,
    merge_oid: String,
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "RemoteRepo")]
struct RemoteDef {
    slug: String,
    url: String,
    private: bool,
    fork: bool,
    pushed_at: String,
    default_branch: String,
    #[serde(with = "ChecksDef")]
    checks: Checks,
    open_prs: u64,
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "PrState")]
enum PrStateDef {
    Draft,
    Open,
    Merged,
    Closed,
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "Checks")]
enum ChecksDef {
    Passing,
    Failing,
    Pending,
    None,
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "Review")]
enum ReviewDef {
    Approved,
    ChangesRequested,
    Required,
    None,
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "Mergeable")]
enum MergeableDef {
    Yes,
    Conflicts,
    Unknown,
}

/// Keeps `snapshot` of the repos under `roots` in `file`, unless that is
/// what the file holds. True when it does.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn write(file: &Path, roots: Vec<PathBuf>, snapshot: Snapshot) -> bool {
    let Some(text) = to_text(roots, snapshot, MAX_BYTES) else {
        return false;
    };
    if std::fs::read(file).is_ok_and(|old| old == text.as_bytes()) {
        return true;
    }
    if let Some(dir) = file.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    crate::journal::save(file, text.as_bytes())
}

/// The file's text, of `max` bytes at most (and the first line).
fn to_text(roots: Vec<PathBuf>, snapshot: Snapshot, max: usize) -> Option<String> {
    let mut rows = Vec::new();
    let mut trees: Vec<(PathBuf, Arc<RepoGraph>)> = Vec::new();
    for repo in snapshot.repos {
        trees.extend(repo.tree.map(|t| (repo.status.path.clone(), t)));
        let prs = repo.prs.map(|prs| prs.into_iter().map(PrRow).collect());
        rows.push(Item::Repo(StatusRow(repo.status), prs));
    }
    for (repo, tree) in snapshot.remote {
        trees.extend(tree.map(|t| (crate::github::remote_path(&repo.slug), t)));
        rows.push(Item::Remote(RemoteRow(repo)));
    }
    let (mut lines, mut text) = (0, String::new());
    // A path that isn't Unicode has no JSON: that repo goes without.
    let mut add = |item: Item, most: usize| {
        let line = serde_json::to_string(&item).unwrap_or_default();
        if !line.is_empty() && line.len() <= most && text.len() + line.len() < max {
            text.push_str(&line);
            text.push('\n');
            lines += 1;
        }
    };
    rows.into_iter().for_each(|row| add(row, max));
    for (path, tree) in trees {
        let saved = tree.save(&path);
        add(Item::Tree(path, saved), MAX_TREE);
    }
    let head = Head {
        format: FORMAT,
        roots,
        lines,
    };
    Some(format!("{}\n{text}", serde_json::to_string(&head).ok()?))
}

/// What the last run left in `file`, as far as `config` still wants it
/// shown. Laid out on several threads.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn read(file: &Path, config: &Config) -> Option<Snapshot> {
    /// Room for the first line.
    const HEAD: u64 = 1024 * 1024;
    if std::fs::metadata(file).ok()?.len() > MAX_BYTES as u64 + HEAD {
        return None;
    }
    of_text(&std::fs::read_to_string(file).ok()?, config)
}

fn of_text(text: &str, config: &Config) -> Option<Snapshot> {
    let (head, rest) = text.split_once('\n')?;
    // By itself first: the rest may be in a form this gitstat doesn't know.
    let format = serde_json::from_str::<serde_json::Value>(head).ok()?["format"].as_u64();
    if format != Some(FORMAT.into()) {
        return None;
    }
    let head: Head = parse(head)?;
    let lines: Vec<&str> = rest.lines().collect();
    if head.roots != config.roots() || lines.len() != head.lines {
        return None;
    }
    let mut trees = HashMap::new();
    let mut snapshot = Snapshot::default();
    for read in read_lines(&lines)? {
        match read {
            Read::Repo(status, prs) if !config.is_ignored(&status.name) => {
                snapshot.repos.push(Repo {
                    status,
                    prs: prs.filter(|_| config.github_prs),
                    tree: None,
                });
            }
            Read::Remote(repo) if config.github_repos && !config.is_ignored(&repo.slug) => {
                snapshot.remote.push((repo, None));
            }
            Read::Repo(..) | Read::Remote(_) => {}
            Read::Tree(path, tree) => {
                trees.insert(path, Arc::new(*tree));
            }
        }
    }
    for repo in &mut snapshot.repos {
        repo.tree = trees.remove(&repo.status.path);
        if let Some(tree) = &repo.tree {
            repo.status.tips = tree.branch_tips();
        }
    }
    for (repo, tree) in &mut snapshot.remote {
        *tree = trees.remove(&crate::github::remote_path(&repo.slug));
    }
    let mut seen = HashSet::new();
    let once = snapshot.repos.iter().all(|r| seen.insert(&r.status.path));
    once.then_some(snapshot)
}

/// A line read, its tree laid out.
enum Read {
    Repo(RepoStatus, Option<Vec<Pr>>),
    Remote(RemoteRepo),
    Tree(PathBuf, Box<RepoGraph>),
}

/// Every line, or `None` when one of them can't be read.
fn read_lines(lines: &[&str]) -> Option<Vec<Read>> {
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get().min(MAX_THREADS));
    let share = lines.len().div_ceil(threads).max(1);
    // Dealt out in turn: the trees, which take the longest, come together.
    let dealt = |n: usize| lines.iter().skip(n).step_by(threads);
    let of_each: Option<Vec<Vec<Read>>> = std::thread::scope(|scope| {
        let work: Vec<_> = (0..threads.min(lines.len()))
            .map(|n| {
                scope.spawn(move || dealt(n).map(|l| read_line(l)).collect::<Option<Vec<_>>>())
            })
            .collect();
        work.into_iter().map(|w| w.join().ok().flatten()).collect()
    });
    let mut of_each: Vec<_> = of_each?.into_iter().map(Vec::into_iter).collect();
    let mut all = Vec::with_capacity(lines.len());
    for _ in 0..share {
        all.extend(of_each.iter_mut().filter_map(Iterator::next));
    }
    Some(all)
}

fn read_line(line: &str) -> Option<Read> {
    Some(match parse(line)? {
        Item::Repo(StatusRow(status), prs) => Read::Repo(
            status,
            prs.map(|prs| prs.into_iter().map(|p| p.0).collect()),
        ),
        Item::Remote(RemoteRow(repo)) => Read::Remote(repo),
        Item::Tree(path, saved) => Read::Tree(path, Box::new(saved.restore()?)),
    })
}

fn parse<T: DeserializeOwned>(line: &str) -> Option<T> {
    serde_json::from_str(line).ok()
}

#[cfg(test)]
mod tests;
