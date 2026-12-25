//! A repo's tree as the snapshot keeps it (snapshot.rs): what git or GitHub
//! was asked for, from which the layout is worked out again.

use super::{RepoGraph, bands, find_head};
use crate::github::RemoteHistory;
use crate::graph::{Context, Layout};
use crate::history::{self, Commit, Ref, Stash, Tips};
use crate::repo_config::Stamp;
use crate::repo_info::{self, Branch, Checkout, Info, Merge, Setup, Worktree};
use crate::repo_refs::{self, Line, RefRead};
use gitstat_core::who::{Who, session_link};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;

/// The commits kept of each repo: what a first load reads.
pub const COMMITS: usize = history::PAGE_SIZE;

#[derive(Serialize, Deserialize)]
pub enum Saved {
    Local(Box<Local>),
    /// A GitHub repo with no clone here.
    Remote {
        web: String,
        default_branch: Option<String>,
        /// Each branch and its commit.
        branches: Vec<(String, String)>,
        commits: Commits,
    },
}

#[derive(Serialize, Deserialize)]
pub struct Local {
    commits: Commits,
    end: bool,
    lines: Vec<LineRow>,
    head: Option<String>,
    head_branch: Option<String>,
    /// The default branch's full refname, then its short one and commit.
    default: Option<String>,
    default_branch: Option<String>,
    default_tip: Option<String>,
    checkout: Checkout,
    /// How many local and remote branches there are.
    counts: (usize, usize),
    last_merge: Option<Merge>,
    branches: Vec<BranchRow>,
    unpushed: Vec<String>,
    unpulled: Vec<String>,
    web: Option<String>,
    worktrees: Vec<Worktree>,
    /// Which of the worktrees are other than the repo's own folder: telling
    /// takes the disk, which a start doesn't wait for.
    others: Vec<usize>,
    worktree_files: Option<Vec<String>>,
    config: Option<Stamp>,
    stashes: Vec<Stash>,
    stash_log: Option<String>,
    /// The commit times that `lines` doesn't have.
    dates: Vec<(String, i64)>,
}

/// Name, id, target when it isn't the id, time, symref and upstream.
type LineRow = (String, String, String, Option<i64>, String, String);
/// Name, local, remote, merged and time.
type BranchRow = (String, bool, bool, bool, i64);
/// Id, parents parted by spaces, its maker's place, time, subject and message.
type Row = (String, String, usize, i64, String, String);

/// Commits, with who made them told once.
#[derive(Serialize, Deserialize)]
pub struct Commits {
    makers: Vec<Maker>,
    rows: Vec<Row>,
}

/// Author, address, what they are, and the agent's session.
#[derive(Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
struct Maker(
    String,
    String,
    #[serde(with = "WhoDef")] Who,
    Option<String>,
);

#[derive(Serialize, Deserialize)]
#[serde(remote = "Who")]
enum WhoDef {
    Agent,
    Bot,
    Person,
}

impl Commits {
    fn of(commits: &[Commit]) -> Commits {
        let mut makers = Vec::new();
        let mut places = HashMap::new();
        let rows = commits
            .iter()
            .map(|c| {
                let maker = Maker(c.author.clone(), c.email.clone(), c.who, c.session.clone());
                let place = *places.entry(maker).or_insert_with_key(|m| {
                    makers.push(m.clone());
                    makers.len() - 1
                });
                let (id, parents) = (c.id.clone(), c.parents.join(" "));
                (
                    id,
                    parents,
                    place,
                    c.time,
                    c.subject.clone(),
                    c.message.clone(),
                )
            })
            .collect();
        Commits { makers, rows }
    }

    /// `None` when a row names a maker that isn't there.
    fn restore(self) -> Option<Vec<Commit>> {
        let commit = |(id, parents, maker, time, subject, message): Row| {
            let Maker(author, email, who, session) = self.makers.get(maker)?.clone();
            Some(Commit {
                id,
                parents: parents.split_whitespace().map(str::to_string).collect(),
                author,
                email,
                who,
                // It is opened with a click: only ever a session's page.
                session: session.as_deref().and_then(session_link),
                time,
                subject,
                message,
            })
        };
        self.rows.into_iter().map(commit).collect()
    }
}

fn sorted(ids: &HashSet<String>) -> Vec<String> {
    let mut ids: Vec<String> = ids.iter().cloned().collect();
    ids.sort_unstable();
    ids
}

