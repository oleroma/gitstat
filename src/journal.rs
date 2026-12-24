//! The journal on disk, and the reads that fill it: what arrived in each repo since the last
//! check, from `git log <new tips> --not <old tips>`. Reads only; runs on the fleet's thread.
//!
//! `journal.jsonl` holds a line per entry and only grows between starts, `tips.json` where each
//! repo's branches were when they were last read. Losing either loses nothing but news: a commit
//! is entered once, by its id.

use crate::git::{self, RepoStatus};
use crate::github::{Checks, Pr, PrState, unix_time};
use gitstat_core::flags::Touched;
use gitstat_core::journal::{Entry, Journal, KEEP_SECS, Kind, plain, print};
use gitstat_core::who::{Who, first_session};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

const FILE: &str = "journal.jsonl";
const TIPS_FILE: &str = "tips.json";
/// Read when a repo is seen for the first time, and entered as seen.
const FIRST_SINCE: &str = "--since=7.days";
/// The most commits one read brings.
const MAX_READ: &str = "--max-count=2000";
/// The most tips named in one call: a Windows command line holds 32,000 characters.
const MAX_TIPS: usize = 300;
/// Of a journal file larger than this only the end is read: more than the most entries kept.
const MAX_BYTES: u64 = 64 * 1024 * 1024;
/// How often `tips.json` notes that a quiet repo is still there.
const SEEN_EVERY: i64 = 86_400;

/// A NUL can't be in a commit, so nothing in one can pass for a field.
const FORMAT: &str = "--format=%x00%H%x00%P%x00%an%x00%ae%x00%ct%x00%at%x00%S%x00\
     %(trailers:key=Claude-Session,valueonly,separator=%x2c)%x00\
     %(trailers:key=Co-Authored-By,valueonly,separator=%x2c)%x00%s%x00";
/// The fields of [`FORMAT`], and the line counts after them.
const FIELDS: usize = 11;

/// Reads `file` as JSON; `None` when it isn't there or isn't whole.
pub fn load_json(file: &Path) -> Option<Value> {
    serde_json::from_slice(&std::fs::read(file).ok()?).ok()
}

/// The end of `file`, `most` bytes of it from the start of a line, and whether that is all.
fn read_end(file: &Path, most: u64) -> std::io::Result<(Vec<u8>, bool)> {
    let mut file = std::fs::File::open(file)?;
    let from = file.metadata()?.len().saturating_sub(most);
    file.seek(SeekFrom::Start(from))?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    if from > 0 {
        let line = bytes.iter().position(|&b| b == b'\n');
        bytes.drain(..line.map_or(bytes.len(), |at| at + 1));
    }
    Ok((bytes, from == 0))
}

/// Writes `file` through a temp file and a rename, so a crash leaves the old one. Best effort:
/// what can't be saved is worked out again.
pub fn save(file: &Path, bytes: &[u8]) -> bool {
    let tmp = file.with_extension("tmp");
    let done = std::fs::write(&tmp, bytes).and_then(|()| std::fs::rename(&tmp, file));
    if done.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    done.is_ok()
}

/// A repo as the journal knows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    pub path: PathBuf,
    pub name: String,
    /// The same for every worktree and clone of one GitHub repo: its `owner/name` there, else
    /// its shared git folder.
    pub key: String,
    /// The shared git folder: worktrees have one, with one set of branches.
    pub common: PathBuf,
}

impl Place {
    /// One quick git call the first time and when the repo's config changes. `None` when git
    /// gives no answer: by its folder, the repo would be another one than by its address.
    pub fn of(status: &RepoStatus) -> Option<Place> {
        let (_, common) = git::quick_git_dirs(&status.path)?;
        let common = std::fs::canonicalize(&common).unwrap_or(common);
        let web = crate::repo_info::read_origin_web(&status.path).ok()?;
        let key = web
            .as_deref()
            .and_then(|w| w.strip_prefix("https://github.com/"))
            .map_or_else(
                || common.to_string_lossy().into_owned(),
                str::to_ascii_lowercase,
            );
        Some(Place {
            path: status.path.clone(),
            name: status.name.clone(),
            key,
            common,
        })
    }
}

