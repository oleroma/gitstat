//! One read of a repo's refs, for everything that needs them: the check's
//! tips, branches and unpushed work, and then the graph. It takes one
//! `for-each-ref`; what can be read straight from a file is.
//!
//! Worktrees of one repo share the list and what was worked out from it, so
//! a commit in one of them doesn't make each of the others ask git again.

use crate::git::{self, LOCAL_TIMEOUT};
use crate::repo_config::{self, Guard};
use gitstat_core::commits::{Ref, Refs};
#[cfg(any(windows, test))]
use gitstat_core::health::Branch;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Instant, SystemTime};

const LOCAL: &str = "refs/heads/";
const REMOTE: &str = "refs/remotes/";
/// At most this many refs or commits are named in one git call: Windows
/// caps a command line at 32,767 characters.
const MAX_NAMED: usize = 100;

/// One ref.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Line {
    /// The full refname.
    pub name: String,
    pub id: String,
    /// The object an annotated tag points at, else `id`.
    pub target: String,
    /// `target`'s commit time, Unix seconds. `None` when it isn't a commit.
    pub time: Option<i64>,
    /// What a symbolic ref such as `origin/HEAD` points at.
    pub(crate) symref: String,
    /// The branch's upstream, as a full refname.
    pub(crate) upstream: String,
}

/// A repo's refs and HEAD at one moment.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RefRead {
    /// Every ref but the stash and those a worktree has of its own, by name.
    pub lines: Arc<Vec<Line>>,
    /// The branches, tags and HEAD, as the graph takes them.
    pub refs: Refs,
    /// The default branch's full refname, when known.
    #[cfg(any(windows, test))]
    pub default: Option<String>,
    /// Every branch but the default one, and whether it is merged there.
    #[cfg(any(windows, test))]
    pub branches: Vec<Branch>,
    /// An object is missing, so only names and ids could be read.
    pub(crate) partial: bool,
}

impl RefRead {
    /// Reads `repo`'s refs as they are at `since` or later.
    pub fn read(repo: &Path, since: Instant) -> Result<RefRead, String> {
        // The list may come from another worktree, whose config can differ.
        let guard = repo_config::guard(repo);
        if let Guard::Blocked(_) | Guard::Unread(_) = guard {
            return Err(guard.warning().unwrap_or_default());
        }
        let family = family(repo);
        let mut list = family.list(repo, since)?;
        let head_read = Instant::now();
        let (mut head, mut head_branch) = head(repo, &list.lines);
        // On a branch the shared list doesn't have yet.
        if head.is_none() && list.started < head_read {
            list = family.list(repo, head_read)?;
            (head, head_branch) = self::head(repo, &list.lines);
        }
        // Checked out in another letter case than the ref has, which Windows
        // allows: only git, through the file system, says where it is.
        if head.is_none() && head_branch.is_some() {
            head = verified_head(repo);
        }
        let mut refs = graph_refs(&list.lines);
        refs.head = head;
        refs.head_branch = head_branch;
        #[cfg(any(windows, test))]
        let default = default_ref(&list.lines);
        Ok(RefRead {
            #[cfg(any(windows, test))]
            branches: family.branches(repo, &list.lines, default.as_deref()),
            #[cfg(any(windows, test))]
            default,
            lines: list.lines,
            refs,
            partial: list.partial,
        })
    }

    /// Like [`RefRead::read`], but an error when an object is missing.
    #[cfg(any(windows, test))]
    pub fn whole(repo: &Path) -> Result<RefRead, String> {
        let read = Self::read(repo, Instant::now())?;
        if read.partial {
            return Err("a branch's commit is missing".to_string());
        }
        Ok(read)
    }

    /// The local and remote-tracking branches.
    pub fn branch_lines(&self) -> impl Iterator<Item = &Line> {
        branch_lines(&self.lines)
    }

    /// The commit the ref called `name` points at.
    pub fn tip(&self, name: &str) -> Option<&str> {
        self.line(name).map(|l| l.target.as_str())
    }

    /// git lists refs by name.
    fn line(&self, name: &str) -> Option<&Line> {
        find(&self.lines, name)
    }

