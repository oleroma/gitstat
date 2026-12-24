//! A repo's commit history, read page by page for the timeline graph.
//!
//! A page is `git log --all --date-order` from where the last one ended, so
//! every commit comes after all its children: the order `graph::Layout`
//! needs. Pages are checked by hash rather than trusted by position: the
//! next page re-reads the last commit already loaded, and if it isn't the
//! first one back (history moved underneath us), the caller starts over.
//!
//! Refs are read apart from the walk and looked up by hash when drawing: a
//! loaded commit never changes, but a branch moves on every commit.
//!
//! Stashes are left out of the walk (a stash is two or three commits of
//! index and untracked files that would clutter the graph) and read
//! separately, to hang off the commit each one was made on.

use crate::git;
use crate::repo_refs::RefRead;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::Path;

/// Commits per page.
#[cfg_attr(not(windows), allow(dead_code))]
pub const PAGE_SIZE: usize = 300;

/// Field and record separators in `git log` output. Neither can appear in a
/// ref name, a hash or a date, and real subjects don't use them.
const FS: char = '\x1f';
const RS: char = '\x1e';
/// The subject last: a subject that holds a separator then spoils no other field. Before
/// it, what [`Who::of`] goes by.
const LOG_FORMAT: &str = "--format=%H%x1f%P%x1f%an%x1f%ae%x1f%at%x1f\
     %(trailers:key=Claude-Session,valueonly,separator=%x2c)%x1f\
     %(trailers:key=Co-Authored-By,valueonly,separator=%x2c)%x1f%s%x1e";

pub use gitstat_core::commits::{Commit, Ref, Refs};
use gitstat_core::who::{Who, first_session};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stash {
    pub id: String,
    /// The commit the stash was made on.
    pub base: String,
    /// `stash@{0}`.
    pub name: String,
    pub time: i64,
    pub subject: String,
}

/// One page of history, newest first.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Page {
    pub commits: Vec<Commit>,
    /// Fewer than a full page came back: this is the end of history.
    pub end: bool,
}

/// Why the next page couldn't be read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PageError {
    /// The history changed since the earlier pages: reload from the top.
    Moved,
    Git(String),
}

#[cfg(test)]
pub fn first_page(repo: &Path, tips: &[String], n: usize) -> Result<Page, String> {
    first_page_dated(repo, tips, n).map(|(page, _)| page)
}

/// The first page. `tips` are extra starting points `--all` misses, such
/// as the HEADs of other worktrees. Also each commit's commit time.
pub fn first_page_dated(
    repo: &Path,
    tips: &[String],
    n: usize,
) -> Result<(Page, HashMap<String, i64>), String> {
    let (commits, dates) = log(repo, tips, 0, n)?;
    let page = Page {
        end: commits.len() < n,
        commits,
    };
    Ok((page, dates))
}

/// The page after `loaded` commits, the last of which was `last`.
pub fn next_page(
    repo: &Path,
    tips: &[String],
    loaded: usize,
    last: &str,
    n: usize,
) -> Result<Page, PageError> {
    let skip = loaded.saturating_sub(1);
    let (mut commits, _) = log(repo, tips, skip, n + 1).map_err(PageError::Git)?;
    if commits.first().map(|c| c.id.as_str()) != Some(last) {
        return Err(PageError::Moved);
    }
    commits.remove(0);
    Ok(Page {
        end: commits.len() < n,
        commits,
    })
}

/// Splices a fresh first page onto history already loaded, given the refs
/// it was loaded with (`old`) and the refs now (`new`). Returns the commits
/// that are new, newest first, or `None` when they can't simply go on top
/// and everything has to be reloaded:
///
/// - the fresh page no longer reaches the newest loaded commit, or reaches
///   it in another order (a rebase, a force push, a fetched branch with
///   commits dated among the loaded ones);
/// - a ref moved to, or away from, somewhere the fresh page doesn't show
///   (a fetched branch dated older than the page, a deleted, rebased or
///   reset branch whose commits sat deeper), since the loaded pages below
///   may be stale;
/// - a new commit's parent is neither new nor loaded (new commits dated
///   older than the page, or a branch off history not loaded yet).
pub fn new_since(fresh: &Page, loaded: &[Commit], old: &Refs, new: &Refs) -> Option<Vec<Commit>> {
    let Some(newest) = loaded.first() else {
        return Some(fresh.commits.clone());
    };
    let at = fresh.commits.iter().position(|c| c.id == newest.id)?;
    // The overlap must be in the same order too: a commit that is new but
    // older than the newest loaded one (a branch fetched with old commits)
    // would land in the middle of loaded history.
    let overlap = fresh.commits[at..].iter().zip(loaded);
    if overlap.into_iter().any(|(a, b)| a.id != b.id) {
        return None;
    }
    // A moved ref is only safe where the fresh page can vouch for both
    // ends: the commit it left may have been all that kept deeper loaded
    // commits walked.
    let in_page = |id: &str| fresh.commits.iter().any(|c| c.id == id);
    let vouched = |(from, to): (Option<&str>, Option<&str>)| {
        from.is_none_or(in_page) && to.is_none_or(in_page)
    };
    if !old.moved(new).all(vouched) {
        return None;
    }
    let added = &fresh.commits[..at];
    if !added.is_empty() {
        let known: HashSet<&str> = added.iter().chain(loaded).map(|c| c.id.as_str()).collect();
        if added
            .iter()
            .flat_map(|c| &c.parents)
            .any(|p| !known.contains(p.as_str()))
        {
            return None;
        }
    }
    Some(added.to_vec())
}