/// A branch's own name, without `refs/heads/` or its remote.
pub fn short(refname: &str) -> Option<&str> {
    refname
        .strip_prefix("refs/heads/")
        .or_else(|| Some(refname.strip_prefix("refs/remotes/")?.split_once('/')?.1))
}

/// Where a repo's branches were at its last read.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Tips {
    seen: i64,
    refs: BTreeMap<String, String>,
}

pub struct Store {
    dir: PathBuf,
    pub journal: Journal,
    /// By shared git folder.
    tips: HashMap<String, Tips>,
    /// The repos whose pull requests were read before: their first read is no news.
    prs_read: BTreeSet<String>,
    tips_changed: bool,
    /// Your address in each repo's config, by shared git folder.
    me: HashMap<PathBuf, String>,
    compacted: i64,
}

impl Store {
    pub fn open(dir: &Path, now: i64) -> Store {
        let _ = std::fs::create_dir_all(dir);
        let file = dir.join(FILE);
        let (bytes, all) = read_end(&file, MAX_BYTES).unwrap_or((Vec::new(), true));
        let text = String::from_utf8_lossy(&bytes);
        let mut store = Store {
            dir: dir.to_path_buf(),
            journal: Journal::read(text.lines()),
            tips: HashMap::new(),
            prs_read: BTreeSet::new(),
            tips_changed: false,
            me: HashMap::new(),
            compacted: now,
        };
        // Lines that didn't read go too, or the next one would be added to a torn one.
        let whole = store.journal.entries().len() == text.lines().count() && text.ends_with('\n');
        if store.journal.compact(now) || !(whole || text.is_empty()) || !all {
            store.rewrite();
        }
        store.read_tips(now);
        store
    }

    fn rewrite(&self) {
        let lines: String = self
            .journal
            .entries()
            .iter()
            .map(|e| e.to_line() + "\n")
            .collect();
        save(&self.dir.join(FILE), lines.as_bytes());
    }

