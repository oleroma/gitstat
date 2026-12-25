//! What a repo's column header shows: the checkout, worktrees, branch
//! counts and the last merge, plus the commits that are unpushed or
//! unpulled, which the graph colours.

use crate::git;
use crate::history::{Commit, Ref};
use crate::repo_refs::{self, RefRead};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

/// The most unpushed or unpulled commits marked. Past this the colour stops,
/// but the header's ahead/behind counts stay exact.
const MAX_MARKED: usize = 5000;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Checkout {
    Branch(String),
    /// A detached HEAD, by short hash.
    Detached(String),
    /// A branch with no commits yet.
    Unborn(String),
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Worktree {
    pub path: PathBuf,
    pub head: Option<String>,
    /// `None` when detached.
    pub branch: Option<String>,
    pub bare: bool,
    pub locked: bool,
    pub prunable: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Merge {
    pub id: String,
    pub time: i64,
    pub subject: String,
}

#[cfg_attr(not(windows), allow(unused_imports))]
pub use gitstat_core::health::{Branch, BranchSummary, summarize};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Info {
    pub checkout: Checkout,
    pub worktrees: Vec<Worktree>,
    pub local_branches: usize,
    pub remote_branches: usize,
    /// `origin/main`, or a local `main` in a repo with no remote.
    pub default_branch: Option<String>,
    pub default_tip: Option<String>,
    pub last_merge: Option<Merge>,
    /// Every branch but the default one, local and remote merged by name.
    pub branches: Vec<Branch>,
    pub unpushed: HashSet<String>,
    pub unpulled: HashSet<String>,
    /// `https://github.com/owner/repo` for a GitHub `origin`.
    pub web: Option<String>,
}

/// The HEADs of worktrees other than the current one: history to walk
/// that `--all` may not reach (a detached worktree).
pub fn worktree_tips(worktrees: &[Worktree], head: Option<&str>) -> Vec<String> {
    worktrees
        .iter()
        .filter_map(|w| w.head.clone())
        .filter(|h| Some(h.as_str()) != head)
        .collect()
}

/// What `read` depends on that can change while no ref moves: the
/// worktrees (added, removed, or a detached one committed to), and the
/// config, which holds the origin's address and each branch's upstream.
/// Cheap to read, so a check can tell whether `Info` is still good.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Setup {
    pub worktrees: Vec<Worktree>,
    /// The files `worktrees` was read from (see [`worktree_files`]).
    pub(crate) files: Option<Vec<String>>,
    /// `None` also when git gave no answer to something that goes with it:
    /// then nothing read then is taken over, and all is asked again.
    pub(crate) config: Option<crate::repo_config::Stamp>,
}

/// Asks git about the worktrees only when one came, went, switched branch,
/// or was locked since `prev`: their commits are in `refs`.
pub fn setup(repo: &Path, refs: &RefRead, prev: Option<&Setup>) -> Setup {
    let files = git::quick_git_dirs(repo).and_then(|(_, common)| worktree_files(&common));
    let mut config = crate::repo_config::stamp(repo);
    let same = prev.filter(|p| files.is_some() && p.files == files && p.config == config);
    // A branch the refs don't have: checked out in another letter case, say.
    let same = same.filter(|p| p.worktrees.iter().all(|w| has_branch(w, refs)));
    let worktrees = match (same, &files) {
        (Some(prev), _) => prev
            .worktrees
            .iter()
            .map(|w| at_its_branch(w, refs))
            .collect(),
        // Only the main folder, which has nothing git would add.
        (None, Some(files)) if files.len() == 1 && repo.join(".git").is_dir() => vec![Worktree {
            path: repo.to_path_buf(),
            head: refs.refs.head.clone(),
            branch: refs.refs.head_branch.clone(),
            ..Default::default()
        }],
        _ => match answer(repo, &["worktree", "list", "--porcelain"]) {
            Ok(text) => parse_worktrees(&text.unwrap_or_default()),
            Err(_) => {
                config = None;
                Vec::new()
            }
        },
    };
    Setup {
        worktrees,
        files,
        config,
    }
}

/// The commit of the branch `w` is on.
fn branch_tip<'a>(w: &Worktree, refs: &'a RefRead) -> Option<&'a str> {
    let branch = w.branch.as_ref()?;
    refs.tip(&format!("refs/heads/{branch}"))
        .or_else(|| refs.tip(branch))
}