impl RepoGraph {
    /// What to keep of `repo`'s tree. The same tree is always the same.
    pub fn save(&self, repo: &Path) -> Saved {
        let kept = &self.commits[..self.commits.len().min(COMMITS)];
        let commits = Commits::of(kept);
        if crate::github::remote_slug(repo).is_some() {
            return self.save_remote(commits);
        }
        let row = |l: &Line| {
            let target = if l.target == l.id { "" } else { &l.target };
            let (symref, upstream) = (l.symref.clone(), l.upstream.clone());
            (
                l.name.clone(),
                l.id.clone(),
                target.to_string(),
                l.time,
                symref,
                upstream,
            )
        };
        let known = self.tips().dates();
        let mut dates: Vec<(String, i64)> = self
            .dates
            .iter()
            .filter(|(id, time)| known.get(*id) != Some(time))
            .map(|(id, time)| (id.clone(), *time))
            .collect();
        dates.sort_unstable();
        let info = &self.info;
        let place = |w: &Worktree| info.worktrees.iter().position(|o| o == w);
        Saved::Local(Box::new(Local {
            commits,
            end: self.end && kept.len() == self.commits.len(),
            lines: self.read.lines.iter().map(row).collect(),
            head: self.read.refs.head.clone(),
            head_branch: self.read.refs.head_branch.clone(),
            default: self.read.default.clone(),
            default_branch: info.default_branch.clone(),
            default_tip: info.default_tip.clone(),
            checkout: info.checkout.clone(),
            counts: (info.local_branches, info.remote_branches),
            last_merge: info.last_merge.clone(),
            branches: info
                .branches
                .iter()
                .map(|b| (b.name.clone(), b.local, b.remote, b.merged, b.time))
                .collect(),
            unpushed: sorted(&info.unpushed),
            unpulled: sorted(&info.unpulled),
            web: info.web.clone(),
            worktrees: info.worktrees.clone(),
            others: self.others.iter().filter_map(place).collect(),
            worktree_files: self.setup.files.clone(),
            config: self.setup.config.clone(),
            stashes: self.stashes.clone(),
            // One that isn't text is read again.
            stash_log: (self.stash_log.clone()).and_then(|log| String::from_utf8(log).ok()),
            dates,
        }))
    }

    fn save_remote(&self, commits: Commits) -> Saved {
        let default_branch = self.ctx.refs.head_branch.clone();
        let names = self.info.branches.iter().map(|b| &b.name);
        let branches = default_branch.iter().chain(names);
        let tip = |name: &String| {
            let id = self.ctx.refs.tip(&Ref::Remote(format!("origin/{name}")))?;
            Some((name.clone(), id.to_string()))
        };
        Saved::Remote {
            web: self.info.web.clone().unwrap_or_default(),
            branches: branches.filter_map(tip).collect(),
            default_branch,
            commits,
        }
    }

    fn tips(&self) -> Tips<'_> {
        Tips {
            refs: &self.read,
            worktrees: &self.tips,
        }
    }

    /// Each local and remote-tracking branch and its commit, as a check has
    /// them.
    pub fn branch_tips(&self) -> Vec<(String, String)> {
        let lines = self.read.branch_lines();
        lines.map(|l| (l.name.clone(), l.id.clone())).collect()
    }
}

impl Saved {
    /// The tree this was kept of, laid out anew. `None` when it doesn't add
    /// up.
    pub fn restore(self) -> Option<RepoGraph> {
        match self {
            Saved::Local(local) => local.restore(),
            Saved::Remote {
                web,
                default_branch,
                branches,
                commits,
            } => {
                let history = RemoteHistory {
                    default_branch,
                    branches,
                    commits: commits.restore()?,
                };
                Some(RepoGraph::from_remote(history, web))
            }
        }
    }
}

impl Local {
    fn restore(self) -> Option<RepoGraph> {
        let commits = self.commits.restore()?;
        let line = |(name, id, target, time, symref, upstream): LineRow| Line {
            target: if target.is_empty() {
                id.clone()
            } else {
                target
            },
            name,
            id,
            time,
            symref,
            upstream,
        };
        let lines: Vec<Line> = self.lines.into_iter().map(line).collect();
        let mut refs = repo_refs::graph_refs(&lines);
        refs.head = self.head;
        refs.head_branch = self.head_branch;
        let branch = |(name, local, remote, merged, time): BranchRow| Branch {
            name,
            local,
            remote,
            merged,
            time,
        };
        let info = Info {
            checkout: self.checkout,
            worktrees: self.worktrees,
            local_branches: self.counts.0,
            remote_branches: self.counts.1,
            default_branch: self.default_branch,
            default_tip: self.default_tip,
            last_merge: self.last_merge,
            branches: self.branches.into_iter().map(branch).collect(),
            unpushed: self.unpushed.into_iter().collect(),
            unpulled: self.unpulled.into_iter().collect(),
            web: self.web,
        };
        let read = RefRead {
            lines: Arc::new(lines),
            refs,
            default: self.default,
            branches: info.branches.clone(),
            partial: false,
        };
        let ctx = Context {
            default_branch: info.default_branch.clone(),
            default_tip: info.default_tip.clone(),
            unpushed: info.unpushed.clone(),
            unpulled: info.unpulled.clone(),
            refs: read.refs.clone(),
        };
        let mut layout = Layout::new(&ctx);
        layout.push(&commits, &ctx);
        let other = |i: usize| info.worktrees.get(i).cloned();
        let others: Vec<Worktree> = self.others.into_iter().map(other).collect::<Option<_>>()?;
        let mut graph = RepoGraph {
            prs: Default::default(),
            bands: bands(&others, &commits, &layout),
            others,
            head_row: find_head(&commits, &ctx, 0),
            tips: repo_info::worktree_tips(&info.worktrees, read.refs.head.as_deref()),
            setup: Setup {
                worktrees: info.worktrees.clone(),
                files: self.worktree_files,
                config: self.config,
            },
            commits,
            layout,
            ctx,
            info,
            stashes: self.stashes,
            end: self.end,
            read,
            dates: HashMap::new(),
            moved: Default::default(),
            stash_log: self.stash_log.map(String::into_bytes),
        };
        graph.dates = graph.tips().dates();
        graph.dates.extend(self.dates);
        Some(graph)
    }
}