    /// The checked-out branch's upstream, by full refname, and its commit.
    pub fn upstream(&self) -> Option<(&str, &str)> {
        let branch = self.refs.head_branch.as_ref()?;
        let name = &self.line(&format!("{LOCAL}{branch}"))?.upstream;
        Some((name.as_str(), self.tip(name)?))
    }

    /// The commits the remote branches point at.
    pub fn remote_tips(&self) -> impl Iterator<Item = &str> {
        self.lines
            .iter()
            .filter(|l| l.name.starts_with(REMOTE))
            .map(|l| l.id.as_str())
    }

    /// The newest commit on any branch, Unix seconds.
    pub fn last_commit(&self) -> i64 {
        branch_lines(&self.lines)
            .chain(self.lines.iter().filter(|l| !l.symref.is_empty()))
            .filter_map(|l| l.time)
            .max()
            .unwrap_or(0)
    }

    /// Local branches other than the checked-out one with commits that no
    /// remote has: ahead of their upstream, or with no upstream and commits
    /// on no remote branch. A branch whose upstream is gone (deleted after a
    /// merge) is left out, and a repo with no remote branches has none, as
    /// it already shows as having no upstream. When git can't say, the last
    /// good answer, or `None` before the first.
    pub fn unpushed(&self, repo: &Path) -> Option<Vec<(String, u32)>> {
        type Counts = Vec<(String, u32)>;
        static LAST: OnceLock<Mutex<HashMap<PathBuf, Counts>>> = OnceLock::new();
        let last = LAST.get_or_init(Default::default);
        if !branch_lines(&self.lines).any(|l| l.name.starts_with(REMOTE)) {
            return Some(Vec::new());
        }
        let found = family(repo).unpushed(repo, &self.lines, self.refs.head_branch.as_deref());
        let mut last = last.lock().ok()?;
        match found {
            Some(found) => {
                last.insert(repo.to_path_buf(), found.clone());
                Some(found)
            }
            None => last.get(repo).cloned(),
        }
    }
}

fn branch_lines(lines: &[Line]) -> impl Iterator<Item = &Line> {
    lines.iter().filter(|l| {
        (l.name.starts_with(LOCAL) || l.name.starts_with(REMOTE)) && !l.name.ends_with("/HEAD")
    })
}

fn find<'a>(lines: &'a [Line], name: &str) -> Option<&'a Line> {
    let at = lines.binary_search_by(|l| l.name.as_str().cmp(name)).ok()?;
    Some(&lines[at])
}

/// The branches and tags, each by the commit it leads to.
pub(crate) fn graph_refs(lines: &[Line]) -> Refs {
    let mut refs = Refs::default();
    for line in lines {
        if let Some(r) = as_ref(&line.name) {
            refs.insert(&line.target, r);
        }
    }
    refs
}

fn as_ref(name: &str) -> Option<Ref> {
    if let Some(n) = name.strip_prefix(LOCAL) {
        Some(Ref::Local(n.to_string()))
    } else if let Some(n) = name.strip_prefix(REMOTE) {
        // `origin/HEAD` only repeats the default branch.
        (!n.ends_with("/HEAD")).then(|| Ref::Remote(n.to_string()))
    } else {
        name.strip_prefix("refs/tags/")
            .map(|n| Ref::Tag(n.to_string()))
    }
}

/// The default branch's full refname: what `origin/HEAD` points at, else
/// the first of the usual names there is.
#[cfg(any(windows, test))]
fn default_ref(lines: &[Line]) -> Option<String> {
    let names: Vec<&str> = lines
        .iter()
        .map(|l| l.name.as_str())
        .filter(|n| n.starts_with(LOCAL) || n.starts_with(REMOTE))
        .collect();
    let origin_head = find(lines, "refs/remotes/origin/HEAD").map(|l| l.symref.as_str());
    crate::repo_info::default_ref(origin_head, &names)
}

