//! Reads a repo's own `.git/config` before any other git call there, and
//! says what gitstat may run in it: see `gitstat_core::repo_config` for what
//! a copied-in config could do. Reading the config runs nothing.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime};

pub use gitstat_core::repo_config::Guard;
use gitstat_core::repo_config::{Entry, classify, is_include};

/// How long the guard of a repo whose config includes other files is
/// trusted: an included file can change without the repo's own changing.
const INCLUDES_FRESH: Duration = Duration::from_secs(10);

/// Prepended to every git call in a [`Guard::Risky`] repo. `false` turns
/// off both a hook command and Git's own daemon.
pub const SAFE_ARGS: [&str; 2] = ["-c", "core.fsmonitor=false"];

/// Set on every git call in a [`Guard::Risky`] repo, and on the ones made in
/// the background that could want a file's content, so they stay offline:
/// a partial clone downloads a missing file whenever a call wants it. The
/// first is git 2.45's own switch; the second, which every git knows,
/// allows only a transport that doesn't exist.
pub const OFFLINE_ENV: [(&str, &str); 2] =
    [("GIT_NO_LAZY_FETCH", "1"), ("GIT_ALLOW_PROTOCOL", "none")];

/// The repo's guard, read again whenever its config files change.
pub fn guard(repo: &Path) -> Guard {
    let stamp = stamp(repo);
    let now = Instant::now();
    if let Some(stamp) = &stamp
        && let Some(hit) = cache().lock().ok().and_then(|c| {
            c.get(repo)
                .filter(|h| &h.stamp == stamp && h.until.is_none_or(|u| now < u))
                .cloned()
        })
    {
        return hit.guard;
    }
    let (guard, includes) = match read(repo) {
        Read::Done(guard, includes) => (guard, includes),
        // git refused the config, so it can't run anything from it
        // either; ask again next time.
        Read::Refused => return Guard::Safe,
        // Timed out or couldn't start: the next call might read it fine
        // and run what it names, so nothing runs until it can be read.
        Read::Failed(why) => return Guard::Unread(why),
    };
    if let Some(stamp) = stamp
        && let Ok(mut c) = cache().lock()
    {
        c.insert(
            repo.to_path_buf(),
            Cached {
                stamp,
                guard: guard.clone(),
                until: includes.then(|| now + INCLUDES_FRESH),
            },
        );
    }
    guard
}

#[derive(Clone)]
struct Cached {
    stamp: Stamp,
    guard: Guard,
    /// Until when it holds, for a config with includes.
    until: Option<Instant>,
}

/// The git dir and modification times of the common dir's `config` and
/// the git dir's `config.worktree`.
pub(crate) type Stamp = (PathBuf, Option<SystemTime>, Option<SystemTime>);

fn cache() -> &'static Mutex<HashMap<PathBuf, Cached>> {
    static CACHE: OnceLock<Mutex<HashMap<PathBuf, Cached>>> = OnceLock::new();
    CACHE.get_or_init(Default::default)
}

/// A linked worktree or submodule (a `.git` file) is stamped through the
/// dirs it names. `None` when they can't be found: then the config is
/// always read.
pub(crate) fn stamp(repo: &Path) -> Option<Stamp> {
    let (git_dir, common_dir) = crate::git::quick_git_dirs(repo)?;
    let mtime = |path: PathBuf| std::fs::metadata(path).and_then(|m| m.modified()).ok();
    Some((
        git_dir.clone(),
        mtime(common_dir.join("config")),
        mtime(git_dir.join("config.worktree")),
    ))
}

enum Read {
    /// The guard, and whether the config includes other files.
    Done(Guard, bool),
    /// git ran and refused the config.
    Refused,
    /// git didn't answer, and why: a timeout, or it couldn't start.
    Failed(String),
}

/// `git config --list` of the repo's own config (local and worktree, with
/// their includes), classified; also whether it has includes.
fn read(repo: &Path) -> Read {
    let scoped = crate::git::supports_show_scope();
    let args: &[&str] = if scoped {
        &["config", "--list", "--includes", "--show-scope", "-z"]
    } else {
        &["config", "--local", "--list", "--includes", "-z"]
    };
    let out = match crate::git::git_unguarded(repo, args) {
        Ok(out) => out,
        Err(why) => return Read::Failed(why),
    };
    if !out.status.success() {
        return Read::Refused;
    }
    let entries = parse(&out.stdout, scoped);
    let includes = entries.iter().any(|(key, _)| is_include(key));
    Read::Done(classify(&entries, &git_reads), includes)
}

/// Entries of `config --list -z`, `key\nvalue\0` each (`key\0` for a key
/// with no value), after a `scope\0` with `--show-scope`. With scopes, only
/// the repo's own (local and worktree) entries are kept.
fn parse(out: &[u8], scoped: bool) -> Vec<Entry> {
    let text = String::from_utf8_lossy(out);
    let mut fields = text.split('\0');
    let mut entries = Vec::new();
    loop {
        let scope = if scoped { fields.next() } else { Some("local") };
        let (Some(scope), Some(entry)) = (scope, fields.next()) else {
            break;
        };
        if entry.is_empty() {
            continue;
        }
        if scope != "local" && scope != "worktree" {
            continue;
        }
        let (key, value) = match entry.split_once('\n') {
            Some((k, v)) => (k, Some(v.to_string())),
            None => (entry, None),
        };
        entries.push((key.to_ascii_lowercase(), value));
    }
    entries
}

/// Whether the installed git reads `section` of its config, by git's own
/// list of its settings: a repo's config also holds other tools' sections.
/// True when git can't say.
fn git_reads(section: &str) -> bool {
    static SECTIONS: OnceLock<HashSet<String>> = OnceLock::new();
    if let Some(known) = SECTIONS.get() {
        return known.contains(section);
    }
    crate::git::config_sections().is_none_or(|found| {
        let known = SECTIONS.get_or_init(|| found);
        known.contains(section)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_scoped_list() {
        let out = b"system\0filter.lfs.clean\ngit-lfs clean\0global\0core.sshcommand\nevil\0\
local\0core.bare\nfalse\0local\0Core.FSMonitor\nx\0worktree\0include.path\na\0command\0x.y\0";
        assert_eq!(
            parse(out, true),
            vec![
                ("core.bare".to_string(), Some("false".to_string())),
                ("core.fsmonitor".to_string(), Some("x".to_string())),
                ("include.path".to_string(), Some("a".to_string())),
            ]
        );
        assert_eq!(
            parse(b"core.bare\nfalse\0core.fsmonitor\0", false),
            vec![
                ("core.bare".to_string(), Some("false".to_string())),
                ("core.fsmonitor".to_string(), None),
            ]
        );
    }
}
