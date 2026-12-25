//! Tries merges of live branches with each other and with the default branch, to see which would
//! conflict, without writing anything into the repo: `git merge-tree` writes the merged files as
//! objects, so its object folder is a temp one of gitstat's own and the repo's is only read from.

use crate::git;
use crate::repo_config::{self, Guard};
use gitstat_core::clash::{conflicts, pairs};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// `merge-tree --write-tree`.
const MERGE_TREE: (u32, u32) = (2, 38);
/// Branches looked at per repo, the most recently alive first.
pub const MAX_BRANCHES: usize = 12;
/// Trial merges in one go; the rest are left for the next.
const MAX_MERGES: usize = 40;

/// A live branch and its newest commit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Live {
    pub branch: String,
    pub tip: String,
}

/// What a repo's branches were compared at.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ask {
    /// The default branch and its newest commit.
    pub trunk: Live,
    pub live: Vec<Live>,
}

/// One branch's side of a clash.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Clash {
    /// The other branch; the default one when merging would conflict now.
    pub with: String,
    /// The files both changed: the ones in conflict, when a merge was tried.
    pub files: Vec<String>,
    pub sure: Sure,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sure {
    /// Merging them conflicts.
    Conflicts,
    /// Both changed these files, and they merge cleanly.
    Clean,
    /// Both changed these files, and no merge could be tried.
    SameFiles,
}

impl Clash {
    /// `clashes with claude/login`: committed work only, which the tooltip should say.
    pub fn words(&self) -> String {
        match self.sure {
            Sure::Conflicts => format!("clashes with {}", self.with),
            Sure::Clean | Sure::SameFiles => format!("changes the same files as {}", self.with),
        }
    }
}

/// What was found out about one branch.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Found {
    pub clashes: Vec<Clash>,
    /// How many commits of the default branch it doesn't have.
    pub behind: u32,
}

/// Two commits by id.
type Two = (String, String);

/// What a look found, by branch name.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Looked {
    pub found: HashMap<String, Found>,
    /// Every question has its answer. Else another look goes on from here: there were too many
    /// merges to try, or git gave no answer in time.
    pub whole: bool,
}

/// git gave no answer: it timed out or didn't start.
struct NoAnswer;

/// Answers that never change, by the commits they are about; only what the last look at a repo
/// used is kept.
#[derive(Default)]
struct Known {
    /// Files a branch changed since it left the default branch, by the commit where it did.
    changed: HashMap<Two, Vec<String>>,
    /// Files in conflict between two commits; `None` when git couldn't merge them at all.
    merged: HashMap<Two, Option<Vec<String>>>,
}

pub struct Clashes {
    /// Holds a folder per batch, gone when it ends.
    dir: PathBuf,
    known: HashMap<PathBuf, Known>,
}

/// A temp object folder, removed when dropped.
struct Objects(PathBuf);

impl Objects {
    fn new(dir: &Path) -> Option<Objects> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let own = dir.join(format!("{}-{n}", std::process::id()));
        std::fs::create_dir_all(&own).ok()?;
        Some(Objects(own))
    }
}

impl Drop for Objects {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

impl Clashes {
    /// `dir` is gitstat's own; what a crash left in it goes.
    pub fn new(dir: PathBuf) -> Clashes {
        let _ = std::fs::remove_dir_all(&dir);
        Clashes {
            dir,
            known: HashMap::new(),
        }
    }