/// HEAD's commit and branch, from its file. Asks git where that file
/// doesn't say: a reftable repo, a HEAD that is a link or names another
/// kind of ref.
fn head(repo: &Path, lines: &[Line]) -> (Option<String>, Option<String>) {
    if let Some((git_dir, _)) = git::quick_git_dirs(repo) {
        let file = git_dir.join("HEAD");
        let plain = std::fs::symlink_metadata(&file).is_ok_and(|m| m.is_file());
        let text = plain
            .then(|| std::fs::read_to_string(&file).ok())
            .flatten()
            .unwrap_or_default();
        let text = text.trim_end();
        if let Some(branch) = text
            .strip_prefix("ref: refs/heads/")
            .filter(|b| *b != ".invalid")
        {
            let tip = find(lines, &format!("{LOCAL}{branch}")).map(|l| l.id.clone());
            return (tip, Some(branch.to_string()));
        }
        if text.len() >= 40 && text.bytes().all(|b| b.is_ascii_hexdigit()) {
            return (Some(text.to_string()), None);
        }
    }
    let branch = text(repo, &["symbolic-ref", "-q", "--short", "HEAD"]);
    (verified_head(repo), branch.filter(|b| !b.is_empty()))
}

/// The commit git finds HEAD at; `None` on a branch with no commits.
fn verified_head(repo: &Path) -> Option<String> {
    text(repo, &["rev-parse", "-q", "--verify", "HEAD^{commit}"]).filter(|id| !id.is_empty())
}

/// What git printed, without the last line end; `None` when it failed.
fn text(repo: &Path, args: &[&str]) -> Option<String> {
    let out = git::git(repo, args, LOCAL_TIMEOUT).ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    out.status.success().then(|| text.trim_end().to_string())
}

/// The repos that share one common dir: a repo and its linked worktrees.
#[derive(Default)]
struct Family {
    /// Held while git reads a list, so the others wait for it rather than
    /// each reading their own.
    lists: Mutex<Lists>,
    facts: Mutex<Facts>,
}

#[derive(Default)]
struct Lists {
    last: Option<List>,
    /// When the last read that git gave no answer to began, and why. Whoever
    /// waited for it takes that as the answer: on a drive that hangs, asking
    /// one after another would hold every check up for minutes.
    failed: Option<(Instant, String)>,
}

#[derive(Clone)]
struct List {
    /// When the read began: it shows every change made before.
    started: Instant,
    lines: Arc<Vec<Line>>,
    partial: bool,
}

/// What git worked out from the commits the refs point at. Commits never
/// change, so an answer holds as long as both its ends do.
#[derive(Default)]
struct Facts {
    /// The `shallow` file's time: deepening a shallow clone adds history.
    shallow: Option<SystemTime>,
    /// The default branch's commit that `merged` is about.
    trunk: String,
    /// Whether a branch's commit is merged there.
    merged: HashMap<String, bool>,
    /// The remote branches that `never_pushed` is about.
    remotes: Vec<Line>,
    /// How many commits of a branch's that no remote branch has.
    never_pushed: HashMap<String, u32>,
    /// How many commits a branch's has that its upstream's hasn't.
    ahead: HashMap<(String, String), u32>,
}

fn family(repo: &Path) -> Arc<Family> {
    static FAMILIES: OnceLock<Mutex<HashMap<PathBuf, Arc<Family>>>> = OnceLock::new();
    let dir = common_dir(repo).unwrap_or_else(|| repo.to_path_buf());
    let dir = dir.canonicalize().unwrap_or(dir);
    let mut families = match FAMILIES.get_or_init(Default::default).lock() {
        Ok(f) => f,
        Err(poisoned) => poisoned.into_inner(),
    };
    families.entry(dir).or_default().clone()
}

/// Drops all that is kept of `repo`, for tests that compare it with git.
#[cfg(test)]
pub fn forget(repo: &Path) {
    let family = family(repo);
    *family.lists.lock().unwrap() = Lists::default();
    *family.facts.lock().unwrap() = Facts::default();
}

fn common_dir(repo: &Path) -> Option<PathBuf> {
    git::quick_git_dirs(repo).map(|(_, common)| common)
}