/// Whether the refs say where `w` is: it is on one of them, detached, or was
/// on a branch with no commits.
fn has_branch(w: &Worktree, refs: &RefRead) -> bool {
    w.branch.is_none() || w.head.is_none() || branch_tip(w, refs).is_some()
}

/// `w` with the commit its branch is at now.
fn at_its_branch(w: &Worktree, refs: &RefRead) -> Worktree {
    let head = match &w.branch {
        Some(_) => branch_tip(w, refs).map(str::to_string),
        None => w.head.clone(),
    };
    Worktree { head, ..w.clone() }
}

/// What `git worktree list` reads besides the refs: the main folder's HEAD,
/// then each linked one's name, HEAD, place, lock, and whether it is still
/// there. `None` for a reftable repo, which keeps HEAD elsewhere.
fn worktree_files(common_dir: &Path) -> Option<Vec<String>> {
    if repo_refs::is_reftable(common_dir) {
        return None;
    }
    let mut files = vec![std::fs::read_to_string(common_dir.join("HEAD")).ok()?];
    let dir = common_dir.join("worktrees");
    let entries = match std::fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Some(files),
        Err(_) => return None,
    };
    let mut linked: Vec<String> = entries
        .flatten()
        .map(|entry| {
            let dir = entry.path();
            let read = |name| std::fs::read_to_string(dir.join(name)).ok();
            let place = read("gitdir").unwrap_or_default();
            let there = dir.join(place.trim_end()).exists();
            let (head, lock) = (read("HEAD"), read("locked"));
            format!("{:?}", (entry.file_name(), head, place, lock, there))
        })
        .collect();
    linked.sort_unstable();
    files.append(&mut linked);
    Some(files)
}

/// The last load, to take over what can't have changed since.
pub struct Before<'a> {
    pub info: &'a Info,
    pub refs: &'a RefRead,
    pub setup: &'a Setup,
    /// The commits new since then, when no others went.
    pub added: Option<&'a [Commit]>,
}

/// `commits` are the newest ones, already read. When git gives no answer to a
/// part, `setup` is marked so that the next load asks again.
pub fn read(
    repo: &Path,
    refs: &RefRead,
    setup: &mut Setup,
    commits: &[Commit],
    before: Option<&Before>,
) -> Info {
    let before = before.filter(|b| b.setup.config.is_some());
    let mut whole = true;
    let (head, head_branch) = (&refs.refs.head, &refs.refs.head_branch);
    let checkout = match (head_branch, head) {
        (Some(branch), Some(_)) => Checkout::Branch(branch.clone()),
        (Some(branch), None) => Checkout::Unborn(branch.clone()),
        (None, Some(id)) => Checkout::Detached(id[..id.len().min(7)].to_string()),
        (None, None) => Checkout::Detached(String::new()),
    };

    let all: Vec<&Ref> = refs.refs.all().collect();
    let local_branches = all.iter().filter(|r| matches!(r, Ref::Local(_))).count();
    let remote_branches = all.iter().filter(|r| matches!(r, Ref::Remote(_))).count();

    let default_branch = refs.default.as_deref().map(|d| {
        d.strip_prefix("refs/remotes/")
            .or_else(|| d.strip_prefix("refs/heads/"))
            .unwrap_or(d)
            .to_string()
    });
    let default_tip = refs
        .default
        .as_deref()
        .and_then(|d| refs.tip(d))
        .map(str::to_string);
    let last_merge = default_tip
        .as_deref()
        .map(|tip| last_merge(repo, tip, commits, before));
    let sets = head
        .as_deref()
        .map(|head| sync_sets(repo, head, refs, before));
    let web = match before {
        Some(b) if b.setup.config == setup.config => Ok(b.info.web.clone()),
        _ => read_origin_web(repo),
    };
    let last_merge = or_asked_again(last_merge.unwrap_or(Ok(None)), &mut whole);
    let (unpushed, unpulled) =
        or_asked_again(sets.unwrap_or_else(|| Ok(Default::default())), &mut whole);
    let web = or_asked_again(web, &mut whole);
    if !whole {
        setup.config = None;
    }

    Info {
        web,
        checkout,
        worktrees: setup.worktrees.clone(),
        local_branches,
        remote_branches,
        default_branch,
        default_tip,
        last_merge,
        branches: refs.branches.clone(),
        unpushed,
        unpulled,
    }
}