    /// Looks at the live branches of `repo`. Up to three quick calls per branch, and one per pair
    /// to merge that wasn't tried before.
    pub fn look(&mut self, repo: &Path, ask: &Ask) -> Looked {
        // Not a plain config: git isn't run here at all.
        let guard = repo_config::guard(repo);
        if guard != Guard::Safe {
            return Looked {
                found: HashMap::new(),
                whole: !matches!(guard, Guard::Unread(_)),
            };
        }
        let before = self.known.remove(repo).unwrap_or_default();
        let mut now = Known::default();
        let trunk = &ask.trunk.tip;
        let mut live: Vec<(&Live, Vec<String>)> = Vec::new();
        let mut out: HashMap<String, Found> = HashMap::new();
        let mut whole = true;
        for l in ask.live.iter().take(MAX_BRANCHES) {
            let (files, behind) = match changed(repo, trunk, &l.tip, &before.changed) {
                Ok(Some(Changed {
                    base,
                    files,
                    behind,
                })) => {
                    let two = (base, l.tip.clone());
                    now.changed.insert(two, files.clone());
                    (files, behind)
                }
                // Unrelated to the default branch, or unreadable: left out.
                Ok(None) => continue,
                Err(NoAnswer) => {
                    whole = false;
                    continue;
                }
            };
            let found = Found {
                clashes: Vec::new(),
                behind,
            };
            out.insert(l.branch.clone(), found);
            live.push((l, files));
        }
        let merger = Merger::new(repo, &self.dir).unwrap_or_else(|NoAnswer| {
            whole = false;
            None
        });
        let mut tries = 0;
        let mut merge = |a: &str, b: &str| -> Option<Option<Vec<String>>> {
            let merger = merger.as_ref()?;
            let two = (a.to_string(), b.to_string());
            let answer = match before.merged.get(&two) {
                Some(known) => known.clone(),
                None if tries >= MAX_MERGES => {
                    whole = false;
                    return None;
                }
                None => {
                    tries += 1;
                    match merger.merge(repo, a, b) {
                        Ok(answer) => answer,
                        Err(NoAnswer) => {
                            whole = false;
                            return None;
                        }
                    }
                }
            };
            now.merged.insert(two, answer.clone());
            Some(answer)
        };
        for (l, _) in &live {
            // Nothing new on the default branch: nothing to conflict with.
            if out[&l.branch].behind == 0 {
                continue;
            }
            if let Some(Some(files)) = merge(trunk, &l.tip)
                && !files.is_empty()
                && let Some(found) = out.get_mut(&l.branch)
            {
                found.clashes.push(Clash {
                    with: ask.trunk.branch.clone(),
                    files,
                    sure: Sure::Conflicts,
                });
            }
        }
        let files: Vec<Vec<String>> = live.iter().map(|(_, f)| f.clone()).collect();
        for (a, b, shared) in pairs(&files) {
            let (a, b) = (live[a].0, live[b].0);
            if a.tip == b.tip {
                continue;
            }
            let (files, sure) = match merge(&a.tip, &b.tip) {
                Some(Some(files)) if !files.is_empty() => (files, Sure::Conflicts),
                Some(Some(_)) => (shared, Sure::Clean),
                // Not tried, or git gave up: a partial clone lacks the files' contents.
                Some(None) | None => (shared, Sure::SameFiles),
            };
            for (one, other) in [(a, b), (b, a)] {
                if let Some(found) = out.get_mut(&one.branch) {
                    found.clashes.push(Clash {
                        with: other.branch.clone(),
                        files: files.clone(),
                        sure,
                    });
                }
            }
        }
        for found in out.values_mut() {
            found.clashes.sort_by_key(|c| c.sure != Sure::Conflicts);
        }
        self.known.insert(repo.to_path_buf(), now);
        Looked { found: out, whole }
    }