impl Family {
    fn list(&self, repo: &Path, since: Instant) -> Result<List, String> {
        let mut lists = match self.lists.lock() {
            Ok(lists) => lists,
            Err(poisoned) => poisoned.into_inner(),
        };
        if let Some(list) = lists.last.as_ref().filter(|l| l.started >= since) {
            return Ok(list.clone());
        }
        if let Some((_, why)) = lists.failed.as_ref().filter(|(at, _)| *at >= since) {
            return Err(why.clone());
        }
        let started = Instant::now();
        // One missing object fails the whole read when it asks for dates.
        let read = match list(repo, FULL) {
            Ok(Ok(lines)) => Ok(Ok((lines, false))),
            Ok(Err(_)) => list(repo, PLAIN).map(|r| r.map(|lines| (lines, true))),
            Err(e) => Err(e),
        };
        let (mut lines, partial) = match read {
            Ok(answer) => answer?,
            Err(e) => {
                lists.failed = Some((started, e.clone()));
                return Err(e);
            }
        };
        lines.retain(|l| !is_private(&l.name));
        // Unmoved, they stay the one copy the others hold too.
        let lines = match lists.last.as_ref() {
            Some(l) if *l.lines == lines => l.lines.clone(),
            _ => Arc::new(lines),
        };
        let list = List {
            started,
            lines,
            partial,
        };
        lists.last = Some(list.clone());
        Ok(list)
    }

    fn facts(&self, repo: &Path) -> Option<std::sync::MutexGuard<'_, Facts>> {
        let mut facts = self.facts.lock().ok()?;
        let shallow = common_dir(repo)
            .and_then(|d| std::fs::metadata(d.join("shallow")).ok())
            .and_then(|m| m.modified().ok());
        if facts.shallow != shallow {
            *facts = Facts {
                shallow,
                ..Default::default()
            };
        }
        Some(facts)
    }

    /// Every branch by name, with which are merged into `default`. git is
    /// asked only about commits it wasn't asked about before.
    #[cfg(any(windows, test))]
    fn branches(&self, repo: &Path, lines: &[Line], default: Option<&str>) -> Vec<Branch> {
        let short = default.map(|d| {
            d.strip_prefix(REMOTE)
                .or_else(|| d.strip_prefix(LOCAL))
                .unwrap_or(d)
        });
        let mut merged = String::new();
        if let Some(trunk) = default.and_then(|d| find(lines, d)).map(|l| l.id.as_str())
            && let Some(mut facts) = self.facts(repo)
        {
            let own = short.map(|s| s.split_once('/').map_or(s, |(_, n)| n));
            let asked: Vec<&Line> = branch_lines(lines)
                .filter(|l| own != Some(short_name(&l.name)))
                .collect();
            facts.ask_merged(repo, trunk, &asked);
            for line in asked {
                if facts.merged.get(&line.id) == Some(&true) {
                    merged.push_str(&line.name);
                    merged.push('\n');
                }
            }
        }
        let all: String = lines
            .iter()
            .filter(|l| l.name.starts_with(LOCAL) || l.name.starts_with(REMOTE))
            .map(|l| format!("{}\x1f{}\n", l.name, l.time.unwrap_or(0)))
            .collect();
        crate::repo_info::parse_branches(&all, &merged, short)
    }

    fn unpushed(
        &self,
        repo: &Path,
        lines: &[Line],
        head_branch: Option<&str>,
    ) -> Option<Vec<(String, u32)>> {
        let mut facts = self.facts(repo)?;
        let locals: Vec<&Line> = lines.iter().filter(|l| l.name.starts_with(LOCAL)).collect();
        let others = || {
            locals
                .iter()
                .copied()
                .filter(|l| l.name.strip_prefix(LOCAL) != head_branch)
        };
        let new: Vec<&Line> = others().filter(|l| l.upstream.is_empty()).collect();
        facts.count_never_pushed(repo, lines, &locals, &new)?;
        // One whose upstream is where it is, or gone, has nothing to push.
        let tracked: Vec<(&Line, String)> = others()
            .filter(|l| !l.upstream.is_empty())
            .filter_map(|l| Some((l, find(lines, &l.upstream)?.id.clone())))
            .filter(|(l, upstream)| l.id != *upstream)
            .collect();
        facts.count_ahead(repo, lines, &tracked)?;
        let counts = others().filter_map(|l| {
            let count = if l.upstream.is_empty() {
                facts.never_pushed.get(&l.id).copied()
            } else {
                let upstream = &find(lines, &l.upstream)?.id;
                facts.ahead.get(&(l.id.clone(), upstream.clone())).copied()
            };
            let name = l.name.strip_prefix(LOCAL)?;
            Some((name.to_string(), count.filter(|&n| n > 0)?))
        });
        Some(counts.collect())
    }
}