    fn read_tips(&mut self, now: i64) {
        let Some(v) = load_json(&self.dir.join(TIPS_FILE)) else {
            return;
        };
        let strings = |v: &Value| -> BTreeMap<String, String> {
            let all = v.as_object().into_iter().flatten();
            all.filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string())))
                .collect()
        };
        let repos = v["repos"].as_object().into_iter().flatten();
        self.tips = repos
            .map(|(common, r)| {
                let tips = Tips {
                    seen: r["seen"].as_i64().unwrap_or(0),
                    refs: strings(&r["refs"]),
                };
                (common.clone(), tips)
            })
            // Gone for longer than the journal remembers: it starts afresh.
            .filter(|(_, t)| now - t.seen <= KEEP_SECS && !t.refs.is_empty())
            .collect();
        let read = v["prs_read"].as_array().into_iter().flatten();
        self.prs_read = read.filter_map(|k| Some(k.as_str()?.to_string())).collect();
    }

    /// Notes once a day that the repos with these shared git folders are still there: one that
    /// was quiet for as long as the journal remembers would else count as new.
    pub fn still_there<'a>(&mut self, commons: impl Iterator<Item = &'a Path>, now: i64) {
        for common in commons {
            if let Some(tips) = self.tips.get_mut(common.to_string_lossy().as_ref())
                && now - tips.seen > SEEN_EVERY
            {
                tips.seen = now;
                self.tips_changed = true;
            }
        }
    }

    /// Writes where the branches are, when that changed, and drops what is old once a day, and
    /// as soon as there is too much.
    pub fn flush(&mut self, now: i64) {
        if now - self.compacted > 86_400 || self.journal.overfull() {
            self.compacted = now;
            if self.journal.compact(now) {
                self.rewrite();
            }
        }
        if !std::mem::take(&mut self.tips_changed) {
            return;
        }
        let repos: serde_json::Map<String, Value> = self
            .tips
            .iter()
            .map(|(k, t)| (k.clone(), json!({"seen": t.seen, "refs": t.refs})))
            .collect();
        let v = json!({"repos": repos, "prs_read": self.prs_read});
        save(&self.dir.join(TIPS_FILE), v.to_string().as_bytes());
    }

    /// Enters `new` and adds what was new of them to the file, in one write. True when any was.
    fn enter(&mut self, new: Vec<Entry>) -> bool {
        let lines: String = new
            .into_iter()
            .filter_map(|e| self.journal.add(e).map(|e| e.to_line() + "\n"))
            .collect();
        if lines.is_empty() {
            return false;
        }
        let file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.dir.join(FILE));
        if let Ok(mut file) = file {
            let _ = file.write_all(lines.as_bytes());
        }
        true
    }

    /// Reads what arrived in a repo since its branches were last read. No git call when none
    /// moved, so of a repo's worktrees only the first to be checked reads. True when something
    /// was entered; after an error the old tips stay, so it can be asked again.
    pub fn arrived(
        &mut self,
        place: &Place,
        status: &RepoStatus,
        now: i64,
    ) -> Result<bool, String> {
        // An unreadable repo, or a drive that is gone, keeps what it had.
        if status.tips.is_empty() || (status.error.is_some() && !status.fetch_failed) {
            return Ok(false);
        }
        let common = place.common.to_string_lossy().into_owned();
        let refs: BTreeMap<String, String> = status.tips.iter().cloned().collect();
        if self.tips.get(&common).is_some_and(|o| o.refs == refs) {
            return Ok(false);
        }
        let old = self.tips.get(&common);
        let trunk = |r: &str| status.trunk.is_some() && short(r) == status.trunk.as_deref();
        let before: Vec<&str> = old.map_or(Vec::new(), |o| {
            // The ones that moved first: they are what bounds the read if there are too many.
            let (moved, still): (Vec<_>, Vec<_>) =
                o.refs.iter().partition(|(r, id)| refs.get(*r) != Some(*id));
            moved
                .iter()
                .chain(&still)
                .map(|(_, id)| id.as_str())
                .collect()
        });
        let moved = refs
            .iter()
            .filter(|(r, id)| old.is_none_or(|o| o.refs.get(*r) != Some(*id)));
        let (main, rest): (Vec<_>, Vec<_>) = moved.partition(|(r, _)| trunk(r));
        let first = old.is_none();
        let mut found = Vec::new();
        // The default branch on its own, so its commits aren't put down to a branch made from it.
        let mut known = before.clone();
        for tips in [&main, &rest] {
            let ids: Vec<&str> = tips.iter().map(|(_, id)| id.as_str()).collect();
            for some in ids.chunks(MAX_TIPS / 2) {
                let mut read = log(&place.path, some, &known, first)?;
                read.reverse();
                found.append(&mut read);
            }
            known.splice(0..0, ids);
        }
        let names: HashMap<&str, &str> = rest
            .iter()
            .chain(&main)
            .filter_map(|(r, id)| Some((id.as_str(), short(r)?)))
            .collect();
        let main: HashSet<&str> = main.iter().map(|(_, id)| id.as_str()).collect();
        let me = self.me(place)?;
        let new = found
            .into_iter()
            .map(|f| f.entry(place, &names, &main, &me, first, now))
            .collect();
        self.tips.insert(common, Tips { seen: now, refs });
        self.tips_changed = true;
        Ok(self.enter(new))
    }

    fn me(&mut self, place: &Place) -> Result<String, String> {
        if let Some(known) = self.me.get(&place.common) {
            return Ok(known.clone());
        }
        let args = ["config", "--get", "user.email"];
        let out = git::git(&place.path, &args, git::LOCAL_TIMEOUT)?;
        let me = String::from_utf8_lossy(&out.stdout).trim().to_string();
        self.me.insert(place.common.clone(), me.clone());
        Ok(me)
    }

    /// Enters the pull requests of the repo `key` that were merged, or whose checks failed, and
    /// that aren't there yet: a merge made while gitstat was off comes in with its own time.
    pub fn pulls(&mut self, key: &str, prs: &[Pr], now: i64) -> bool {
        let first = self.prs_read.insert(key.to_string());
        self.tips_changed |= first;
        let recent = |iso: &str| unix_time(iso).filter(|t| now - t <= KEEP_SECS);
        let event = |p: &Pr, id: String, kind, time| Entry {
            seen: now,
            old: first,
            repo: key.to_string(),
            kind,
            id,
            time,
            author: plain(&p.author),
            subject: plain(&p.title),
            // A fork's branch is none of this repo's.
            branch: plain(if p.cross_repo { "" } else { &p.head_branch }),
            ..Default::default()
        };
        let new = prs
            .iter()
            .filter_map(|p| {
                let n = p.number;
                if p.state == PrState::Merged {
                    let kind = Kind::Merged {
                        number: n,
                        oid: p.merge_oid.clone(),
                    };
                    let time = recent(&p.merged_at)?;
                    return Some(event(p, format!("merged:{key}#{n}"), kind, time));
                }
                let failing = p.is_open() && p.checks == Checks::Failing;
                recent(&p.updated_at).filter(|_| failing)?;
                let id = format!("failing:{key}#{n}@{}", p.head_oid);
                Some(event(p, id, Kind::Failing { number: n }, now))
            })
            .collect();
        self.enter(new)
    }
}