#[cfg(test)]
pub fn refs(repo: &Path) -> Result<Refs, String> {
    RefRead::whole(repo).map(|r| r.refs)
}

/// The commits new since `old`, newest first, when they simply go on top of
/// `loaded`, as [`new_since`] says of a whole page; else `None`, and the page
/// is read as usual. git walks only the new ones, so this costs the same in
/// a repo of any size. `dates` are the commit times of `old`'s tips, and
/// gain those of the new ones.
pub fn grown(
    repo: &Path,
    (old, new): (&Tips, &Tips),
    loaded: &[Commit],
    dates: &mut HashMap<String, i64>,
    page: usize,
) -> Option<Vec<Commit>> {
    let newest = loaded.first()?.id.as_str();
    let (was, now) = (old.ids(), new.ids());
    let fresh: Vec<&str> = now.difference(&was).copied().collect();
    let (added, times) = if fresh.is_empty() {
        Default::default()
    } else {
        read_added(repo, &fresh, old, new, page)?
    };
    let known: HashMap<&str, &Commit> = added
        .iter()
        .chain(loaded)
        .map(|c| (c.id.as_str(), c))
        .collect();
    // Every tip is one of these, and none was loaded already: else a ref
    // moved after the refs were read.
    if known.len() != added.len() + loaded.len() || !fresh.iter().all(|t| known.contains_key(t)) {
        return None;
    }
    let parents: HashSet<&str> = added
        .iter()
        .flat_map(|c| &c.parents)
        .map(String::as_str)
        .collect();
    if !parents.iter().all(|p| known.contains_key(p)) {
        return None;
    }
    // A tip that is gone must still be reached, or loaded commits went too.
    let gone: Vec<&str> = was.difference(&now).copied().collect();
    if !gone.iter().all(|t| parents.contains(t)) {
        let reached = reached(&now, &known);
        if !gone.iter().all(|t| reached.contains(t)) {
            return None;
        }
    }
    // By date they all come before the loaded ones. Of those only a tip
    // with no new commit on it could come first.
    if let Some(oldest) = times.values().min() {
        let before = |id: &str| dates.get(id).is_some_and(|d| d < oldest);
        let on_top = dates.get(newest).is_some_and(|d| d <= oldest)
            && was.contains(newest)
            && was.iter().all(|t| parents.contains(t) || before(t));
        if !on_top {
            return None;
        }
    }
    dates.extend(times);
    Some(added)
}

/// `git log` of what `fresh` reaches and `old` doesn't, with commit times.
/// `None` for a page or more, or when git fails.
fn read_added(
    repo: &Path,
    fresh: &[&str],
    old: &Tips,
    new: &Tips,
    page: usize,
) -> Option<(Vec<Commit>, HashMap<String, i64>)> {
    /// More ids than this don't fit a command line on Windows.
    const MAX_IDS: usize = 500;
    // Tags and remote branches that haven't moved needn't be spelled out.
    let same = |kind: &str| old.lines(kind).eq(new.lines(kind));
    let (tags, remotes) = (same("refs/tags/"), same("refs/remotes/"));
    let mut known: Vec<&str> = old.ids_but(|name| {
        (tags && name.starts_with("refs/tags/")) || (remotes && name.starts_with("refs/remotes/"))
    });
    known.sort_unstable();
    if known.len() + fresh.len() > MAX_IDS {
        return None;
    }
    let format = dated_format();
    let max = format!("--max-count={page}");
    let mut args = vec!["log", "--no-color", "--date-order", &format, &max];
    args.extend(fresh);
    args.push("--not");
    args.extend(known);
    args.extend(tags.then_some("--tags"));
    args.extend(remotes.then_some("--remotes"));
    args.push("--");
    // An old tip may be gone since, and a partial clone would ask its remote for it.
    let out = git::git_offline(repo, &args, git::LOCAL_TIMEOUT).ok()?;
    let (commits, times) = parse_dated(&String::from_utf8_lossy(&out.stdout));
    (out.status.success() && commits.len() < page).then_some((commits, times))
}