impl Facts {
    #[cfg(any(windows, test))]
    fn ask_merged(&mut self, repo: &Path, trunk: &str, lines: &[&Line]) {
        if self.trunk != trunk {
            self.trunk = trunk.to_string();
            self.merged.clear();
        }
        let ids: HashSet<&str> = lines.iter().map(|l| l.id.as_str()).collect();
        self.merged.retain(|id, _| ids.contains(id.as_str()));
        self.merged.insert(trunk.to_string(), true);
        let new: Vec<&&Line> = lines
            .iter()
            .filter(|l| !self.merged.contains_key(&l.id))
            .collect();
        if new.is_empty() {
            return;
        }
        let into = format!("--merged={trunk}");
        let format = "--format=%(refname)%1f%(objectname)";
        let mut args = vec!["for-each-ref", format, into.as_str()];
        if new.len() <= MAX_NAMED {
            args.extend(new.iter().map(|l| l.name.as_str()));
        } else {
            args.extend([LOCAL, REMOTE]);
        }
        let Some(out) = text(repo, &args) else {
            return;
        };
        self.merged.extend(merged_ids(&out, &new));
    }

    /// One walk of everything no remote has, counted from each branch.
    fn count_never_pushed(
        &mut self,
        repo: &Path,
        lines: &[Line],
        locals: &[&Line],
        branches: &[&Line],
    ) -> Option<()> {
        let remotes = || lines.iter().filter(|l| l.name.starts_with(REMOTE));
        if !remotes().eq(self.remotes.iter()) {
            self.remotes = remotes().cloned().collect();
            self.never_pushed.clear();
        }
        let ids: HashSet<&str> = locals.iter().map(|l| l.id.as_str()).collect();
        self.never_pushed.retain(|id, _| ids.contains(id.as_str()));
        let mut new: Vec<&str> = branches.iter().map(|l| l.id.as_str()).collect();
        new.sort_unstable();
        new.dedup();
        new.retain(|id| !self.never_pushed.contains_key(*id));
        // Right on a remote branch: nothing of its own.
        let pushed: HashSet<&str> = self.remotes.iter().map(|l| l.id.as_str()).collect();
        let (on_remote, new): (Vec<&str>, Vec<&str>) =
            new.into_iter().partition(|id| pushed.contains(id));
        let mut found: Vec<(String, u32)> =
            on_remote.iter().map(|id| (id.to_string(), 0)).collect();
        for tips in new.chunks(MAX_NAMED) {
            let args = [
                &["rev-list", "--parents"],
                tips,
                &["--not", "--remotes", "--"],
            ]
            .concat();
            let out = text(repo, &args)?;
            let parents = parents(&out);
            found.extend(tips.iter().map(|t| (t.to_string(), reachable(t, &parents))));
        }
        self.never_pushed.extend(found);
        Some(())
    }

    fn count_ahead(
        &mut self,
        repo: &Path,
        lines: &[Line],
        tracked: &[(&Line, String)],
    ) -> Option<()> {
        // Other worktrees ask about other branches, so what is kept is
        // whatever both ends still have a ref for.
        let ids: HashSet<&str> = lines.iter().map(|l| l.id.as_str()).collect();
        self.ahead
            .retain(|(a, b), _| ids.contains(a.as_str()) && ids.contains(b.as_str()));
        let new: Vec<&(&Line, String)> = tracked
            .iter()
            .filter(|(l, up)| !self.ahead.contains_key(&(l.id.clone(), up.clone())))
            .collect();
        for some in new.chunks(MAX_NAMED) {
            let format = "--format=%(refname)%1f%(objectname)%1f%(upstream:track)";
            let mut args = vec!["for-each-ref", format];
            args.extend(some.iter().map(|(l, _)| l.name.as_str()));
            let out = text(repo, &args)?;
            let ahead: HashMap<(&str, &str), u32> = out.lines().filter_map(parse_track).collect();
            for (line, upstream) in some {
                // Gone or moved since the list was read.
                let Some(&n) = ahead.get(&(line.name.as_str(), line.id.as_str())) else {
                    continue;
                };
                self.ahead.insert((line.id.clone(), upstream.clone()), n);
            }
        }
        Some(())
    }
}