/// One commit as `git log` gave it.
#[derive(Debug, Default)]
struct Found {
    id: String,
    merge: bool,
    author: String,
    email: String,
    committed: i64,
    authored: i64,
    /// The tip it was reached from.
    tip: String,
    session: Option<String>,
    coauthors: String,
    subject: String,
    touched: Touched,
}

impl Found {
    fn entry(
        self,
        place: &Place,
        names: &HashMap<&str, &str>,
        main: &HashSet<&str>,
        me: &str,
        old: bool,
        now: i64,
    ) -> Entry {
        let who = Who::of(
            &self.author,
            &self.email,
            &self.coauthors,
            self.session.as_deref(),
        );
        Entry {
            seq: 0,
            seen: now,
            old,
            repo: place.key.clone(),
            kind: if self.merge {
                Kind::Merge
            } else {
                Kind::Commit
            },
            time: self.committed,
            who,
            session: self.session,
            branch: names.get(self.tip.as_str()).map_or("", |n| n).to_string(),
            trunk: main.contains(self.tip.as_str()),
            own: who == Who::Person && !me.is_empty() && self.email.eq_ignore_ascii_case(me),
            touched: self.touched,
            print: print(&self.email, self.authored, &self.subject),
            author: plain(&self.author),
            subject: plain(&self.subject),
            id: self.id,
        }
    }
}

fn is_id(id: &str) -> bool {
    id.len() >= 40 && id.bytes().all(|b| b.is_ascii_hexdigit())
}

/// The commits `tips` reach and `known` don't, newest first. With `first`, the last week's.
fn log(repo: &Path, tips: &[&str], known: &[&str], first: bool) -> Result<Vec<Found>, String> {
    // Only full hashes, so none can be read as an option.
    let unique = |ids: &[&str]| -> Vec<String> {
        let mut seen = HashSet::new();
        let ids = ids.iter().filter(|id| is_id(id) && seen.insert(**id));
        ids.take(MAX_TIPS).map(|id| id.to_string()).collect()
    };
    let (tips, known) = (unique(tips), unique(known));
    if tips.is_empty() {
        return Ok(Vec::new());
    }
    let read = |counts: bool| {
        let mut args = vec!["-c", "core.quotePath=false", "log"];
        if counts {
            args.extend(["--numstat", "--summary"]);
        }
        args.extend([
            "--no-color",
            // An old tip git has since thrown away is no reason to read nothing.
            "--ignore-missing",
            MAX_READ,
            "--no-ext-diff",
            "--no-textconv",
            "--no-renames",
            FORMAT,
        ]);
        if first {
            args.push(FIRST_SINCE);
        }
        args.extend(tips.iter().map(String::as_str));
        if !known.is_empty() {
            args.push("--not");
            args.extend(known.iter().map(String::as_str));
        }
        args.push("--");
        git::git_offline(repo, &args, git::LOCAL_TIMEOUT)
    };
    let out = match read(true) {
        Ok(out) if out.status.success() => out,
        // A partial clone hasn't the files to count lines in, and gitstat fetches none; or
        // counting them took too long, as it would the next time.
        _ => read(false)?,
    };
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    Ok(parse(&String::from_utf8_lossy(&out.stdout)))
}