    pub fn forget(&mut self, keep: impl Fn(&Path) -> bool) {
        self.known.retain(|repo, _| keep(repo));
    }
}

fn is_id(id: &str) -> bool {
    id.len() >= 40 && id.bytes().all(|b| b.is_ascii_hexdigit())
}

/// What git printed; `None` when it failed.
fn text(repo: &Path, args: &[&str]) -> Result<Option<String>, NoAnswer> {
    // A partial clone would fetch the files a call misses.
    let env = &repo_config::OFFLINE_ENV;
    let out = git::git_env(repo, args, env, git::LOCAL_TIMEOUT).map_err(|_| NoAnswer)?;
    let done = out.status.success();
    Ok(done.then(|| String::from_utf8_lossy(&out.stdout).into_owned()))
}

/// A branch beside the default one.
struct Changed {
    /// The commit where it left it.
    base: String,
    files: Vec<String>,
    /// How many commits of the default branch it lacks.
    behind: u32,
}

/// What `tip` changed since it left `trunk`; `known` files by the commit where it did.
fn changed(
    repo: &Path,
    trunk: &str,
    tip: &str,
    known: &HashMap<Two, Vec<String>>,
) -> Result<Option<Changed>, NoAnswer> {
    if !is_id(trunk) || !is_id(tip) {
        return Ok(None);
    }
    let base = text(repo, &["merge-base", trunk, tip])?.unwrap_or_default();
    let base = base.trim().to_string();
    if !is_id(&base) {
        return Ok(None);
    }
    let files = match known.get(&(base.clone(), tip.to_string())) {
        Some(files) => Some(files.clone()),
        None => files_between(repo, &base, tip)?,
    };
    let behind = match base == trunk {
        true => Some(0),
        false => {
            let range = format!("{tip}..{trunk}");
            let count = text(repo, &["rev-list", "--count", &range, "--"])?;
            count.and_then(|c| c.trim().parse().ok())
        }
    };
    Ok(files.zip(behind).map(|(files, behind)| Changed {
        base,
        files,
        behind,
    }))
}

fn files_between(repo: &Path, base: &str, tip: &str) -> Result<Option<Vec<String>>, NoAnswer> {
    let files = text(
        repo,
        &[
            "diff",
            "--name-only",
            "-z",
            "--no-renames",
            "--no-ext-diff",
            "--ignore-submodules=dirty",
            base,
            tip,
            "--",
        ],
    )?;
    let split = |files: String| {
        let files = files.split('\0').filter(|f| !f.is_empty());
        files.map(str::to_string).collect()
    };
    Ok(files.map(split))
}

/// Merges in memory, its objects in a temp folder.
struct Merger {
    objects: Objects,
    /// The repo's own object folder, for git to read from.
    alternate: String,
}

impl Merger {
    /// `None` when no merge may be tried here: git is too old, or a merge driver is
    /// set, which is a program that git would run in the repo's folder.
    fn new(repo: &Path, dir: &Path) -> Result<Option<Merger>, NoAnswer> {
        if !git::supports(MERGE_TREE) {
            return Ok(None);
        }
        let drivers = [
            "config",
            "--name-only",
            "--get-regexp",
            r"^merge\..*\.driver$",
        ];
        let out = git::git_env(repo, &drivers, &[], git::LOCAL_TIMEOUT).map_err(|_| NoAnswer)?;
        // 1: none is set.
        let none_set = out.status.code() == Some(1);
        Ok(none_set.then(|| Merger::beside(repo, dir)).flatten())
    }

    fn beside(repo: &Path, dir: &Path) -> Option<Merger> {
        let (_, common) = git::quick_git_dirs(repo)?;
        let alternate = common.join("objects").to_str()?.to_string();
        let separator = if cfg!(windows) { ';' } else { ':' };
        if alternate.contains(['"', '\n', separator]) {
            return None;
        }
        Some(Merger {
            objects: Objects::new(dir)?,
            alternate,
        })
    }