/// A branch's name without `refs/heads/` or its remote.
#[cfg(any(windows, test))]
fn short_name(refname: &str) -> &str {
    match refname.strip_prefix(REMOTE) {
        Some(n) => n.split_once('/').map_or(n, |(_, n)| n),
        None => refname.strip_prefix(LOCAL).unwrap_or(refname),
    }
}

/// Whether the commit of each of `asked` is merged, from the names and ids of
/// the merged branches git found a moment later. One branch still on a commit
/// answers for all that were on it: another may have moved off meanwhile. One
/// that moved but is merged says nothing of where it was.
#[cfg(any(windows, test))]
fn merged_ids(out: &str, asked: &[&&Line]) -> HashMap<String, bool> {
    let found: HashMap<&str, &str> = out.lines().filter_map(|l| l.split_once('\x1f')).collect();
    let mut merged = HashMap::new();
    for line in asked {
        match found.get(line.name.as_str()) {
            Some(id) if *id == line.id => {
                merged.insert(line.id.clone(), true);
            }
            Some(_) => {}
            None => {
                merged.entry(line.id.clone()).or_insert(false);
            }
        }
    }
    merged
}

/// A branch's name and commit, and how far ahead it is: `[ahead 2, behind 1]`,
/// `[behind 4]`, `[gone]` or nothing.
fn parse_track(line: &str) -> Option<((&str, &str), u32)> {
    let (name, rest) = line.split_once('\x1f')?;
    let (id, track) = rest.split_once('\x1f')?;
    let ahead = track
        .trim_matches(['[', ']'])
        .split(',')
        .find_map(|part| part.trim().strip_prefix("ahead ")?.parse().ok());
    Some(((name, id), ahead.unwrap_or(0)))
}

/// `rev-list --parents` lines, by commit.
fn parents(out: &str) -> HashMap<&str, Vec<&str>> {
    out.lines()
        .filter_map(|line| {
            let mut ids = line.split(' ');
            Some((ids.next()?, ids.collect()))
        })
        .collect()
}

/// How many of the listed commits `tip` reaches, itself included. What
/// isn't listed leads only to more that isn't.
fn reachable(tip: &str, parents: &HashMap<&str, Vec<&str>>) -> u32 {
    let mut seen = HashSet::new();
    let mut stack = vec![tip];
    while let Some(id) = stack.pop() {
        if let Some(up) = parents.get(id)
            && seen.insert(id)
        {
            stack.extend(up);
        }
    }
    seen.len() as u32
}

/// Name, id, target, commit time (the tagged commit's, then the ref's own),
/// symref and upstream.
const FULL: &str = "--format=%(refname)%1f%(objectname)%1f%(*objectname)%1f\
%(*committerdate:unix)%(committerdate:unix)%1f%(symref)%1f%(upstream)";
/// What git can say without opening an object.
const PLAIN: &str = "--format=%(refname)%1f%(objectname)%1f%1f%1f%(symref)%1f%(upstream)";

/// What git says to a read of the refs: the lines, or why it can't. An error
/// when it says nothing: it timed out or didn't start.
type Answer = Result<Vec<Line>, String>;

fn list(repo: &Path, format: &str) -> Result<Answer, String> {
    let out = git::git(repo, &["for-each-ref", format], LOCAL_TIMEOUT)?;
    if !out.status.success() {
        return Ok(Err(String::from_utf8_lossy(&out.stderr).trim().to_string()));
    }
    Ok(Ok(parse(&String::from_utf8_lossy(&out.stdout))))
}