/// What git answered; without an answer nothing, and `whole` goes.
fn or_asked_again<T: Default>(answer: Result<T, String>, whole: &mut bool) -> T {
    *whole &= answer.is_ok();
    answer.unwrap_or_default()
}

/// `all` is `refname\x1ftime` lines, `merged` the merged refnames. The
/// default branch (`origin/main` or `main`) is left out by its short name.
pub(crate) fn parse_branches(all: &str, merged: &str, default: Option<&str>) -> Vec<Branch> {
    let merged: HashSet<&str> = merged.lines().map(str::trim).collect();
    let default = default.map(|d| d.split_once('/').map_or(d, |(_, n)| n));
    let mut by_name: std::collections::BTreeMap<String, Branch> = Default::default();
    for line in all.lines() {
        let Some((refname, time)) = line.split_once('\x1f') else {
            continue;
        };
        let (name, local) = if let Some(n) = refname.strip_prefix("refs/heads/") {
            (n, true)
        } else if let Some(n) = refname.strip_prefix("refs/remotes/") {
            match n.split_once('/') {
                Some((_, "HEAD")) | None => continue,
                Some((_, n)) => (n, false),
            }
        } else {
            continue;
        };
        if Some(name) == default {
            continue;
        }
        let time = time.trim().parse().unwrap_or(0);
        let is_merged = merged.contains(refname);
        let b = by_name.entry(name.to_string()).or_insert(Branch {
            name: name.to_string(),
            local: false,
            remote: false,
            merged: true,
            time,
        });
        b.local |= local;
        b.remote |= !local;
        b.merged &= is_merged;
        b.time = b.time.max(time);
    }
    by_name.into_values().collect()
}

/// What sorting the repos needs from one, read on every check.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SortFacts {
    pub last_commit: i64,
    pub last_worked: i64,
    pub unmerged: Vec<String>,
    /// The default branch's own name, without its remote: `main`.
    pub trunk: Option<String>,
}

/// From the refs a check has read, and HEAD's log.
pub fn sort_facts(repo: &Path, refs: &RefRead) -> SortFacts {
    let trunk = refs
        .default
        .as_deref()
        .map(|d| match d.strip_prefix("refs/remotes/") {
            Some(remote) => remote
                .split_once('/')
                .map_or(remote, |(_, n)| n)
                .to_string(),
            None => d.strip_prefix("refs/heads/").unwrap_or(d).to_string(),
        });
    SortFacts {
        last_commit: refs.last_commit(),
        last_worked: repo_refs::last_worked(repo, refs),
        unmerged: refs
            .branches
            .iter()
            .filter(|b| !b.merged)
            .map(|b| b.name.clone())
            .collect(),
        trunk,
    }
}

/// When HEAD last moved, asked of git; 0 when unknown.
pub(crate) fn git_last_worked(repo: &Path) -> i64 {
    let args = [
        "log",
        "-g",
        "-1",
        "--date=unix",
        "--format=%gd",
        "HEAD",
        "--",
    ];
    text(repo, &args).and_then(|t| reflog_time(&t)).unwrap_or(0)
}