    /// The files in conflict; `None` when git couldn't merge them.
    fn merge(&self, repo: &Path, a: &str, b: &str) -> Result<Option<Vec<String>>, NoAnswer> {
        let Some(objects) = self.objects.0.to_str().filter(|_| is_id(a) && is_id(b)) else {
            return Ok(None);
        };
        let own = [
            ("GIT_OBJECT_DIRECTORY", objects),
            ("GIT_ALTERNATE_OBJECT_DIRECTORIES", &self.alternate),
        ];
        let env = [&own[..], &repo_config::OFFLINE_ENV].concat();
        let args = [
            // Renormalizing would run the filters a user's own config sets.
            "-c",
            "merge.renormalize=false",
            "merge-tree",
            "--write-tree",
            "--name-only",
            "--no-messages",
            "-z",
            a,
            b,
        ];
        let out = git::git_env(repo, &args, &env, git::LOCAL_TIMEOUT).map_err(|_| NoAnswer)?;
        Ok(match out.status.code() {
            Some(0) => Some(Vec::new()),
            Some(1) => conflicts(&String::from_utf8_lossy(&out.stdout)),
            _ => None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::history::tests::{run, temp_repo};
    use crate::journal::tests::{on_disk, partial_clone, temp_dir};

    fn write(repo: &Path, files: &[(&str, &str)]) {
        for (file, text) in files {
            std::fs::write(repo.join(file), text).unwrap();
        }
        run(repo, &["add", "."]);
        run(repo, &["commit", "-q", "-m", "work"]);
    }

    /// `name` made from `from`, with these files changed.
    fn branch(repo: &Path, name: &str, from: &str, files: &[(&str, &str)]) -> Live {
        run(repo, &["checkout", "-q", "-b", name, from]);
        write(repo, files);
        Live {
            branch: name.into(),
            tip: run(repo, &["rev-parse", "HEAD"]),
        }
    }

    const LINES: &str = "1\n2\n3\n4\n5\n6\n7\n8\n9\n";

    #[test]
    fn finds_clashes_and_writes_nothing_into_the_repo() {
        let (repo, dir) = (temp_repo("clash"), temp_dir("clash-data"));
        write(&repo, &[("a", LINES), ("b", LINES), ("Cargo.lock", "0\n")]);
        let top = LINES.replace('1', "one");
        let other_top = LINES.replace('1', "uno");
        let foot = LINES.replace('9', "nine");
        let login = branch(
            &repo,
            "login",
            "main",
            &[("a", &top), ("Cargo.lock", "1\n")],
        );
        let cache = branch(&repo, "cache", "main", &[("a", &other_top)]);
        let clean = branch(&repo, "clean", "main", &[("a", &foot)]);
        let stacked = branch(
            &repo,
            "stacked",
            "cache",
            &[("a", &other_top.replace('5', "V"))],
        );
        let locks = branch(&repo, "locks", "main", &[("Cargo.lock", "2\n"), ("c", "c")]);
        run(&repo, &["checkout", "-q", "main"]);
        write(&repo, &[("b", "main went on")]);
        let on_b = branch(&repo, "on-b", "main~1", &[("b", &top)]);
        run(&repo, &["checkout", "-q", "main"]);
        let ask = Ask {
            trunk: Live {
                branch: "main".into(),
                tip: run(&repo, &["rev-parse", "main"]),
            },
            live: vec![login, cache, clean, stacked, locks, on_b],
        };
        // Once before, so the config is read and cached.
        let before = on_disk(&repo.join(".git"));
        let mut clashes = Clashes::new(dir.join("merge"));
        let looked = clashes.look(&repo, &ask);
        assert!(looked.whole);
        let found = &looked.found;
        assert!(on_disk(&repo.join(".git")) == before, "the repo changed");
        assert!(!run(&repo, &["status", "--porcelain"]).contains("merge_file"));
        assert_eq!(std::fs::read_dir(dir.join("merge")).unwrap().count(), 0);

        let with = |name: &str| -> Vec<(&str, Sure)> {
            let c = &found[name].clashes;
            c.iter().map(|c| (c.with.as_str(), c.sure)).collect()
        };
        assert_eq!(
            with("login"),
            [
                ("cache", Sure::Conflicts),
                ("stacked", Sure::Conflicts),
                ("clean", Sure::Clean)
            ]
        );
        assert_eq!(found["login"].clashes[0].files, ["a"], "no lock file");
        assert_eq!(found["login"].clashes[0].words(), "clashes with cache");
        assert_eq!(found["login"].behind, 1);
        // One built on the other merges cleanly.
        assert!(with("cache").contains(&("stacked", Sure::Clean)));
        assert!(with("locks").is_empty());
        assert_eq!(with("on-b"), [("main", Sure::Conflicts)]);

        // Asked again, everything is known; with a merge driver set, none is tried.
        assert_eq!(clashes.look(&repo, &ask), looked);
        let main = Live {
            branch: "main".into(),
            tip: run(
                &repo,
                &["commit-tree", "-p", "main", "-m", "on", "main^{tree}"],
            ),
        };
        git::calls::take(&repo);
        clashes.look(
            &repo,
            &Ask {
                trunk: main,
                ..ask.clone()
            },
        );
        // Main moved: what the branches changed is known, and how they get on.
        let calls = git::calls::take(&repo);
        let count = |command: &str| calls.iter().filter(|c| c.contains(command)).count();
        assert_eq!((count("diff "), count("merge-tree")), (0, 6), "{calls:?}");
        run(&repo, &["config", "merge.x.driver", "false"]);
        let found = Clashes::new(dir.join("merge")).look(&repo, &ask).found;
        assert!(
            found["login"]
                .clashes
                .iter()
                .all(|c| c.sure == Sure::SameFiles)
        );
        assert_eq!(found["login"].clashes.len(), 3);
        for d in [repo, dir] {
            let _ = std::fs::remove_dir_all(d);
        }
    }

    /// More pairs than one look tries, and a git that gives no answer: not taken for the end.
    #[test]
    fn a_look_that_isnt_whole_goes_on_the_next_time() {
        let (repo, dir) = (temp_repo("clash-many"), temp_dir("clash-many-data"));
        write(&repo, &[("a", LINES)]);
        let of = |i: usize| {
            branch(
                &repo,
                &format!("b{i:02}"),
                "main",
                &[("a", &format!("{i}"))],
            )
        };
        let live: Vec<Live> = (0..MAX_BRANCHES).map(of).collect();
        let ask = Ask {
            trunk: Live {
                branch: "main".into(),
                tip: run(&repo, &["rev-parse", "main"]),
            },
            live,
        };
        let mut clashes = Clashes::new(dir.join("m"));
        git::calls::stick(&repo, Some("merge-base"));
        let stuck = clashes.look(&repo, &ask);
        assert!(!stuck.whole && stuck.found.is_empty());
        git::calls::stick(&repo, None);
        let unsure = |l: &Looked| {
            let all = l.found.values().flat_map(|f| &f.clashes);
            all.filter(|c| c.sure == Sure::SameFiles).count()
        };
        // 66 pairs.
        let first = clashes.look(&repo, &ask);
        assert_eq!((first.whole, unsure(&first)), (false, 2 * 26));
        let second = clashes.look(&repo, &ask);
        assert_eq!((second.whole, unsure(&second)), (true, 0));
        for d in [repo, dir] {
            let _ = std::fs::remove_dir_all(d);
        }
    }

    /// The files two branches changed are known without their contents, which stay away.
    #[test]
    fn a_partial_clone_downloads_nothing() {
        let (origin, dir) = (temp_repo("clash-partial"), temp_dir("clash-partial-data"));
        write(&origin, &[("a", LINES)]);
        branch(&origin, "one", "main", &[("a", "one")]);
        branch(&origin, "two", "main", &[("a", "two")]);
        run(&origin, &["checkout", "-q", "main"]);
        let repo = partial_clone(&origin, &dir);
        let live = |branch: &str| Live {
            branch: branch.into(),
            tip: run(&repo, &["rev-parse", &format!("origin/{branch}")]),
        };
        let ask = Ask {
            trunk: live("main"),
            live: vec![live("one"), live("two")],
        };
        let before = on_disk(&repo.join(".git"));
        let looked = Clashes::new(dir.join("m")).look(&repo, &ask);
        assert!(on_disk(&repo.join(".git")) == before);
        let one = &looked.found["one"].clashes;
        assert_eq!((one.len(), one[0].sure), (1, Sure::SameFiles), "{one:?}");
        for d in [origin, dir] {
            let _ = std::fs::remove_dir_all(d);
        }
    }

    #[test]
    fn unrelated_and_made_up_commits_are_left_out() {
        let (repo, dir) = (temp_repo("clash-odd"), temp_dir("clash-odd-data"));
        write(&repo, &[("a", LINES)]);
        let main = run(&repo, &["rev-parse", "main"]);
        run(&repo, &["checkout", "-q", "--orphan", "alone"]);
        write(&repo, &[("a", "alone")]);
        let live = |branch: &str, tip: String| Live {
            branch: branch.into(),
            tip,
        };
        let ask = Ask {
            trunk: live("main", main),
            live: vec![
                live("alone", run(&repo, &["rev-parse", "HEAD"])),
                live("gone", "1".repeat(40)),
                live("option", "--output=x".into()),
            ],
        };
        let looked = Clashes::new(dir.join("m")).look(&repo, &ask);
        assert!(looked.found.is_empty() && looked.whole);
        for d in [repo, dir] {
            let _ = std::fs::remove_dir_all(d);
        }
    }
}