fn parse(out: &str) -> Vec<Line> {
    let mut lines: Vec<Line> = out
        .lines()
        .filter_map(|line| {
            let mut f = line.split('\x1f');
            let (name, id, peeled) = (f.next()?, f.next()?, f.next()?);
            Some(Line {
                name: name.to_string(),
                id: id.to_string(),
                target: if peeled.is_empty() { id } else { peeled }.to_string(),
                time: f.next()?.parse().ok(),
                symref: f.next()?.to_string(),
                upstream: f.next()?.to_string(),
            })
        })
        .collect();
    // They come sorted; `find` relies on it.
    lines.sort_by(|a, b| a.name.cmp(&b.name));
    lines
}

/// The stash, whose log is read instead, and refs each worktree has its own
/// of, which a shared list can't hold.
fn is_private(name: &str) -> bool {
    name == "refs/stash"
        || ["refs/bisect/", "refs/worktree/", "refs/rewritten/"]
            .iter()
            .any(|p| name.starts_with(p))
}

/// Whether the repo keeps its refs and logs in a table only git can read.
#[cfg(any(windows, test))]
pub fn is_reftable(common_dir: &Path) -> bool {
    common_dir.join("reftable").is_dir()
}

/// When HEAD last moved, Unix seconds, from the last line of its log; 0
/// when unknown.
#[cfg(any(windows, test))]
pub fn last_worked(repo: &Path, read: &RefRead) -> i64 {
    // An unborn branch's log is another branch's.
    if read.refs.head.is_none() {
        return 0;
    }
    let Some((git_dir, common_dir)) = git::quick_git_dirs(repo) else {
        return 0;
    };
    if is_reftable(&common_dir) {
        return crate::repo_info::git_last_worked(repo);
    }
    last_line(&git_dir.join("logs").join("HEAD"))
        .and_then(|line| reflog_time(&line))
        .unwrap_or(0)
}

/// `<old> <new> <name> <mail> 1730000000 +0200\t<what>`.
#[cfg(any(windows, test))]
fn reflog_time(line: &str) -> Option<i64> {
    let who = line.split('\t').next()?;
    who.rsplit(' ').nth(1)?.parse().ok()
}

/// A file's last line that isn't empty, without reading all of a long file.
#[cfg(any(windows, test))]
fn last_line(file: &Path) -> Option<String> {
    use std::io::{Read, Seek, SeekFrom};
    let mut file = std::fs::File::open(file).ok()?;
    let len = file.metadata().ok()?.len();
    let mut back = 4096;
    loop {
        let from = len.saturating_sub(back);
        file.seek(SeekFrom::Start(from)).ok()?;
        let mut bytes = Vec::new();
        file.by_ref().read_to_end(&mut bytes).ok()?;
        let text = bytes.trim_ascii_end();
        let line = text.iter().rposition(|&b| b == b'\n').map(|at| at + 1);
        // The whole line is in what was read.
        if line.is_some() || from == 0 {
            let line = &text[line.unwrap_or(0)..];
            return (!line.is_empty()).then(|| String::from_utf8_lossy(line).into_owned());
        }
        back *= 8;
    }
}

/// The reads checks have made and the graph hasn't taken yet.
#[cfg(any(windows, test))]
fn handed() -> &'static Mutex<HashMap<PathBuf, RefRead>> {
    static HANDED: OnceLock<Mutex<HashMap<PathBuf, RefRead>>> = OnceLock::new();
    HANDED.get_or_init(Default::default)
}

/// Leaves a check's read for the graph load that follows it.
#[cfg(any(windows, test))]
pub fn hand_over(repo: &Path, read: Option<RefRead>) {
    let Ok(mut handed) = handed().lock() else {
        return;
    };
    match read.filter(|r| !r.partial) {
        Some(read) => handed.insert(repo.to_path_buf(), read),
        None => handed.remove(repo),
    };
}

/// The last check's read, once: a load with no check before it (history
/// moved under a page) must see the refs as they are now.
#[cfg(any(windows, test))]
pub fn take(repo: &Path) -> Option<RefRead> {
    handed().lock().ok()?.remove(repo)
}

#[cfg(test)]
mod tests;