/// The default branch's full refname: what `origin/HEAD` points at, else
/// the first of the usual names among `refnames`.
pub(crate) fn default_ref(origin_head: Option<&str>, refnames: &[&str]) -> Option<String> {
    // origin/HEAD can dangle (the default branch renamed on GitHub): use
    // it only when its target exists.
    if let Some(r) = origin_head
        .map(str::trim)
        .filter(|r| r.starts_with("refs/") && refnames.contains(r))
    {
        return Some(r.to_string());
    }
    [
        "refs/remotes/origin/main",
        "refs/remotes/origin/master",
        "refs/heads/main",
        "refs/heads/master",
    ]
    .into_iter()
    .find(|c| refnames.contains(c))
    .map(str::to_string)
}

/// The time in `HEAD@{1730000000}`, as `log -g --date=unix --format=%gd` prints.
fn reflog_time(text: &str) -> Option<i64> {
    let t = text.trim();
    t.strip_prefix("HEAD@{")?.strip_suffix('}')?.parse().ok()
}

fn text(repo: &Path, args: &[&str]) -> Option<String> {
    answer(repo, args).ok().flatten()
}

/// What git printed, `None` when it failed. An error when it gave no answer
/// (it timed out or didn't start), which the next try may get.
fn answer(repo: &Path, args: &[&str]) -> Result<Option<String>, String> {
    let out = git::git(repo, args, git::LOCAL_TIMEOUT)?;
    let done = out.status.success();
    Ok(done.then(|| String::from_utf8_lossy(&out.stdout).into_owned()))
}

/// The newest merge down the default branch's first parents, from the
/// loaded commits as far as they go.
fn last_merge(
    repo: &Path,
    tip: &str,
    commits: &[Commit],
    before: Option<&Before>,
) -> Result<Option<Merge>, String> {
    let by_id: HashMap<&str, &Commit> = commits.iter().map(|c| (c.id.as_str(), c)).collect();
    let mut at = tip;
    loop {
        if let Some(b) = before.filter(|b| b.info.default_tip.as_deref() == Some(at)) {
            return Ok(b.info.last_merge.clone());
        }
        let Some(c) = by_id.get(at) else {
            return ask_last_merge(repo, at);
        };
        if c.is_merge() {
            return Ok(Some(Merge {
                id: c.id.clone(),
                time: c.time,
                subject: c.subject.clone(),
            }));
        }
        match c.parents.first() {
            Some(parent) => at = parent,
            None => return Ok(None),
        }
    }
}

fn ask_last_merge(repo: &Path, tip: &str) -> Result<Option<Merge>, String> {
    let out = answer(
        repo,
        &[
            "log",
            "-1",
            "--merges",
            "--first-parent",
            "--format=%H%x1f%at%x1f%s",
            tip,
            "--",
        ],
    )?;
    Ok(out.and_then(|out| parse_merge(&out)))
}

fn parse_merge(out: &str) -> Option<Merge> {
    let mut f = out.trim_end_matches('\n').splitn(3, '\x1f');
    let id = f.next()?.to_string();
    if id.is_empty() {
        return None;
    }
    Some(Merge {
        id,
        time: f.next()?.parse().unwrap_or(0),
        subject: f.next().unwrap_or_default().to_string(),
    })
}

/// The commits only here, and those only there.
type Sets = (HashSet<String>, HashSet<String>);

/// Commits on HEAD but not its upstream, and the other way round. A branch
/// with no upstream counts what no remote branch has; in a repo with no
/// remotes at all nothing counts as unpushed.
fn sync_sets(
    repo: &Path,
    head: &str,
    refs: &RefRead,
    before: Option<&Before>,
) -> Result<Sets, String> {
    let upstream = refs.upstream().map(|(_, id)| id);
    let (mut remotes, mut on_remote) = (false, false);
    for id in refs.remote_tips() {
        remotes = true;
        on_remote |= id == head;
    }
    let nothing = match upstream {
        Some(up) => up == head,
        None => !remotes || on_remote,
    };
    if nothing {
        return Ok(Default::default());
    }
    if let Some(sets) = before.and_then(|b| grown_sets(head, upstream, refs, b)) {
        return Ok(sets);
    }
    let max = format!("--max-count={MAX_MARKED}");
    if let Some(up) = upstream {
        let range = format!("{head}...{up}");
        let out = answer(repo, &["rev-list", "--left-right", &max, &range, "--"])?;
        return Ok(parse_left_right(&out.unwrap_or_default()));
    }
    let out = answer(repo, &["rev-list", &max, head, "--not", "--remotes", "--"])?;
    let unpushed = out
        .unwrap_or_default()
        .lines()
        .map(str::to_string)
        .collect();
    Ok((unpushed, HashSet::new()))
}