/// Everything `tips` lead to among the commits in `known`, the first ones
/// past them included.
fn reached<'a>(tips: &HashSet<&'a str>, known: &HashMap<&str, &'a Commit>) -> HashSet<&'a str> {
    let mut seen: HashSet<&str> = HashSet::new();
    let mut stack: Vec<&str> = tips.iter().copied().collect();
    while let Some(id) = stack.pop() {
        if seen.insert(id)
            && let Some(c) = known.get(id)
        {
            stack.extend(c.parents.iter().map(String::as_str));
        }
    }
    seen
}

/// Where a walk of a repo's history starts: its refs, HEAD, and the other
/// worktrees' HEADs.
pub struct Tips<'a> {
    pub refs: &'a RefRead,
    pub worktrees: &'a [String],
}

impl Tips<'_> {
    fn ids(&self) -> HashSet<&str> {
        self.ids_but(|_| false).into_iter().collect()
    }

    /// The tips, without those of the refs `skip` names. A tag on a file or
    /// a folder leads to no commit.
    fn ids_but(&self, skip: impl Fn(&str) -> bool) -> Vec<&str> {
        let refs = self.refs.lines.iter();
        let ids: HashSet<&str> = refs
            .filter(|l| l.time.is_some() && !skip(&l.name))
            .map(|l| l.target.as_str())
            .chain(self.refs.refs.head.as_deref())
            .chain(self.worktrees.iter().map(String::as_str))
            .collect();
        ids.into_iter().collect()
    }

    fn lines(&self, kind: &str) -> impl Iterator<Item = &crate::repo_refs::Line> {
        self.refs
            .lines
            .iter()
            .filter(move |l| l.name.starts_with(kind))
    }

    /// The commit times known without a walk.
    pub fn dates(&self) -> HashMap<String, i64> {
        self.refs
            .lines
            .iter()
            .filter_map(|l| Some((l.target.clone(), l.time?)))
            .collect()
    }

    /// Of the commit times in `all`, those of the tips.
    pub fn dates_of(&self, all: HashMap<String, i64>) -> HashMap<String, i64> {
        let ids = self.ids();
        let mut dates = self.dates();
        dates.extend(all.into_iter().filter(|(id, _)| ids.contains(id.as_str())));
        dates
    }
}

pub fn stashes(repo: &Path) -> Result<Vec<Stash>, String> {
    let out = git::git(
        repo,
        &[
            "log",
            "-g",
            "--no-color",
            "--format=%H%x1f%P%x1f%gd%x1f%at%x1f%s%x1e",
            "refs/stash",
            "--",
        ],
        git::LOCAL_TIMEOUT,
    )?;
    // No stash ref: nothing stashed.
    if !out.status.success() {
        return Ok(Vec::new());
    }
    Ok(parse_stashes(&String::from_utf8_lossy(&out.stdout)))
}

/// Lines added and removed, and files changed, by one commit; a merge
/// against its first parent.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stat {
    pub files: u32,
    pub added: u32,
    pub removed: u32,
}

pub fn stat(repo: &Path, id: &str) -> Result<Stat, String> {
    if !(id.len() >= 40 && id.bytes().all(|b| b.is_ascii_hexdigit())) {
        return Err("not a commit id".to_string());
    }
    let out = git::git(
        repo,
        &[
            "show",
            "--no-color",
            "--shortstat",
            "--format=",
            "--diff-merges=first-parent",
            id,
            "--",
        ],
        git::LOCAL_TIMEOUT,
    )?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    Ok(parse_stat(&String::from_utf8_lossy(&out.stdout)))
}

/// One commit's whole message, subject and body, trailing blank lines
/// dropped.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn message(repo: &Path, id: &str) -> Result<String, String> {
    if !(id.len() >= 40 && id.bytes().all(|b| b.is_ascii_hexdigit())) {
        return Err("not a commit id".to_string());
    }
    let out = git::git(
        repo,
        &[
            "show",
            "--no-color",
            "--no-show-signature",
            "--no-patch",
            "--format=%B",
            id,
            "--",
        ],
        git::LOCAL_TIMEOUT,
    )?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim_end().to_string())
}