#[cfg(test)]
mod tests {
    use super::super::More;
    use super::*;
    use crate::history::tests::{commit, run, temp_repo};

    /// Through its text and back.
    fn again(g: &RepoGraph, repo: &Path) -> RepoGraph {
        let text = serde_json::to_string(&g.save(repo)).unwrap();
        let same = serde_json::to_string(&g.save(repo)).unwrap();
        assert_eq!(text, same, "written again only when something changed");
        let saved: Saved = serde_json::from_str(&text).unwrap();
        saved.restore().unwrap()
    }

    fn assert_same(a: &RepoGraph, b: &RepoGraph) {
        assert_eq!(a.commits, b.commits);
        let layout = |g: &RepoGraph| {
            let l = &g.layout;
            format!("{:?}", (&l.nodes, &l.edges, &l.branches, l.width))
        };
        assert_eq!(layout(a), layout(b));
        assert_eq!(a.ctx.refs, b.ctx.refs);
        assert_eq!(a.ctx.default_branch, b.ctx.default_branch);
        assert_eq!(a.ctx.default_tip, b.ctx.default_tip);
        assert_eq!(a.ctx.unpushed, b.ctx.unpushed);
        assert_eq!(a.ctx.unpulled, b.ctx.unpulled);
        assert_eq!(a.info, b.info);
        assert_eq!(a.stashes, b.stashes);
        assert_eq!(a.stash_log, b.stash_log);
        assert_eq!((a.end, a.head_row), (b.end, b.head_row));
        assert_eq!(a.tips, b.tips);
        assert_eq!(a.read, b.read);
        assert_eq!(a.setup, b.setup);
        assert_eq!(a.dates, b.dates);
        assert_eq!(a.bands, b.bands);
        assert_eq!(a.others, b.others);
    }

    /// A repo with a bit of everything a tree is read from.
    fn busy_repo(test: &str) -> std::path::PathBuf {
        let dir = temp_repo(test);
        let mut n = 0;
        std::fs::write(dir.join("f"), "a").unwrap();
        run(&dir, &["add", "f"]);
        for i in 0..6 {
            commit(&dir, &format!("c{i} \"quoted\" ⬆\n\nbody"), &mut n);
        }
        run(&dir, &["branch", "side", "HEAD~2"]);
        run(&dir, &["update-ref", "refs/remotes/origin/main", "HEAD~1"]);
        run(&dir, &["update-ref", "refs/remotes/origin/new", "HEAD~3"]);
        let head = "refs/remotes/origin/HEAD";
        run(&dir, &["symbolic-ref", head, "refs/remotes/origin/main"]);
        let url = "https://github.com/o/r";
        run(&dir, &["config", "remote.origin.url", url]);
        let refspec = "+refs/heads/*:refs/remotes/origin/*";
        run(&dir, &["config", "remote.origin.fetch", refspec]);
        run(&dir, &["branch", "--set-upstream-to=origin/main"]);
        run(&dir, &["tag", "-a", "-m", "tag", "v1", "HEAD~1"]);
        std::fs::write(dir.join("f"), "b").unwrap();
        run(&dir, &["stash"]);
        let wt = dir.with_extension("wt");
        let _ = std::fs::remove_dir_all(&wt);
        run(
            &dir,
            &["worktree", "add", "-q", "--detach", wt.to_str().unwrap()],
        );
        commit(
            &wt,
            "Agent's\n\nCo-Authored-By: Claude <noreply@anthropic.com>",
            &mut n,
        );
        run(&dir, &["merge", "-q", "--no-ff", "-m", "merge", "side"]);
        dir
    }