/// The sets of the last load with HEAD's new commits put in, when that is
/// all that happened: what it is compared with stayed, and HEAD only went
/// forward.
fn grown_sets(head: &str, upstream: Option<&str>, refs: &RefRead, before: &Before) -> Option<Sets> {
    let old_head = before.refs.refs.head.as_deref()?;
    let same_base = before.refs.upstream().map(|(_, id)| id) == upstream
        && (upstream.is_some() || before.refs.remote_tips().eq(refs.remote_tips()));
    if !same_base {
        return None;
    }
    let Info {
        unpushed, unpulled, ..
    } = before.info;
    let added: HashMap<&str, &Commit> = before
        .added
        .unwrap_or_default()
        .iter()
        .map(|c| (c.id.as_str(), c))
        .collect();
    let mut sets = (unpushed.clone(), unpulled.clone());
    let mut stack = vec![head];
    let mut met = false;
    while let Some(id) = stack.pop() {
        if id == old_head {
            met = true;
        } else if !unpushed.contains(id) {
            // Neither new nor already counted: HEAD went somewhere else.
            let commit = added.get(id)?;
            if sets.0.insert(id.to_string()) {
                stack.extend(commit.parents.iter().map(String::as_str));
            }
        }
    }
    (met && sets.0.len() + sets.1.len() < MAX_MARKED).then_some(sets)
}

/// The GitHub page of `repo`'s `origin`, read without changing anything.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn origin_web(repo: &Path) -> Option<String> {
    read_origin_web(repo).ok().flatten()
}

/// Like [`origin_web`], but an error when git couldn't be asked (it timed
/// out or didn't start), so "no GitHub origin" is a real answer.
pub fn read_origin_web(repo: &Path) -> Result<Option<String>, String> {
    let out = git::git(repo, &["remote", "get-url", "origin"], git::LOCAL_TIMEOUT)?;
    if !out.status.success() {
        return Ok(None);
    }
    Ok(github_web(String::from_utf8_lossy(&out.stdout).trim()))
}

/// The GitHub page of a remote URL.
pub fn github_web(url: &str) -> Option<String> {
    let slug = gitstat_core::github::slug_of_url(url)?;
    Some(format!("https://github.com/{slug}"))
}

fn parse_left_right(out: &str) -> Sets {
    let mut left = HashSet::new();
    let mut right = HashSet::new();
    for line in out.lines() {
        if let Some(id) = line.strip_prefix('<') {
            left.insert(id.to_string());
        } else if let Some(id) = line.strip_prefix('>') {
            right.insert(id.to_string());
        }
    }
    (left, right)
}

