//! Commits grouped into runs of work: one session (or author) on one branch with no long pause.

use crate::flags::{Flag, Touched};
use crate::journal::{Entry, Kind};
use crate::who::Who;
use std::collections::{HashMap, HashSet};

/// A pause longer than this ends a run.
pub const GAP_SECS: i64 = 45 * 60;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Run {
    /// The repo's key.
    pub repo: String,
    pub branch: String,
    pub who: Who,
    pub session: Option<String>,
    /// The first and last commit's time.
    pub start: i64,
    pub end: i64,
    pub commits: u32,
    pub touched: Touched,
    pub flags: Vec<Flag>,
    /// The newest commit's subject, or the merged pull request's title.
    pub subject: String,
    /// Its commits, oldest first, to light on the trees.
    pub ids: Vec<String>,
    /// A merge into the default branch rather than work, with its pull request when known.
    pub merge: Option<Merge>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Merge {
    Pr(u64),
    /// Merged by git alone.
    Plain,
}

/// The runs of `entries`, the last to end first. `merges` are the commits pull requests were
/// merged as ([`crate::journal::Journal::merge_oids`]): those are the merge, not work again.
/// `has_prs` says whether a repo's pull requests are known: without them nobody can say a commit
/// went to the default branch without one.
pub fn runs<'a>(
    entries: impl Iterator<Item = &'a Entry>,
    merges: &HashSet<&str>,
    has_prs: impl Fn(&str) -> bool,
) -> Vec<Run> {
    let mut sorted: Vec<&Entry> = entries.collect();
    sorted.sort_by_key(|e| (e.time, e.seq));
    let mut done: Vec<Run> = Vec::new();
    // The run each worker has open on each branch, by its place in `done`.
    let mut open: HashMap<(&str, &str, &str), usize> = HashMap::new();
    for e in sorted {
        let merge = match &e.kind {
            Kind::Merged { number, .. } => Some(Merge::Pr(*number)),
            Kind::Merge if e.trunk && !merges.contains(e.id.as_str()) => Some(Merge::Plain),
            Kind::Merge | Kind::Failing { .. } => continue,
            Kind::Commit | Kind::Rewritten if merges.contains(e.id.as_str()) => continue,
            Kind::Commit | Kind::Rewritten => None,
        };
        let by = e.session.as_deref().unwrap_or(&e.author);
        let key = (e.repo.as_str(), e.branch.as_str(), by);
        let current = open
            .get(&key)
            .copied()
            .filter(|&i| merge.is_none() && e.time - done[i].end <= GAP_SECS);
        let at = current.unwrap_or_else(|| {
            done.push(Run {
                repo: e.repo.clone(),
                branch: e.branch.clone(),
                who: e.who,
                session: e.session.clone(),
                start: e.time,
                end: e.time,
                commits: 0,
                touched: Touched::default(),
                flags: Vec::new(),
                subject: String::new(),
                ids: Vec::new(),
                merge,
            });
            done.len() - 1
        });
        let run = &mut done[at];
        run.end = e.time;
        run.subject = e.subject.clone();
        if merge.is_some() {
            continue;
        }
        open.insert(key, at);
        run.ids.push(e.id.clone());
        if e.kind == Kind::Rewritten {
            run.flags = vec![Flag::Rewritten];
            continue;
        }
        run.commits += 1;
        run.touched.add(&e.touched);
        // GitHub writes `(#12)` behind a squash merge's subject.
        let from_pr = e.subject.ends_with(')') && e.subject.contains("(#");
        if e.trunk && !from_pr && has_prs(&e.repo) && !run.flags.contains(&Flag::StraightToMain) {
            run.flags.push(Flag::StraightToMain);
        }
    }
    // A branch that was only rebased did no new work.
    done.retain(|r| r.merge.is_some() || r.commits > 0);
    for run in &mut done {
        let mut flags = run.touched.flags();
        flags.append(&mut run.flags);
        run.flags = flags;
    }
    done.sort_by_key(|r| std::cmp::Reverse((r.end, r.start)));
    done
}

/// Text from a commit or a pull request, safe to paste as Markdown: one line, at most 200
/// characters, nothing that formats, links, or pings an `@name`.
pub fn escape(text: &str) -> String {
    let mut out = String::new();
    for c in crate::journal::plain(text).chars() {
        match c {
            // In code, so it is no mention wherever it is pasted.
            '@' => out.push_str("`@`"),
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '\\' | '`' | '*' | '_' | '[' | ']' | '(' | ')' | '>' | '#' | '!' | '|' | '~' | ':' => {
                out.push('\\');
                out.push(c);
            }
            c => out.push(c),
        }
    }
    out
}