/// Line stats of several commits in one git call, for a column of rows.
/// Commits git can't show are left out. When git refuses the batch (one id
/// it can't show fails them all), each is asked alone; an error is left
/// for git not answering at all.
pub fn stats(repo: &Path, ids: &[String]) -> Result<HashMap<String, Stat>, String> {
    // Only full hashes, so an id can't be read as an option.
    let ids: Vec<&str> = ids
        .iter()
        .filter(|t| t.len() >= 40 && t.bytes().all(|b| b.is_ascii_hexdigit()))
        .map(String::as_str)
        .collect();
    if ids.is_empty() {
        return Ok(HashMap::new());
    }
    match stats_of(repo, &ids)? {
        Some(found) => Ok(found),
        None if ids.len() == 1 => Ok(HashMap::new()),
        None => {
            let mut found = HashMap::new();
            for id in ids {
                if let Some(one) = stats_of(repo, &[id])? {
                    found.extend(one);
                }
            }
            Ok(found)
        }
    }
}

/// One `git show` of `ids`: `None` when git refused them.
fn stats_of(repo: &Path, ids: &[&str]) -> Result<Option<HashMap<String, Stat>>, String> {
    let mut args = vec![
        "show",
        "--no-color",
        "--shortstat",
        "--format=%x1e%H",
        "--diff-merges=first-parent",
    ];
    args.extend(ids);
    args.push("--");
    let out = git::git(repo, &args, git::LOCAL_TIMEOUT)?;
    Ok(out
        .status
        .success()
        .then(|| parse_stats(&String::from_utf8_lossy(&out.stdout))))
}

/// Records of a hash line and its shortstat, each after a `\x1e`.
fn parse_stats(out: &str) -> HashMap<String, Stat> {
    out.split(RS)
        .filter_map(|record| {
            let record = record.trim_start_matches('\n');
            let (id, rest) = record.split_once('\n').unwrap_or((record, ""));
            let id = id.trim();
            (!id.is_empty()).then(|| (id.to_string(), parse_stat(rest)))
        })
        .collect()
}

/// ` 3 files changed, 10 insertions(+), 2 deletions(-)`; empty for no change.
fn parse_stat(out: &str) -> Stat {
    let mut stat = Stat::default();
    for part in out.trim().split(", ") {
        let mut words = part.split_whitespace();
        let n = words.next().and_then(|n| n.parse().ok()).unwrap_or(0);
        match words.next() {
            Some(w) if w.starts_with("file") => stat.files = n,
            Some(w) if w.starts_with("insertion") => stat.added = n,
            Some(w) if w.starts_with("deletion") => stat.removed = n,
            _ => {}
        }
    }
    stat
}

/// One file a commit changed: its path, and its lines added and removed
/// (`None` for a binary file).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileStat {
    pub path: String,
    pub lines: Option<(u32, u32)>,
}

/// The files commit `id` changed, against its first parent for a merge,
/// in git's order.
pub fn files(repo: &Path, id: &str) -> Result<Vec<FileStat>, String> {
    if !(id.len() >= 40 && id.bytes().all(|b| b.is_ascii_hexdigit())) {
        return Err("not a commit id".to_string());
    }
    let out = git::git(
        repo,
        &[
            // Names as they are, not `\320\277` for every letter past ASCII.
            "-c",
            "core.quotePath=false",
            "show",
            "--no-color",
            "--numstat",
            "--format=",
            "--diff-merges=first-parent",
            id,
            "--",
        ],
        git::LOCAL_TIMEOUT,
    )?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    Ok(parse_numstat(&String::from_utf8_lossy(&out.stdout)))
}

/// `git show --numstat` lines: added, removed (`-` for a binary file) and
/// the path, tab apart.
fn parse_numstat(out: &str) -> Vec<FileStat> {
    out.lines()
        .filter_map(|line| {
            let mut parts = line.splitn(3, '\t');
            let (a, r, path) = (parts.next()?, parts.next()?, parts.next()?);
            let lines = a.parse().ok().zip(r.parse().ok());
            (!path.is_empty()).then(|| FileStat {
                path: path.to_string(),
                lines,
            })
        })
        .collect()
}

/// `5m`, `3h`, `2d`, `4mo`, `1y` since `time`; `now` for anything under a
/// minute or in the future.
pub fn ago(now: i64, time: i64) -> String {
    let s = now - time;
    match s {
        ..60 => "now".to_string(),
        60..3_600 => format!("{}m", s / 60),
        3_600..86_400 => format!("{}h", s / 3_600),
        86_400..2_592_000 => format!("{}d", s / 86_400),
        2_592_000..31_536_000 => format!("{}mo", s / 2_592_000),
        _ => format!("{}y", s / 31_536_000),
    }
}