fn parse(out: &str) -> Vec<Found> {
    let mut fields = out.split('\0');
    // Before the first record's first NUL.
    fields.next();
    let fields: Vec<&str> = fields.collect();
    fields
        .chunks(FIELDS)
        .filter(|f| f.len() == FIELDS && is_id(f[0]))
        .map(|f| Found {
            id: f[0].to_string(),
            merge: f[1].split_whitespace().count() > 1,
            author: f[2].to_string(),
            email: f[3].to_string(),
            committed: f[4].parse().unwrap_or(0),
            authored: f[5].parse().unwrap_or(0),
            tip: f[6].to_string(),
            session: first_session(f[7]),
            coauthors: f[8].to_string(),
            subject: f[9].to_string(),
            touched: touched(f[10]),
        })
        .collect()
}

/// `--numstat` lines, and `--summary`'s ` delete mode 100644 <path>`.
fn touched(text: &str) -> Touched {
    let mut t = Touched::default();
    for line in text.lines() {
        if let Some(gone) = line.strip_prefix(" delete mode ") {
            t.deleted(gone.split_once(' ').map_or(gone, |(_, path)| path));
            continue;
        }
        let mut parts = line.splitn(3, '\t');
        if let (Some(added), Some(removed), Some(path)) = (parts.next(), parts.next(), parts.next())
        {
            // `-` for a binary file.
            t.file(
                path,
                added.parse().unwrap_or(0),
                removed.parse().unwrap_or(0),
            );
        }
    }
    t
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::history::tests::{commit, run, temp_repo};

    /// An empty folder of its own for a test's data.
    pub fn temp_dir(test: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("gitstat-{test}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Every file under the repo's git dir, with what is in it. Not its time: git renews the
    /// one of an object it would have written again.
    pub fn on_disk(dir: &Path) -> Vec<(PathBuf, Vec<u8>)> {
        let mut all = Vec::new();
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            match e.path().is_dir() {
                true => all.extend(on_disk(&e.path())),
                false => all.push((e.path(), std::fs::read(e.path()).unwrap())),
            }
        }
        all.sort();
        all
    }

    /// A clone of `origin` in `dir` that has every commit, and no file.
    pub fn partial_clone(origin: &Path, dir: &Path) -> PathBuf {
        run(origin, &["config", "uploadpack.allowFilter", "true"]);
        let url = format!("file://{}", origin.to_string_lossy().replace('\\', "/"));
        let clone = ["clone", "-q", "--no-checkout", "--filter=blob:none"];
        run(dir, &[&clone[..], &[&url, "clone"]].concat());
        dir.join("clone")
    }

    fn arrive(store: &mut Store, repo: &Path, now: i64) -> Vec<Entry> {
        let from = store.journal.next_at_least(0);
        let status = git::check_repo(repo.parent().unwrap(), repo, false);
        let place = Place::of(&status).unwrap();
        store.arrived(&place, &status, now).unwrap();
        store.flush(now);
        let new = store.journal.entries().iter().filter(|e| e.seq >= from);
        new.cloned().collect()
    }

    fn subjects(entries: &[Entry]) -> Vec<&str> {
        entries.iter().map(|e| e.subject.as_str()).collect()
    }

    /// A commit now, so the first read's week holds it.
    fn commit_now(repo: &Path, msg: &str) {
        run(repo, &["commit", "-q", "--allow-empty", "-m", msg]);
    }

    fn write(repo: &Path, file: &str, text: &str, msg: &str) {
        let path = repo.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
        run(repo, &["add", "."]);
        commit_now(repo, msg);
    }

    #[test]
    fn enters_what_arrives_once_whatever_happens_to_the_branches() {
        let (dir, repo) = (temp_dir("journal-data"), temp_repo("journal"));
        let mut store = Store::open(&dir, 10);
        commit(&repo, "long ago", &mut 0);
        commit_now(&repo, "before");
        run(&repo, &["config", "user.email", "me@x"]);
        let first = arrive(&mut store, &repo, 10);
        assert_eq!(subjects(&first), ["before"], "only the last week");
        assert!(first[0].old && first[0].trunk);
        assert!(arrive(&mut store, &repo, 11).is_empty());

        // A new branch, with a test taken away and a manifest changed.
        run(&repo, &["checkout", "-q", "-b", "claude/fix"]);
        write(&repo, "tests/a.rs", "1\n2\n", "one");
        std::fs::remove_file(repo.join("tests/a.rs")).unwrap();
        let link = "https://claude.ai/code/session_1";
        let msg = format!("two\n\nClaude-Session: {link}");
        write(&repo, "Cargo.toml", "x\n", &msg);
        let new = arrive(&mut store, &repo, 12);
        assert_eq!(subjects(&new), ["one", "two"], "oldest first");
        let two = &new[1];
        assert_eq!((two.branch.as_str(), two.trunk), ("claude/fix", false));
        assert_eq!((two.who, two.session.as_deref()), (Who::Agent, Some(link)));
        let t = two.touched;
        assert_eq!((t.files, t.added, t.removed, t.tests), (2, 1, 2, -2));
        assert!(t.test_deleted && t.manifest && !two.old);

        // A second worktree of the repo brings nothing again.
        let tree = temp_dir("journal-tree");
        run(
            &repo,
            &["worktree", "add", "-q", "--detach", tree.to_str().unwrap()],
        );
        assert!(arrive(&mut store, &tree, 13).is_empty());

        // Amended in place (a force push): the same work under another id.
        run(
            &repo,
            &[
                "commit",
                "-q",
                "--amend",
                "--no-edit",
                "--reset-author",
                "--date=@5 +0000",
            ],
        );
        assert_eq!(
            arrive(&mut store, &repo, 14)[0].kind,
            Kind::Commit,
            "a new time is new work"
        );
        write(&repo, "b", "b", "base work");
        arrive(&mut store, &repo, 14);
        run(&repo, &["checkout", "-q", "-b", "moved", "main"]);
        commit_now(&repo, "main went on");
        run(&repo, &["cherry-pick", "claude/fix"]);
        let again = arrive(&mut store, &repo, 15);
        assert_eq!(subjects(&again), ["main went on", "base work"]);
        assert_eq!(again[1].kind, Kind::Rewritten);

        // A branch deleted, its commits thrown away, then a commit by you.
        run(&repo, &["branch", "-q", "-D", "claude/fix"]);
        run(&repo, &["reflog", "expire", "--expire=now", "--all"]);
        run(
            &repo,
            &["-c", "gc.pruneExpire=now", "gc", "-q", "--prune=now"],
        );
        run(&repo, &["config", "user.email", "t@t"]);
        store.me.clear();
        commit_now(&repo, "by hand");
        let mine = arrive(&mut store, &repo, 16);
        assert_eq!(subjects(&mine), ["by hand"]);
        assert!(mine[0].own);

        // A merge into main, whose own commits were read before.
        run(&repo, &["checkout", "-q", "main"]);
        run(
            &repo,
            &["merge", "-q", "--no-ff", "-m", "merge it", "moved"],
        );
        let merged = arrive(&mut store, &repo, 17);
        assert_eq!(subjects(&merged), ["merge it"]);
        assert!(merged[0].kind == Kind::Merge && merged[0].trunk);

        // Started again: all of it is still there, and nothing comes in twice.
        let mut later = Store::open(&dir, 18);
        assert_eq!(later.journal.entries(), store.journal.entries());
        assert!(arrive(&mut later, &repo, 18).is_empty());
        for d in [dir, repo, tree] {
            let _ = std::fs::remove_dir_all(d);
        }
    }

    #[test]
    fn main_commits_arent_put_down_to_a_branch_made_from_them() {
        let (dir, repo) = (temp_dir("journal-main-data"), temp_repo("journal-main"));
        let mut store = Store::open(&dir, 1);
        commit_now(&repo, "root");
        arrive(&mut store, &repo, 1);
        commit_now(&repo, "m1");
        run(&repo, &["checkout", "-q", "-b", "side"]);
        commit_now(&repo, "s1");
        run(&repo, &["checkout", "-q", "main"]);
        commit_now(&repo, "m2");
        let new = arrive(&mut store, &repo, 2);
        let by: Vec<(&str, &str)> = new
            .iter()
            .map(|e| (e.subject.as_str(), e.branch.as_str()))
            .collect();
        assert_eq!(by, [("m1", "main"), ("m2", "main"), ("s1", "side")]);
        for d in [dir, repo] {
            let _ = std::fs::remove_dir_all(d);
        }
    }

    /// Counting lines takes the files' contents, which nobody asked gitstat to download.
    #[test]
    fn a_partial_clones_commits_come_in_and_nothing_is_downloaded() {
        let (dir, origin) = (
            temp_dir("journal-partial"),
            temp_repo("journal-partial-origin"),
        );
        write(&origin, "a", "1\n", "one");
        write(&origin, "a", "2\n", "two");
        let repo = partial_clone(&origin, &dir);
        let before = on_disk(&repo.join(".git/objects"));
        let mut store = Store::open(&dir.join("data"), 1);
        let new = arrive(&mut store, &repo, 1);
        assert!(on_disk(&repo.join(".git/objects")) == before);
        assert_eq!(subjects(&new), ["one", "two"]);
        assert!(new.iter().all(|e| e.touched == Touched::default()));
        for d in [dir, origin] {
            let _ = std::fs::remove_dir_all(d);
        }
    }

    #[test]
    fn commits_come_in_without_counts_when_counting_takes_too_long() {
        let (dir, repo) = (temp_dir("journal-slow-data"), temp_repo("journal-slow"));
        write(&repo, "a", "1\n", "one");
        let mut store = Store::open(&dir, 1);
        git::calls::stick(&repo, Some("log --numstat"));
        let new = arrive(&mut store, &repo, 1);
        git::calls::stick(&repo, None);
        assert_eq!(subjects(&new), ["one"]);
        assert_eq!(new[0].touched, Touched::default());
        for d in [dir, repo] {
            let _ = std::fs::remove_dir_all(d);
        }
    }

    #[test]
    fn a_torn_or_odd_file_loses_only_its_bad_lines() {
        let (dir, repo) = (temp_dir("journal-torn-data"), temp_repo("journal-torn"));
        let mut store = Store::open(&dir, 1);
        commit_now(&repo, "root");
        arrive(&mut store, &repo, 1);
        let file = dir.join(FILE);
        let good = std::fs::read(&file).unwrap();
        let mut torn = good.clone();
        torn.extend_from_slice(b"{\"n\": 7, \"re\xff");
        std::fs::write(&file, &torn).unwrap();
        let mut store = Store::open(&dir, 2);
        assert_eq!(std::fs::read(&file).unwrap(), good);
        commit_now(&repo, "next");
        assert_eq!(subjects(&arrive(&mut store, &repo, 2)), ["next"]);
        assert_eq!(Store::open(&dir, 3).journal.entries().len(), 2);
        // Old entries go at the next start.
        assert!(
            Store::open(&dir, 3 + KEEP_SECS)
                .journal
                .entries()
                .is_empty()
        );
        assert!(std::fs::read(&file).unwrap().is_empty());
        std::fs::write(dir.join(TIPS_FILE), "{").unwrap();
        assert!(Store::open(&dir, 4).tips.is_empty());
        for d in [dir, repo] {
            let _ = std::fs::remove_dir_all(d);
        }
    }

    #[test]
    fn pull_requests_are_told_once_and_the_first_read_is_no_news() {
        let dir = temp_dir("journal-prs");
        let at = "2026-11-01T00:00:00Z";
        let now = unix_time(at).unwrap() + 60;
        let mut store = Store::open(&dir, now);
        let pr = |number: u64, state, checks| Pr {
            number,
            state,
            checks,
            merged_at: at.into(),
            merge_oid: format!("m{number}"),
            head_oid: "h1".into(),
            ..crate::github::tests_pr()
        };
        let mut prs = vec![pr(1, PrState::Merged, Checks::None)];
        assert!(store.pulls("o/r", &prs, now));
        assert!(!store.pulls("o/r", &prs, now), "once");
        prs.push(pr(2, PrState::Merged, Checks::None));
        prs.push(pr(3, PrState::Open, Checks::Failing));
        prs.push(pr(4, PrState::Closed, Checks::Failing));
        assert!(store.pulls("o/r", &prs, now + 1));
        // Failing on the same head is the same news; on another it is new.
        assert!(!store.pulls("o/r", &prs, now + 2));
        prs[2].head_oid = "h2".into();
        assert!(store.pulls("o/r", &prs, now + 3));
        let got: Vec<(bool, i64)> = store
            .journal
            .entries()
            .iter()
            .map(|e| (e.old, e.time))
            .collect();
        let merged = now - 60;
        assert_eq!(
            got,
            [
                (true, merged),
                (false, merged),
                (false, now + 1),
                (false, now + 3)
            ]
        );
        assert!(store.journal.merge_oids().contains("m2"));
        // Merged long before: not dug up again.
        assert!(!store.pulls("o/new", &prs[..1], now + KEEP_SECS));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_quiet_repo_isnt_new_again_after_a_restart() {
        let (dir, repo) = (temp_dir("journal-quiet-data"), temp_repo("journal-quiet"));
        let mut store = Store::open(&dir, 1);
        commit_now(&repo, "root");
        arrive(&mut store, &repo, 1);
        // There all along, though nothing came.
        let common = std::fs::canonicalize(repo.join(".git")).unwrap();
        store.still_there([common.as_path()].into_iter(), KEEP_SECS);
        store.flush(KEEP_SECS);
        let mut store = Store::open(&dir, KEEP_SECS + 100);
        commit_now(&repo, "while it was off");
        let new = arrive(&mut store, &repo, KEEP_SECS + 100);
        assert_eq!(subjects(&new), ["while it was off"]);
        assert!(!new[0].old);
        for d in [dir, repo] {
            let _ = std::fs::remove_dir_all(d);
        }
    }

    #[test]
    fn a_journal_that_grew_too_big_is_cut_not_lost() {
        let dir = temp_dir("journal-big");
        let mut store = Store::open(&dir, 1);
        let entry = |i: usize| Entry {
            id: format!("c{i}"),
            repo: "r".into(),
            seen: 1,
            ..Default::default()
        };
        store.enter((0..22_001).map(entry).collect());
        store.flush(1);
        let kept = store.journal.entries().len();
        assert!(kept < 22_001 && kept > 10_000, "{kept}");
        let file = dir.join(FILE);
        let text = std::fs::read_to_string(&file).unwrap();
        assert_eq!(text.lines().count(), kept);
        // Of a file larger than is read, the end, by whole lines.
        let (end, all) = read_end(&file, 1_000).unwrap();
        assert!(!all && end.len() <= 1_000);
        let end = String::from_utf8(end).unwrap();
        assert!(end.lines().count() > 1 && text.ends_with(&end));
        assert!(end.lines().all(|l| Entry::from_line(l).is_some()));
        assert!(read_end(&file, MAX_BYTES).unwrap().1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_drive_that_is_gone_brings_nothing_back_as_new() {
        let (dir, repo) = (temp_dir("journal-gone-data"), temp_repo("journal-gone"));
        let mut store = Store::open(&dir, 1);
        commit_now(&repo, "root");
        arrive(&mut store, &repo, 1);
        let mut status = git::check_repo(repo.parent().unwrap(), &repo, false);
        let place = Place::of(&status).unwrap();
        let tips = std::mem::take(&mut status.tips);
        assert_eq!(store.arrived(&place, &status, 2), Ok(false));
        status.tips = tips;
        assert_eq!(store.arrived(&place, &status, 3), Ok(false));
        for d in [dir, repo] {
            let _ = std::fs::remove_dir_all(d);
        }
    }
}