/// `runs` as Markdown: a heading per repo, in the order they come, and a line per run. `name`
/// and `link` give a repo's name and a run's page.
pub fn markdown(
    runs: &[Run],
    name: impl Fn(&str) -> String,
    link: impl Fn(&Run) -> Option<String>,
) -> String {
    let mut repos: Vec<&str> = Vec::new();
    for r in runs {
        if !repos.contains(&r.repo.as_str()) {
            repos.push(&r.repo);
        }
    }
    let mut out = String::new();
    for repo in repos {
        out.push_str(&format!("## {}\n", escape(&name(repo))));
        for r in runs.iter().filter(|r| r.repo == repo) {
            let did = match r.merge {
                Some(Merge::Pr(n)) => format!("merged as pull request {n}"),
                Some(Merge::Plain) => "merged".to_string(),
                None => {
                    let s = if r.commits == 1 { "" } else { "s" };
                    let t = &r.touched;
                    format!("{} commit{s}, +{} −{}", r.commits, t.added, t.removed)
                }
            };
            let flags: String = r.flags.iter().map(|f| format!(", {}", f.words())).collect();
            // Only addresses that can't end the link early.
            let page =
                link(r).filter(|l| l.starts_with("https://") && !l.contains([')', ' ', '\n']));
            let title = match page {
                Some(l) => format!("[{}]({l})", escape(&r.subject)),
                None => escape(&r.subject),
            };
            out.push_str(&format!("- {title}: {did}{flags}\n"));
        }
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::journal::tests::commit;

    fn by(session: &str, id: &str, time: i64) -> Entry {
        Entry {
            session: Some(session.into()),
            ..commit("r", id, time)
        }
    }

    fn of(entries: &[Entry]) -> Vec<Run> {
        runs(entries.iter(), &HashSet::new(), |_| true)
    }

    #[test]
    fn a_pause_ends_a_run_to_the_second() {
        let one = of(&[by("s", "b", GAP_SECS), by("s", "a", 0)]);
        assert_eq!(one.len(), 1, "out of order, no longer than the gap");
        assert_eq!((one[0].start, one[0].end, one[0].commits), (0, GAP_SECS, 2));
        assert_eq!(one[0].ids, ["a", "b"]);
        assert_eq!(one[0].subject, "do b");
        assert_eq!(of(&[by("s", "a", 0), by("s", "b", GAP_SECS + 1)]).len(), 2);
        // Over midnight is one run.
        assert_eq!(of(&[by("s", "a", 86_390), by("s", "b", 86_410)]).len(), 1);
    }

    #[test]
    fn interleaved_agents_are_runs_of_their_own() {
        let e: Vec<Entry> = (0..6)
            .map(|i| by(["s", "t"][i % 2], &format!("c{i}"), i as i64 * 60))
            .collect();
        let r = of(&e);
        assert_eq!(r.len(), 2);
        assert_eq!((r[0].commits, r[1].commits), (3, 3));
        assert!(r[0].end > r[1].end);
    }

    #[test]
    fn a_merge_is_one_row_and_its_commit_no_work() {
        let mut squash = by("s", "sq", 100);
        squash.trunk = true;
        let mut event = commit("r", "merged:r#7", 101);
        event.kind = Kind::Merged {
            number: 7,
            oid: "sq".into(),
        };
        let mut plain = commit("r", "m", 50);
        (plain.kind, plain.trunk) = (Kind::Merge, true);
        let mut from_main = commit("r", "m2", 51);
        from_main.kind = Kind::Merge;
        let e = [squash, event, plain, from_main];
        let r = runs(e.iter(), &HashSet::from(["sq"]), |_| true);
        let merges: Vec<_> = r.iter().map(|r| r.merge).collect();
        assert_eq!(merges, [Some(Merge::Pr(7)), Some(Merge::Plain)]);
    }

    #[test]
    fn says_when_work_skipped_a_pull_request_or_was_rewritten() {
        let mut direct = by("s", "a", 0);
        direct.trunk = true;
        assert_eq!(
            of(std::slice::from_ref(&direct))[0].flags,
            [Flag::StraightToMain]
        );
        let unknown = runs([&direct].into_iter(), &HashSet::new(), |_| false);
        assert!(unknown[0].flags.is_empty(), "no pull requests read");
        direct.subject = "Add it (#12)".into();
        assert!(of(&[direct])[0].flags.is_empty());
        let mut again = by("s", "b", 5);
        again.kind = Kind::Rewritten;
        assert!(of(std::slice::from_ref(&again)).is_empty());
        let r = of(&[again, by("s", "c", 6)]);
        assert_eq!((r[0].commits, &r[0].flags[..]), (1, &[Flag::Rewritten][..]));
    }

    #[test]
    fn copied_text_formats_and_pings_nothing() {
        assert_eq!(escape("hi @olex"), "hi `@`olex");
        assert_eq!(escape("[x](y)"), "\\[x\\]\\(y\\)");
        assert_eq!(escape("a\n# b"), "a\\# b");
        assert_eq!(escape("<img>"), "&lt;img\\>");
        assert_eq!(escape("https://evil"), "https\\://evil");
        assert_eq!(escape(&"x".repeat(999)).len(), 200);
        let mut e = by("s", "a", 0);
        e.subject = "Fix *it*".into();
        let text = markdown(
            &of(&[e]),
            |_| "dev/r".into(),
            |_| Some("https://github.com/o/r/pull/1".into()),
        );
        assert_eq!(
            text,
            "## dev/r\n- [Fix \\*it\\*](https://github.com/o/r/pull/1): 1 commit, +0 −0\n\n"
        );
        let r = of(&[by("s", "a", 0)]);
        let bad = markdown(&r, |_| "r".into(), |_| Some("javascript:x".into()));
        assert!(!bad.contains("javascript"));
    }
}