/// `14:05`, and the day before it unless it is today: `yesterday 14:05`, `Mon 14:05`, or the
/// date. Both are local times, in seconds.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn clock(time: i64, now: i64) -> String {
    const DAYS: [&str; 7] = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"];
    let day = |t: i64| t.div_euclid(86_400);
    let at = utc(time);
    let (date, clock) = at.split_at(10);
    match day(now) - day(time) {
        0 => clock.trim_start().to_string(),
        1 => format!("yesterday{clock}"),
        2..7 => format!("{}{clock}", DAYS[day(time).rem_euclid(7) as usize]),
        _ => date.to_string(),
    }
}

/// `2026-10-21 18:35` UTC.
pub fn utc(time: i64) -> String {
    let days = time.div_euclid(86_400);
    let secs = time.rem_euclid(86_400);
    // Howard Hinnant's civil_from_days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}-{m:02}-{d:02} {:02}:{:02}",
        secs / 3_600,
        secs % 3_600 / 60
    )
}

fn log(
    repo: &Path,
    tips: &[String],
    skip: usize,
    n: usize,
) -> Result<(Vec<Commit>, HashMap<String, i64>), String> {
    let format = dated_format();
    let skip = format!("--skip={skip}");
    let max = format!("--max-count={n}");
    let mut args = vec![
        "log",
        "--no-color",
        "--date-order",
        &format,
        &skip,
        &max,
        // Before --all, which it applies to.
        "--exclude=refs/stash",
        "--all",
    ];
    // Only full hashes, so a tip can't be read as an option.
    args.extend(
        tips.iter()
            .filter(|t| t.len() >= 40 && t.bytes().all(|b| b.is_ascii_hexdigit()))
            .map(String::as_str),
    );
    args.push("--");
    let out = git::git(repo, &args, git::LOCAL_TIMEOUT)?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        // A repo with no commits yet has an empty history, not an error.
        if err.contains("does not have any commits") || err.contains("bad default revision") {
            return Ok(Default::default());
        }
        return Err(err.trim().to_string());
    }
    Ok(parse_dated(&String::from_utf8_lossy(&out.stdout)))
}

/// [`LOG_FORMAT`] after each commit's id and commit time, which orders the
/// log but isn't shown.
fn dated_format() -> String {
    let format = LOG_FORMAT.strip_prefix("--format=").unwrap_or_default();
    format!("--format=%H %ct%x1d{format}")
}

fn parse_dated(out: &str) -> (Vec<Commit>, HashMap<String, i64>) {
    let mut dates = HashMap::new();
    let mut plain = String::with_capacity(out.len());
    for record in out.split_inclusive(RS) {
        let Some((dated, rest)) = record.trim_start_matches('\n').split_once('\x1d') else {
            continue;
        };
        if let Some((id, time)) = dated.split_once(' ') {
            dates.insert(id.to_string(), time.parse().unwrap_or(0));
        }
        plain.push_str(rest);
    }
    (parse_log(&plain), dates)
}

fn parse_log(out: &str) -> Vec<Commit> {
    out.split(RS)
        .filter_map(|record| {
            let record = record.trim_start_matches('\n');
            let mut f = record.split(FS);
            let id = f.next()?.to_string();
            if id.is_empty() {
                return None;
            }
            let parents = f.next()?.split_whitespace().map(str::to_string).collect();
            let author = f.next()?.to_string();
            let email = f.next()?.to_string();
            let time = f.next()?.parse().unwrap_or(0);
            let session = first_session(f.next()?);
            let coauthors = f.next()?;
            // The rest, in case a subject holds the separator.
            let subject = f.collect::<Vec<_>>().join("\u{1f}");
            Some(Commit {
                id,
                parents,
                who: Who::of(&author, &email, coauthors, session.as_deref()),
                session,
                author,
                email,
                time,
                subject,
                message: String::new(),
            })
        })
        .collect()
}

fn parse_stashes(out: &str) -> Vec<Stash> {
    out.split(RS)
        .filter_map(|record| {
            let record = record.trim_start_matches('\n');
            let mut f = record.split(FS);
            let id = f.next()?.to_string();
            let base = f.next()?.split_whitespace().next()?.to_string();
            let name = f.next()?.to_string();
            let time = f.next()?.parse().unwrap_or(0);
            let subject = f.next().unwrap_or_default().to_string();
            (!id.is_empty()).then_some(Stash {
                id,
                base,
                name,
                time,
                subject,
            })
        })
        .collect()
}

