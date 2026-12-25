use super::*;
use crate::history::tests::{commit, run, temp_repo};

fn line(name: &str, id: &str) -> Line {
    Line {
        name: name.into(),
        id: id.into(),
        target: id.into(),
        ..Default::default()
    }
}

#[test]
fn parses_refs() {
    let out = "refs/heads/main\x1faaa\x1f\x1f17\x1f\x1frefs/remotes/origin/main\n\
               refs/notes/x\x1fbbb\x1f\x1f17\x1f\x1f\n\
               refs/remotes/origin/HEAD\x1faaa\x1f\x1f17\x1frefs/remotes/origin/main\x1f\n\
               refs/remotes/origin/main\x1faaa\x1f\x1f17\x1f\x1f\n\
               refs/tags/v1\x1fttt\x1fbbb\x1f18\x1f\x1f\n";
    let lines = parse(out);
    assert_eq!(lines[0].upstream, "refs/remotes/origin/main");
    assert_eq!(find(&lines, "refs/tags/v1").map(|l| l.time), Some(Some(18)));
    let refs = graph_refs(&lines);
    assert_eq!(
        refs.at("aaa"),
        [Ref::Local("main".into()), Ref::Remote("origin/main".into())]
    );
    // An annotated tag is filed under the commit, not the tag object.
    assert_eq!(refs.at("bbb"), [Ref::Tag("v1".into())]);
    assert!(refs.at("ttt").is_empty());
    assert_eq!(refs.tip(&Ref::Tag("v1".into())), Some("bbb"));
}

#[test]
fn parses_how_far_ahead_a_branch_is() {
    let l = |s: &str| {
        let line = s.replacen('|', "\x1faaa\x1f", 1);
        parse_track(&line).map(|((name, id), ahead)| {
            assert_eq!(id, "aaa");
            (name.to_string(), ahead)
        })
    };
    let is = |name: &str, n: u32| Some((name.to_string(), n));
    assert_eq!(l("refs/heads/main|[ahead 1]"), is("refs/heads/main", 1));
    assert_eq!(l("even|"), is("even", 0));
    assert_eq!(l("gone|[gone]"), is("gone", 0));
    assert_eq!(l("behind|[behind 4]"), is("behind", 0));
    assert_eq!(l("wip|[ahead 2, behind 1]"), is("wip", 2));
    assert_eq!(l("garbage"), None);
}

#[test]
fn reads_the_last_line_of_a_log() {
    let dir = temp_repo("refs-log");
    let log = dir.join("log");
    let entry = |t: i64, what: &str| format!("aaa bbb A B <a@b> {t} +0200\t{what}\n");
    let last = || last_line(&log).and_then(|l| reflog_time(&l));
    assert_eq!(last(), None);
    std::fs::write(&log, "").unwrap();
    assert_eq!(last(), None);
    std::fs::write(&log, entry(17, "one")).unwrap();
    assert_eq!(last(), Some(17));
    // A last line longer than one read, after many others.
    let mut text: String = (0..500).map(|t| entry(t, "x")).collect();
    text.push_str(&entry(99, &"y ".repeat(20_000)));
    std::fs::write(&log, text).unwrap();
    assert_eq!(last(), Some(99));
    // An entry with no message has no tab.
    assert_eq!(reflog_time("aaa bbb A <a@b> 5 +0000"), Some(5));
    let _ = std::fs::remove_dir_all(&dir);
}

/// HEAD's file says what git says, on a branch, detached, unborn and in a
/// linked worktree, and when it last moved.
#[test]
fn head_as_git_says() {
    let dir = temp_repo("refs-head");
    let read = |dir: &Path| {
        let read = RefRead::whole(dir).unwrap();
        let worked = last_worked(dir, &read);
        assert_eq!(worked, crate::repo_info::git_last_worked(dir));
        (read.refs.head, read.refs.head_branch)
    };
    assert_eq!(read(&dir), (None, Some("main".into())));
    let mut n = 0;
    commit(&dir, "one", &mut n);
    run(&dir, &["checkout", "-q", "-b", "a/b"]);
    commit(&dir, "two", &mut n);
    let id = run(&dir, &["rev-parse", "HEAD"]);
    assert_eq!(read(&dir), (Some(id.clone()), Some("a/b".into())));
    let wt = dir.join("wt");
    run(
        &dir,
        &["worktree", "add", "-q", "--detach", wt.to_str().unwrap()],
    );
    assert_eq!(read(&wt), (Some(id), None));
    run(&dir, &["checkout", "-q", "--orphan", "new"]);
    assert_eq!(read(&dir), (None, Some("new".into())));
    let _ = std::fs::remove_dir_all(&dir);
}