    fn remove(dir: &Path) {
        let _ = std::fs::remove_dir_all(dir.with_extension("wt"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_restored_tree_is_the_one_a_fresh_load_gives() {
        let dir = busy_repo("saved-same");
        let fresh = RepoGraph::load(&dir, None, 50).unwrap().unwrap();
        assert!(fresh.stashes.len() == 1 && fresh.bands.len() == 1 && fresh.end);
        assert!(!fresh.info.unpushed.is_empty() && fresh.info.web.is_some());
        let restored = again(&fresh, &dir);
        assert_same(&restored, &fresh);
        assert_eq!(restored.branch_tips().len(), 4);

        // A first page, then the next: the layout goes on as it would have.
        let mut part = RepoGraph::load(&dir, None, 3).unwrap().unwrap();
        let mut restored = again(&part, &dir);
        for g in [&mut part, &mut restored] {
            match g.more(&dir, 50).unwrap() {
                More::Page(c, end) => g.append(c, end),
                More::Reload => panic!("history didn't move"),
            }
        }
        assert_same(&restored, &part);
        remove(&dir);
    }

    /// A check that finds the refs the tree was read from asks git nothing
    /// for it; one that finds more reads only that.
    #[test]
    fn a_check_keeps_the_restored_tree_until_something_moved() {
        let dir = busy_repo("saved-kept");
        let g = RepoGraph::load(&dir, None, 50).unwrap().unwrap();
        let restored = again(&g, &dir);
        let status = crate::git::check_repo(&dir, &dir, false);
        assert_eq!(status.tips, restored.branch_tips());
        crate::git::calls::take(&dir);
        assert!(
            RepoGraph::load(&dir, Some(&restored), 50)
                .unwrap()
                .is_none()
        );
        assert_eq!(crate::git::calls::take(&dir), Vec::<String>::new());

        commit(&dir, "later", &mut 100);
        crate::git::check_repo(&dir, &dir, false);
        let next = RepoGraph::load(&dir, Some(&restored), 50).unwrap().unwrap();
        let logs = crate::git::calls::take(&dir);
        assert!(!logs.iter().any(|c| c.contains("--all")), "{logs:?}");
        let fresh = RepoGraph::load(&dir, None, 50).unwrap().unwrap();
        assert_same(&next, &fresh);
        remove(&dir);
    }

    #[test]
    fn only_the_newest_commits_are_kept() {
        let dir = temp_repo("saved-long");
        let mut n = 0;
        commit(&dir, "first", &mut n);
        let mut g = RepoGraph::load(&dir, None, 10).unwrap().unwrap();
        let first = g.commits[0].clone();
        let long = (0..COMMITS + 40).map(|i| Commit {
            id: format!("{i:040}"),
            parents: vec![format!("{:040}", i + 1)],
            ..first.clone()
        });
        g.commits = long.collect();
        let restored = again(&g, &dir);
        assert_eq!(restored.commits, g.commits[..COMMITS]);
        assert!(g.end && !restored.end, "there is more to read");
        assert_eq!(restored.layout.nodes.len(), COMMITS);
        remove(&dir);
    }

    #[test]
    fn a_tree_from_github_comes_back_whole() {
        let c = |id: &str, parents: &[&str]| Commit {
            id: id.into(),
            parents: parents.iter().map(|p| p.to_string()).collect(),
            message: format!("{id}\n\nbody"),
            ..Default::default()
        };
        let history = RemoteHistory {
            default_branch: Some("main".into()),
            branches: vec![
                ("main".into(), "m".into()),
                ("same".into(), "m".into()),
                ("wip".into(), "w".into()),
            ],
            commits: vec![c("w", &["m"]), c("m", &["r"]), c("r", &[])],
        };
        let g = RepoGraph::from_remote(history, "https://github.com/o/r".into());
        let path = crate::github::remote_path("o/r");
        assert_same(&again(&g, &path), &g);
    }

    #[test]
    fn what_does_not_add_up_is_no_tree() {
        let dir = temp_repo("saved-odd");
        commit(&dir, "one", &mut 0);
        let g = RepoGraph::load(&dir, None, 10).unwrap().unwrap();
        let odd = |change: fn(&mut Local)| {
            let Saved::Local(mut local) = g.save(&dir) else {
                panic!("a clone's")
            };
            change(&mut local);
            Saved::Local(local).restore()
        };
        assert!(odd(|_| ()).is_some());
        assert!(odd(|l| l.commits.makers.clear()).is_none());
        assert!(odd(|l| l.others.push(7)).is_none());
        // Only a session's page is ever opened from a commit.
        let g = odd(|l| l.commits.makers[0].3 = Some("https://evil.example".into()));
        assert_eq!(g.unwrap().commits[0].session, None);
        remove(&dir);
    }
}