fn parse_worktrees(out: &str) -> Vec<Worktree> {
    let mut list = Vec::new();
    for block in out.split("\n\n") {
        let mut w = Worktree::default();
        let mut seen = false;
        for line in block.lines() {
            let (key, value) = line.split_once(' ').unwrap_or((line, ""));
            match key {
                "worktree" => {
                    w.path = PathBuf::from(value);
                    seen = true;
                }
                // An unborn branch's HEAD is all zeros: no commit to walk.
                "HEAD" if value.bytes().any(|b| b != b'0') => w.head = Some(value.to_string()),
                "branch" => {
                    w.branch = Some(
                        value
                            .strip_prefix("refs/heads/")
                            .unwrap_or(value)
                            .to_string(),
                    )
                }
                "bare" => w.bare = true,
                "locked" => w.locked = true,
                "prunable" => w.prunable = true,
                _ => {}
            }
        }
        if seen {
            list.push(w);
        }
    }
    list
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::history::tests::{commit, run, temp_repo};
    use crate::history::{self, Refs};

    fn read_new(dir: &Path) -> (Refs, Info) {
        let refs = RefRead::whole(dir).unwrap();
        let commits = history::first_page(dir, &[], 100).unwrap().commits;
        let info = read(dir, &refs, &mut setup(dir, &refs, None), &commits, None);
        (refs.refs, info)
    }

    #[test]
    fn parses_worktree_list() {
        let out = "worktree /r\nHEAD aaa\nbranch refs/heads/main\n\n\
                   worktree /r-wt\nHEAD bbb\ndetached\nlocked reason here\n\n\
                   worktree /gone\nHEAD ccc\nbranch refs/heads/x\nprunable gitdir file points to non-existent location\n";
        let w = parse_worktrees(out);
        assert_eq!(w.len(), 3);
        assert_eq!(w[0].branch.as_deref(), Some("main"));
        assert_eq!(w[1].branch, None);
        assert!(w[1].locked && !w[1].prunable);
        assert!(w[2].prunable);
        assert_eq!(w[2].path, PathBuf::from("/gone"));
        assert!(parse_worktrees("").is_empty());

        // An unborn branch has no commit to walk.
        let unborn = format!(
            "worktree /u\nHEAD {}\nbranch refs/heads/main\n",
            "0".repeat(40)
        );
        assert_eq!(parse_worktrees(&unborn)[0].head, None);
    }

    #[test]
    fn github_web_urls() {
        let want = Some("https://github.com/oleroma/gitstat".to_string());
        assert_eq!(github_web("https://github.com/oleroma/gitstat.git"), want);
        assert_eq!(github_web("https://github.com/oleroma/gitstat/"), want);
        assert_eq!(github_web("git@github.com:oleroma/gitstat.git"), want);
        assert_eq!(github_web("ssh://git@github.com/oleroma/gitstat"), want);
        assert_eq!(github_web("https://gitlab.com/a/b"), None);
        assert_eq!(github_web("https://github.com/a/b/c"), None);
        assert_eq!(github_web("https://github.com/a/b?x=<y>"), None);
    }

    #[test]
    fn parses_left_right() {
        let (l, r) = parse_left_right("<a\n<b\n>c\n");
        assert_eq!(l.len(), 2);
        assert!(r.contains("c"));
    }

    #[test]
    fn reads_a_repo_with_worktrees_merges_and_a_remote() {
        let remote = temp_repo("info-remote");
        let mut n = 0;
        commit(&remote, "root", &mut n);
        run(&remote, &["checkout", "-q", "-b", "feature"]);
        commit(&remote, "feat", &mut n);
        run(&remote, &["checkout", "-q", "main"]);
        commit(&remote, "trunk", &mut n);
        run(
            &remote,
            &["merge", "-q", "--no-ff", "-m", "Merge feature", "feature"],
        );
        run(&remote, &["checkout", "-q", "-b", "spike"]);
        commit(&remote, "spike", &mut n);
        run(&remote, &["checkout", "-q", "main"]);

        let dir = std::env::temp_dir().join(format!("gitstat-info-clone-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        run(
            &std::env::temp_dir(),
            &[
                "clone",
                "-q",
                remote.to_str().unwrap(),
                dir.to_str().unwrap(),
            ],
        );
        commit(&dir, "local only", &mut n);
        let wt = std::env::temp_dir().join(format!("gitstat-info-wt-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&wt);
        run(
            &dir,
            &[
                "worktree",
                "add",
                "-q",
                "--detach",
                wt.to_str().unwrap(),
                "HEAD~1",
            ],
        );

        let (refs, info) = read_new(&dir);
        assert_eq!(info.checkout, Checkout::Branch("main".into()));
        assert_eq!(info.worktrees.len(), 2);
        assert_eq!(info.local_branches, 1);
        // origin/main, origin/feature and origin/spike; origin/HEAD isn't counted.
        assert_eq!(info.remote_branches, 3);
        let fates: Vec<(&str, bool, bool)> = info
            .branches
            .iter()
            .map(|b| (b.name.as_str(), b.remote && !b.local, b.merged))
            .collect();
        assert_eq!(fates, [("feature", true, true), ("spike", true, false)]);
        assert_eq!(info.default_branch.as_deref(), Some("origin/main"));
        let merge = info.last_merge.as_ref().unwrap();
        assert_eq!(merge.subject, "Merge feature");
        assert_eq!(info.unpushed.len(), 1);
        assert!(info.unpushed.contains(refs.head.as_deref().unwrap()));
        assert!(info.unpulled.is_empty());
        let tips = worktree_tips(&info.worktrees, refs.head.as_deref());
        assert_eq!(tips.len(), 1);

        for d in [&remote, &dir, &wt] {
            let _ = std::fs::remove_dir_all(d);
        }
    }

    /// What git gave no answer to is asked again, though nothing moved.
    #[test]
    fn a_call_that_timed_out_is_no_answer() {
        use crate::git::calls::stick;
        use crate::repo_graph::RepoGraph;
        let dir = temp_repo("info-stuck");
        let mut n = 0;
        commit(&dir, "root", &mut n);
        let url = "https://github.com/o/r";
        run(&dir, &["remote", "add", "origin", url]);
        run(&dir, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
        run(&dir, &["checkout", "-q", "-b", "wip"]);
        run(&dir, &["merge", "-q", "--no-ff", "-m", "merge", "main"]);
        commit(&dir, "ahead", &mut n);
        let wt = dir.join("wt");
        let args = ["worktree", "add", "-q", "--detach", wt.to_str().unwrap()];
        run(&dir, &args);
        let whole = RepoGraph::load(&dir, None, 50).unwrap().unwrap().info;
        assert!(whole.worktrees.len() == 2 && whole.web.is_some() && whole.unpushed.len() == 1);
        for stuck in ["worktree list", "remote get-url", "rev-list"] {
            stick(&dir, Some(stuck));
            let part = RepoGraph::load(&dir, None, 50).unwrap().unwrap();
            assert_ne!(part.info, whole, "{stuck}");
            stick(&dir, None);
            let next = RepoGraph::load(&dir, Some(&part), 50).unwrap();
            assert_eq!(next.map(|g| g.info), Some(whole.clone()), "{stuck}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// On Windows `git checkout Side` works with a branch `side`, which the
    /// refs then don't have by that name.
    #[test]
    fn a_worktree_on_a_branch_the_refs_dont_name_keeps_its_commit() {
        let dir = temp_repo("info-case");
        commit(&dir, "root", &mut 0);
        let wt = dir.join("wt");
        let args = ["worktree", "add", "-q", "-b", "side", wt.to_str().unwrap()];
        run(&dir, &args);
        let mut refs = RefRead::whole(&dir).unwrap();
        let before = setup(&dir, &refs, None);
        let lines = refs.lines.iter().filter(|l| l.name != "refs/heads/side");
        refs.lines = std::sync::Arc::new(lines.cloned().collect());
        assert_eq!(setup(&dir, &refs, Some(&before)), before);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn parses_branches_merging_copies_by_name() {
        let all = "refs/heads/feat\x1f100\n\
                   refs/remotes/origin/feat\x1f200\n\
                   refs/remotes/origin/HEAD\x1f300\n\
                   refs/remotes/origin/main\x1f300\n\
                   refs/heads/main\x1f290\n\
                   refs/heads/done\x1f50\n\
                   refs/remotes/upstream/team/x\x1f70\n\
                   garbage\n";
        // Only the local feat is merged; origin/feat has more, so the
        // branch isn't.
        let merged = "refs/heads/feat\nrefs/heads/done\n";
        let b = parse_branches(all, merged, Some("origin/main"));
        let names: Vec<&str> = b.iter().map(|b| b.name.as_str()).collect();
        assert_eq!(names, ["done", "feat", "team/x"]);
        assert!(b[0].merged && b[0].local && !b[0].remote);
        assert!(!b[1].merged && b[1].local && b[1].remote);
        assert_eq!(b[1].time, 200);
        assert!(!b[2].merged && b[2].remote);
        // A repo with no remote names its default branch plainly.
        let local = parse_branches(
            "refs/heads/main\x1f1\nrefs/heads/x\x1f2\n",
            "",
            Some("main"),
        );
        assert_eq!(local.len(), 1);
        assert_eq!(local[0].name, "x");
    }

    #[test]
    fn sort_facts_of_a_repo() {
        let dir = temp_repo("sort-facts");
        let mut n = 0;
        commit(&dir, "one", &mut n);
        run(&dir, &["checkout", "-q", "-b", "wip"]);
        commit(&dir, "two", &mut n);
        run(&dir, &["checkout", "-q", "main"]);
        let f = sort_facts(&dir, &RefRead::whole(&dir).unwrap());
        // `commit` dates commits 60 s apart from 1_700_000_000.
        assert_eq!(f.last_commit, 1_700_000_120);
        assert_eq!(f.unmerged, ["wip"]);
        assert_eq!(f.trunk.as_deref(), Some("main"));
        assert!(f.last_worked > 1_700_000_000, "{}", f.last_worked);
        assert_eq!(reflog_time("HEAD@{1730000000}\n"), Some(1_730_000_000));
        assert_eq!(reflog_time(""), None);
        assert_eq!(
            default_ref(None, &["refs/heads/main", "refs/heads/x"]).as_deref(),
            Some("refs/heads/main")
        );
        // A dangling origin/HEAD (default branch renamed) is passed over.
        assert_eq!(
            default_ref(
                Some("refs/remotes/origin/master\n"),
                &["refs/remotes/origin/main", "refs/heads/x"]
            )
            .as_deref(),
            Some("refs/remotes/origin/main")
        );
        assert_eq!(
            default_ref(
                Some("refs/remotes/origin/trunk"),
                &["refs/remotes/origin/trunk"]
            )
            .as_deref(),
            Some("refs/remotes/origin/trunk")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn summarize_sorts_branches_by_fate() {
        use crate::graph::PrState;
        let b = |name: &str, merged: bool, time: i64| Branch {
            name: name.into(),
            local: true,
            remote: false,
            merged,
            time,
        };
        let branches = [
            b("merged", true, 5),
            b("squashed", false, 4),
            b("review", false, 3),
            b("draft", false, 2),
            b("closed", false, 1),
            b("old", false, 0),
            b("new", false, 9),
        ];
        let s = summarize(&branches, |name| match name {
            "squashed" => Some(PrState::Merged),
            "review" | "merged" => Some(PrState::Open),
            "draft" => Some(PrState::Draft),
            "closed" => Some(PrState::Closed),
            _ => None,
        });
        let names = |v: &[Branch]| v.iter().map(|b| b.name.clone()).collect::<Vec<_>>();
        assert_eq!(names(&s.merged), ["merged", "squashed"]);
        assert_eq!(names(&s.in_review), ["review", "draft"]);
        assert_eq!(names(&s.hanging), ["old", "closed", "new"]);
        assert_eq!(s.total(), 7);
    }

    #[test]
    fn repo_without_remote_or_commits() {
        let dir = temp_repo("info-bare");
        let (_, info) = read_new(&dir);
        assert_eq!(info.checkout, Checkout::Unborn("main".into()));
        assert_eq!(info.default_branch, None);
        assert!(info.unpushed.is_empty());

        let mut n = 0;
        commit(&dir, "one", &mut n);
        let (refs, info) = read_new(&dir);
        assert_eq!(info.default_branch.as_deref(), Some("main"));
        assert_eq!(info.default_tip, refs.head);
        // No remote: nothing is "unpushed".
        assert!(info.unpushed.is_empty());
        assert_eq!(info.last_merge, None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