/// One walk counts each branch as a walk of its own would, merges included,
/// and past the thirtieth branch too.
#[test]
fn never_pushed_branches_count_as_walked_alone() {
    let dir = temp_repo("refs-never-pushed");
    let mut n = 0;
    commit(&dir, "root", &mut n);
    run(&dir, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
    for i in 0..40 {
        let from = if i % 5 == 0 {
            "main".to_string()
        } else {
            format!("b{:02}", i - 1)
        };
        let name = format!("b{i:02}");
        run(&dir, &["checkout", "-q", "-b", &name, &from]);
        if i % 7 != 0 {
            commit(&dir, &name, &mut n);
        }
        if i % 6 == 5 {
            let other = format!("b{:02}", i / 2);
            run(&dir, &["merge", "-q", "--no-ff", "-m", "merge", &other]);
        }
    }
    run(&dir, &["checkout", "-q", "main"]);
    git::calls::take(&dir);
    let found = RefRead::whole(&dir).unwrap().unpushed(&dir).unwrap();
    let walks = |calls: Vec<String>| calls.iter().filter(|c| c.starts_with("rev-list")).count();
    assert_eq!(walks(git::calls::take(&dir)), 1);
    let alone: Vec<(String, u32)> = (0..40)
        .filter_map(|i| {
            let name = format!("b{i:02}");
            let args = ["rev-list", "--count", &name, "--not", "--remotes"];
            let count = run(&dir, &args).parse().unwrap();
            (count > 0).then_some((name, count))
        })
        .collect();
    assert_eq!(found, alone);
    assert!(found.len() > 30);
    // Nothing moved: not walked again.
    let again = RefRead::whole(&dir).unwrap().unpushed(&dir).unwrap();
    assert_eq!((again, walks(git::calls::take(&dir))), (found, 0));
    let _ = std::fs::remove_dir_all(&dir);
}

/// The kept answers about merged branches are git's own after each change.
#[test]
fn merged_branches_follow_every_change() {
    let dir = temp_repo("refs-merged");
    let mut n = 0;
    commit(&dir, "root", &mut n);
    let check = || {
        let read = RefRead::whole(&dir).unwrap();
        let mut merged: Vec<&str> = read
            .branches
            .iter()
            .filter(|b| b.merged)
            .map(|b| b.name.as_str())
            .collect();
        merged.sort_unstable();
        let format = "--format=%(refname:short)";
        let out = run(
            &dir,
            &["for-each-ref", format, "--merged=main", "refs/heads"],
        );
        let git: Vec<&str> = out.lines().filter(|b| *b != "main").collect();
        assert_eq!(merged, git);
    };
    check();
    run(&dir, &["checkout", "-q", "-b", "a"]);
    check();
    commit(&dir, "a1", &mut n);
    check();
    run(&dir, &["branch", "b"]);
    commit(&dir, "a2", &mut n);
    check();
    run(&dir, &["checkout", "-q", "main"]);
    run(&dir, &["merge", "-q", "--no-ff", "-m", "merge", "b"]);
    check();
    run(&dir, &["reset", "-q", "--hard", "HEAD~1"]);
    check();
    run(&dir, &["branch", "-q", "-D", "b"]);
    run(&dir, &["merge", "-q", "a"]);
    check();
    let _ = std::fs::remove_dir_all(&dir);
}

/// Worktrees share one list, but only one read since each asked.
#[test]
fn worktrees_share_a_list() {
    let dir = temp_repo("refs-shared");
    let mut n = 0;
    commit(&dir, "root", &mut n);
    let wt = dir.join("wt");
    run(
        &dir,
        &["worktree", "add", "-q", "-b", "x", wt.to_str().unwrap()],
    );
    let since = Instant::now();
    git::calls::take(&dir);
    git::calls::take(&wt);
    let main = RefRead::read(&dir, since).unwrap();
    let other = RefRead::read(&wt, since).unwrap();
    assert!(Arc::ptr_eq(&main.lines, &other.lines));
    assert_eq!(other.refs.head_branch.as_deref(), Some("x"));
    let lists = |calls: Vec<String>| calls.iter().filter(|c| c.contains("%(upstream)")).count();
    assert_eq!(lists(git::calls::take(&wt)), 0);
    // Asked after a commit, it shows it.
    commit(&wt, "x1", &mut n);
    let now = RefRead::read(&dir, Instant::now()).unwrap();
    let id = run(&wt, &["rev-parse", "HEAD"]);
    assert_eq!(now.tip("refs/heads/x"), Some(id.as_str()));
    let _ = std::fs::remove_dir_all(&dir);
}

/// A branch that moved between the two reads says nothing of the commit it
/// was on; one still there does.
#[test]
fn a_branch_that_moved_meanwhile_leaves_the_others_merged() {
    let on = |names: [&str; 3]| names.map(|n| line(&format!("refs/heads/{n}"), "c0"));
    let lines = on(["b1", "b2", "b3"]);
    let asked: Vec<&Line> = lines.iter().collect();
    let asked: Vec<&&Line> = asked.iter().collect();
    let git = |out: &str| merged_ids(&out.replace('|', "\x1f"), &asked);
    let is = |merged: bool| HashMap::from([("c0".to_string(), merged)]);
    // b3, the last by name, got a commit; b1 went on to another merged one.
    assert_eq!(git("refs/heads/b1|c9\nrefs/heads/b2|c0\n"), is(true));
    assert_eq!(git("refs/heads/b1|c0\n"), is(true));
    assert_eq!(git(""), is(false));
    let all_moved = "refs/heads/b1|c9\nrefs/heads/b2|c9\nrefs/heads/b3|c9\n";
    assert_eq!(git(all_moved), HashMap::new());
}

/// HEAD on a branch the list has by another spelling, as Windows allows.
#[test]
fn head_is_asked_of_git_when_the_list_lacks_its_branch() {
    let dir = temp_repo("refs-case");
    commit(&dir, "one", &mut 0);
    RefRead::whole(&dir).unwrap();
    // The list is taken for one read later, so it stays without the branch.
    let later = Instant::now() + std::time::Duration::from_secs(3_600);
    family(&dir)
        .lists
        .lock()
        .unwrap()
        .last
        .as_mut()
        .unwrap()
        .started = later;
    run(&dir, &["checkout", "-q", "-b", "Other"]);
    let read = RefRead::whole(&dir).unwrap();
    assert!(read.tip("refs/heads/Other").is_none());
    let id = run(&dir, &["rev-parse", "HEAD"]);
    assert_eq!(read.refs.head, Some(id));
    assert_eq!(read.refs.head_branch.as_deref(), Some("Other"));
    let _ = std::fs::remove_dir_all(&dir);
}

/// A read that timed out isn't tried again in the other format, nor by each
/// of those that waited for it.
#[test]
fn a_stuck_git_is_asked_once_for_all_that_wait() {
    let dir = temp_repo("refs-stuck");
    commit(&dir, "one", &mut 0);
    git::calls::stick(&dir, Some("for-each-ref"));
    git::calls::take(&dir);
    let asked = Instant::now();
    for _ in 0..3 {
        assert_eq!(RefRead::read(&dir, asked), Err("timed out".into()));
    }
    let reads = git::calls::take(&dir);
    let reads = reads.iter().filter(|c| c.starts_with("for-each-ref"));
    assert_eq!(reads.count(), 1);
    // One that asks later isn't put off with it.
    git::calls::stick(&dir, None);
    assert!(RefRead::read(&dir, Instant::now()).is_ok());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_read_is_handed_over_once() {
    let repo = Path::new("/no/such/handed/repo");
    let read = RefRead {
        lines: Arc::new(vec![line("refs/heads/main", "aaa")]),
        ..Default::default()
    };
    hand_over(repo, Some(read.clone()));
    assert_eq!(take(repo), Some(read.clone()));
    assert_eq!(take(repo), None);
    // One with an object missing is no good to the graph.
    hand_over(repo, Some(read.clone()));
    hand_over(
        repo,
        Some(RefRead {
            partial: true,
            ..read
        }),
    );
    assert_eq!(take(repo), None);
}