#[cfg(test)]
pub(crate) mod tests {

    #[test]
    fn numstat_reads_text_and_binary_files() {
        let out = "3\t1\tsrc/a.rs\n-\t-\tlogo.png\n0\t7\tdocs/old name.md\n";
        assert_eq!(
            parse_numstat(out),
            vec![
                FileStat {
                    path: "src/a.rs".into(),
                    lines: Some((3, 1))
                },
                FileStat {
                    path: "logo.png".into(),
                    lines: None
                },
                FileStat {
                    path: "docs/old name.md".into(),
                    lines: Some((0, 7))
                },
            ]
        );
    }

    use super::*;
    use std::path::PathBuf;
    use std::process::Command;

    pub fn run(dir: &Path, args: &[&str]) -> String {
        let out = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@t")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@t")
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?} failed in {}: {}",
            dir.display(),
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap().trim().to_string()
    }

    /// Commits with strictly increasing dates, so `--date-order` is fixed.
    pub fn commit(dir: &Path, msg: &str, n: &mut i64) {
        *n += 1;
        let date = format!("@{} +0000", 1_700_000_000 + *n * 60);
        let out = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(["commit", "-q", "--allow-empty", "-m", msg])
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@t")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@t")
            .env("GIT_AUTHOR_DATE", &date)
            .env("GIT_COMMITTER_DATE", &date)
            .status()
            .unwrap();
        assert!(out.success());
    }

    pub fn temp_repo(test: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("gitstat-{test}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        run(&dir, &["init", "-q", "-b", "main"]);
        dir
    }

    #[test]
    fn parses_log_records() {
        let out = "aaa\x1fbbb ccc\x1fAnn\x1fa@x\x1f1700000000\x1f\x1f\x1fMerge it\x1e\n\
                   bbb\x1f\x1fBob\x1fb@x\x1f1699999999\x1f\x1f\x1fsubject with \x1f odd\x1e\n";
        let commits = parse_log(out);
        assert_eq!(commits.len(), 2);
        let c = &commits[0];
        assert_eq!(c.parents, vec!["bbb", "ccc"]);
        assert!(c.is_merge());
        assert_eq!(c.time, 1_700_000_000);
        assert_eq!(c.subject, "Merge it");
        assert!(commits[1].parents.is_empty());
        assert_eq!(commits[1].subject, "subject with \x1f odd");
        assert_eq!(parse_log(""), Vec::new());
    }

    #[test]
    fn reads_who_made_a_commit_from_its_trailers() {
        let dir = temp_repo("trailers");
        let mut n = 0;
        let link = "https://claude.ai/code/session_01Ab";
        commit(
            &dir,
            &format!("Agent's\n\nWhy.\n\nClaude-Session: {link}"),
            &mut n,
        );
        commit(&dir, "Forged\n\nClaude-Session: https://evil.com/x", &mut n);
        commit(
            &dir,
            "Pair\n\nCo-authored-by: Ann <a@x>\nCo-Authored-By: Claude <c@x>",
            &mut n,
        );
        commit(&dir, "Claude-Session: not a trailer", &mut n);
        let got: Vec<(Who, Option<String>)> = first_page(&dir, &[], 10)
            .unwrap()
            .commits
            .into_iter()
            .map(|c| (c.who, c.session))
            .collect();
        let want = [
            (Who::Person, None),
            (Who::Agent, None),
            (Who::Person, None),
            (Who::Agent, Some(link.to_string())),
        ];
        assert_eq!(got, want);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn parses_stats_and_times() {
        assert_eq!(
            parse_stat(" 3 files changed, 10 insertions(+), 2 deletions(-)\n"),
            Stat {
                files: 3,
                added: 10,
                removed: 2
            }
        );
        assert_eq!(
            parse_stat(" 1 file changed, 1 deletion(-)"),
            Stat {
                files: 1,
                added: 0,
                removed: 1
            }
        );
        assert_eq!(parse_stat(""), Stat::default());
        assert_eq!(ago(1000, 1000), "now");
        assert_eq!(ago(1000, 2000), "now");
        assert_eq!(ago(7200, 0), "2h");
        assert_eq!(ago(86_400 * 3, 0), "3d");
        assert_eq!(ago(31_536_000 * 2, 0), "2y");
        assert_eq!(utc(0), "1970-01-01 00:00");
        assert_eq!(utc(1_792_607_746), "2026-10-21 18:35");
        assert_eq!(utc(951_782_400), "2000-02-29 00:00");
    }

    #[test]
    fn parses_batched_stats() {
        let out = "\x1eaaa\n\n 2 files changed, 5 insertions(+)\n\x1ebbb\n\x1eccc\n\n 1 file changed, 1 deletion(-)\n";
        let s = parse_stats(out);
        assert_eq!(s.len(), 3);
        assert_eq!(s["aaa"].added, 5);
        assert_eq!(s["bbb"], Stat::default());
        assert_eq!(s["ccc"].removed, 1);
    }

    #[test]
    fn pages_through_history() {
        let dir = temp_repo("history-pages");
        let mut n = 0;
        for i in 0..7 {
            commit(&dir, &format!("c{i}"), &mut n);
        }
        let first = first_page(&dir, &[], 3).unwrap();
        let first_refs = refs(&dir).unwrap();
        assert_eq!(first.commits.len(), 3);
        assert!(!first.end);
        assert_eq!(first.commits[0].subject, "c6");

        let last = first.commits.last().unwrap().id.clone();
        let second = next_page(&dir, &[], 3, &last, 3).unwrap();
        assert_eq!(second.commits[0].subject, "c3");
        assert!(!second.end);

        let last = second.commits.last().unwrap().id.clone();
        let third = next_page(&dir, &[], 6, &last, 3).unwrap();
        assert_eq!(third.commits.len(), 1);
        assert!(third.end);

        // A new commit shifts positions: the stale cursor is caught.
        commit(&dir, "c7", &mut n);
        assert_eq!(next_page(&dir, &[], 3, &last, 3), Err(PageError::Moved));

        // And the refresh splices only the new commit on top.
        let fresh = first_page(&dir, &[], 3).unwrap();
        let new = new_since(&fresh, &first.commits, &first_refs, &refs(&dir).unwrap()).unwrap();
        assert_eq!(new.len(), 1);
        assert_eq!(new[0].subject, "c7");

        // Rewritten history doesn't splice.
        run(&dir, &["reset", "-q", "--hard", "HEAD~3"]);
        commit(&dir, "other", &mut n);
        let fresh = first_page(&dir, &[], 3).unwrap();
        let now = refs(&dir).unwrap();
        assert_eq!(new_since(&fresh, &first.commits, &first_refs, &now), None);

        let refs = refs(&dir).unwrap();
        assert_eq!(refs.head_branch.as_deref(), Some("main"));
        assert!(refs.is_head(&fresh.commits[0].id));
        assert_eq!(refs.at(&fresh.commits[0].id), [Ref::Local("main".into())]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Loads `n` commits of `dir`, makes `change`, and splices the fresh
    /// first page onto them.
    fn splice_after(dir: &Path, n: usize, change: impl FnOnce()) -> Option<Vec<Commit>> {
        let loaded = first_page(dir, &[], n).unwrap().commits;
        let old = refs(dir).unwrap();
        change();
        let fresh = first_page(dir, &[], n).unwrap();
        new_since(&fresh, &loaded, &old, &refs(dir).unwrap())
    }

    #[test]
    fn splice_sees_refs_moved_below_the_page() {
        let dir = temp_repo("history-refs-moved");
        let mut n = 0;
        commit(&dir, "root", &mut n);
        let root = run(&dir, &["rev-parse", "HEAD"]);
        // Side branches, all older than main's commits.
        run(&dir, &["checkout", "-q", "-b", "deep"]);
        commit(&dir, "deep", &mut n);
        let deep = run(&dir, &["rev-parse", "HEAD"]);
        run(&dir, &["checkout", "-q", "-b", "old", &root]);
        commit(&dir, "old", &mut n);
        let old = run(&dir, &["rev-parse", "HEAD"]);
        run(&dir, &["checkout", "-q", "main"]);
        // Not fetched yet: the commit is there but nothing points at it.
        run(&dir, &["branch", "-q", "-D", "old"]);
        for i in 0..5 {
            commit(&dir, &format!("m{i}"), &mut n);
        }

        // Unmoved refs and a new commit on top still splice.
        let new = splice_after(&dir, 2, || commit(&dir, "m5", &mut n)).unwrap();
        assert_eq!(new.len(), 1);

        // So does moving it, or HEAD, away from them.
        let force = || {
            run(&dir, &["branch", "-q", "-f", "deep", "main"]);
        };
        assert_eq!(splice_after(&dir, 2, force), None);
        run(&dir, &["branch", "-q", "-f", "deep", &deep]);
        let detach = || {
            run(&dir, &["checkout", "-q", "--detach", "main"]);
        };
        run(&dir, &["checkout", "-q", "--detach", &root]);
        assert_eq!(splice_after(&dir, 2, detach), None);
        run(&dir, &["checkout", "-q", "main"]);

        // Deleting a branch whose commits sit below the page loses them.
        let delete = || {
            run(&dir, &["branch", "-q", "-D", "deep"]);
        };
        assert_eq!(splice_after(&dir, 2, delete), None);

        // A branch fetched with commits older than the page brings them.
        let fetch = || {
            run(&dir, &["update-ref", "refs/remotes/origin/old", &old]);
        };
        assert_eq!(splice_after(&dir, 2, fetch), None);

        // So does a new commit on a branch off history not loaded.
        let deep_work = || {
            run(&dir, &["checkout", "-q", "-b", "again", &root]);
            commit(&dir, "again", &mut n);
        };
        assert_eq!(splice_after(&dir, 3, deep_work), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn empty_repo_has_no_history() {
        let dir = temp_repo("history-empty");
        let page = first_page(&dir, &[], 10).unwrap();
        assert!(page.commits.is_empty() && page.end);
        assert!(stashes(&dir).unwrap().is_empty());
        let refs = refs(&dir).unwrap();
        assert_eq!(refs.head, None);
        assert_eq!(refs.head_branch.as_deref(), Some("main"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn stashes_hang_off_their_base_and_stay_out_of_the_walk() {
        let dir = temp_repo("history-stash");
        let mut n = 0;
        std::fs::write(dir.join("a.txt"), "1").unwrap();
        run(&dir, &["add", "a.txt"]);
        commit(&dir, "base", &mut n);
        let base = run(&dir, &["rev-parse", "HEAD"]);
        std::fs::write(dir.join("a.txt"), "2").unwrap();
        run(&dir, &["stash", "push", "-q", "-m", "wip one"]);
        std::fs::write(dir.join("a.txt"), "3").unwrap();
        run(&dir, &["stash", "push", "-q", "-m", "wip two"]);

        let stashes = stashes(&dir).unwrap();
        assert_eq!(stashes.len(), 2);
        assert_eq!(stashes[0].name, "stash@{0}");
        assert!(stashes[0].subject.contains("wip two"));
        assert!(stashes.iter().all(|s| s.base == base));

        let page = first_page(&dir, &[], 10).unwrap();
        assert_eq!(page.commits.len(), 1, "stash commits leaked into the walk");
        let st = stat(&dir, &page.commits[0].id).unwrap();
        let all = stats(&dir, &[page.commits[0].id.clone(), "--help".into()]).unwrap();
        assert_eq!(all.len(), 1);
        assert_eq!(all[&page.commits[0].id], st);
        assert!(stats(&dir, &[]).unwrap().is_empty());
        // One id git can't show doesn't cost the others theirs.
        let gone = "0".repeat(40);
        let all = stats(&dir, &[gone.clone(), page.commits[0].id.clone()]).unwrap();
        assert_eq!(all.len(), 1);
        assert_eq!(all[&page.commits[0].id], st);
        assert!(stats(&dir, &[gone]).unwrap().is_empty());
        assert_eq!((st.files, st.added, st.removed), (1, 1, 0));
        assert!(stat(&dir, "--help").is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn extra_tips_are_walked() {
        let dir = temp_repo("history-tips");
        let mut n = 0;
        commit(&dir, "root", &mut n);
        run(&dir, &["checkout", "-q", "--detach"]);
        commit(&dir, "detached", &mut n);
        let lost = run(&dir, &["rev-parse", "HEAD"]);
        run(&dir, &["checkout", "-q", "main"]);
        // Unreachable from any ref now; only an explicit tip finds it.
        assert_eq!(first_page(&dir, &[], 10).unwrap().commits.len(), 1);
        let page = first_page(&dir, std::slice::from_ref(&lost), 10).unwrap();
        assert_eq!(page.commits.len(), 2);
        // Non-hash tips are ignored rather than passed to git.
        assert_eq!(
            first_page(&dir, &["--output=x".to_string()], 10)
                .unwrap()
                .commits
                .len(),
            1
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_time_says_its_day_unless_it_is_today() {
        // Friday 2 January 1970, 14:05.
        let time = 86_400 + 14 * 3_600 + 5 * 60;
        let said = |later: i64| clock(time, time + later);
        assert_eq!(said(0), "14:05");
        assert_eq!(said(9 * 3_600), "14:05");
        assert_eq!(said(10 * 3_600), "yesterday 14:05");
        assert_eq!(said(3 * 86_400), "Fri 14:05");
        assert_eq!(said(7 * 86_400), "1970-01-02");
    }
}
