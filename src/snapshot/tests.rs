use super::*;
use crate::github::{Report, tests_pr};
use crate::history::tests::{commit, run, temp_repo};
use crate::icon::Badge;
use crate::state::AppState;

fn config(root: &Path) -> Config {
    Config {
        path: root.to_string_lossy().into_owned(),
        github_prs: true,
        github_repos: true,
        ..Default::default()
    }
}

fn remote(slug: &str) -> RemoteRepo {
    RemoteRepo {
        slug: slug.into(),
        url: format!("https://github.com/{slug}"),
        private: true,
        fork: false,
        pushed_at: "2026-12-01T00:00:00Z".into(),
        default_branch: "main".into(),
        checks: Checks::Passing,
        open_prs: 2,
    }
}

/// A folder of two repos, and a run that has checked and polled them.
fn ran(test: &str) -> (PathBuf, AppState, Snapshot) {
    let root = std::env::temp_dir().join(format!("gitstat-snap-{test}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    for name in ["a", "b"] {
        let made = temp_repo(&format!("snap-{test}-{name}"));
        commit(&made, "one", &mut 0);
        run(&made, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
        std::fs::rename(&made, root.join(name)).unwrap();
    }
    let mut s = AppState::new(root.join("config.json"), config(&root), None);
    let repos = vec![root.join("a"), root.join("b")];
    s.set_slot_repos(0, repos.clone(), None);
    for repo in &repos {
        s.checked(repo);
        s.merge_status(crate::git::check_repo(&root, repo, false));
        let title = "a private title".into();
        s.prs.insert(
            repo.clone(),
            vec![Pr {
                title,
                ..tests_pr()
            }],
        );
    }
    s.swept(0);
    s.set_remote_repos(vec![remote("o/far")]);
    let snapshot = s.snapshot(tree).unwrap();
    (root, s, snapshot)
}

fn tree(path: &Path) -> Option<Arc<RepoGraph>> {
    match crate::github::remote_slug(path) {
        Some(_) => Some(Arc::new(RepoGraph::from_remote(
            Default::default(),
            "https://github.com/o/far".into(),
        ))),
        None => Some(Arc::new(RepoGraph::load(path, None, 10).ok()??)),
    }
}

/// The next run of the same config, with what the file holds.
fn next(root: &Path, text: &str) -> AppState {
    let mut s = AppState::new(root.join("config.json"), config(root), None);
    let trees = s.restore(of_text(text, &config(root)).unwrap());
    assert_eq!(trees.len(), 3);
    s
}

fn text(root: &Path, snapshot: &Snapshot) -> String {
    to_text(vec![root.to_path_buf()], snapshot.clone(), MAX_BYTES).unwrap()
}

#[test]
fn a_start_shows_what_the_last_run_left() {
    let (root, last, snapshot) = ran("shows");
    let s = next(&root, &text(&root, &snapshot));
    assert_eq!(s.statuses, last.statuses);
    assert_eq!(s.prs, last.prs);
    assert_eq!(s.remote_repos, last.remote_repos);
    assert_eq!(s.remote_statuses, last.remote_statuses);
    // Known, but not checked: neither green nor a number.
    assert!(!s.has_result && !s.fetched());
    assert_eq!(s.badge(), Badge::Checking);
    assert_eq!(s.badge_note(), None);
    assert_eq!(s.checked_statuses().count(), 0);
    // Nothing to keep before this run knows better.
    assert!(s.snapshot(|_| None).is_none());
    let _ = std::fs::remove_dir_all(&root);
}

/// What came in while gitstat was off is told of no more than it would be
/// with no snapshot: not at all.
#[test]
fn the_first_check_and_poll_are_no_news() {
    let (root, _, snapshot) = ran("news");
    let mut s = next(&root, &text(&root, &snapshot));
    let a = root.join("a");
    let mut now = s.statuses[0].clone();
    now.behind = 3;
    now.dirty = true;
    now.tips[1].1 = "f".repeat(40);
    now.tips
        .push(("refs/remotes/origin/new".into(), "e".into()));
    let mut notify = s.config.notify;
    (notify.behind, notify.new_branch, notify.new_commits) = (true, true, true);
    (notify.new_pr, notify.review_requested, notify.checks_failed) = (true, true, true);
    let news = |s: &AppState, now: &RepoStatus| {
        let old = s.known(&now.path);
        crate::state::float_events(old, now).len()
            + crate::notify::remote_changes(&notify, old, now).len()
            + usize::from(crate::notify::behind(&notify, old, now).is_some())
    };
    let before = s.statuses[0].clone();
    assert_eq!(news(&s, &now), 0);
    // It would be news to one that was checked in this run.
    s.checked(&a);
    s.merge_status(before);
    assert!(news(&s, &now) > 3);

    let mut opened = tests_pr();
    (opened.number, opened.checks, opened.review_requested) = (99, Checks::Failing, true);
    let report = Report {
        asked: vec![a.clone()],
        prs: [(a.clone(), vec![opened, tests_pr()])].into(),
        ..Default::default()
    };
    let told = |s: &AppState| {
        let names = [(a.clone(), "a".to_string())].into();
        let old = s.polled_prs();
        crate::notify::pr_changes(&notify, &names, &old, &report.prs).len()
            + crate::state::new_pr_repos(&old, &report.prs).len()
    };
    assert_eq!(told(&s), 0);
    s.github_report(Report {
        asked: vec![a.clone()],
        prs: [(a.clone(), vec![tests_pr()])].into(),
        ..Default::default()
    });
    assert!(told(&s) > 1);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn github_lists_stay_until_a_poll_brings_others() {
    use crate::config::BadgeNumber;
    let (root, _, snapshot) = ran("polls");
    let mut s = next(&root, &text(&root, &snapshot));
    s.config.badge_number = BadgeNumber::PullRequests;
    s.set_slot_repos(0, vec![root.join("a"), root.join("b")], None);
    s.swept(0);
    assert!(s.fetched());
    // Red for sure; without that, the number is only the last run's.
    assert!(matches!(s.badge(), Badge::Unsynced(_)));
    s.statuses.retain(RepoStatus::is_synced);
    assert_eq!(s.badge(), Badge::Checking);
    // An empty answer, then a failed poll.
    s.github_report(Report::default());
    assert_eq!(s.badge(), Badge::Checking);
    s.github_report(Report {
        last: true,
        problem: Some("offline".into()),
        ..Default::default()
    });
    assert_eq!((s.prs.len(), s.remote_repos.len()), (2, 1));
    assert_ne!(s.badge(), Badge::Checking, "as good as it gets for now");
    // A good one.
    s.github_report(Report {
        asked: vec![root.join("a"), root.join("b")],
        prs: [(root.join("b"), Vec::new())].into(),
        remote_only: Some(Vec::new()),
        last: true,
        ..Default::default()
    });
    assert!(s.prs.get(&root.join("b")).is_some_and(Vec::is_empty));
    assert!(s.prs.len() == 1 && s.remote_repos.is_empty());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn another_push_to_a_repo_on_github_has_its_tree_read_again() {
    let (root, _, snapshot) = ran("pushed");
    let mut s = next(&root, &text(&root, &snapshot));
    let far = crate::github::remote_path("o/far");
    s.set_remote_repos(vec![remote("o/far")]);
    assert_eq!(s.checks(&far), 0);
    s.set_remote_repos(vec![RemoteRepo {
        pushed_at: "2026-12-24T00:00:00Z".into(),
        ..remote("o/far")
    }]);
    assert_eq!(s.checks(&far), 1);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn repos_that_are_gone_go_once_every_folder_is_looked_through() {
    let (root, _, snapshot) = ran("gone");
    let text = text(&root, &snapshot);
    let mut s = next(&root, &text);
    s.config.more_paths = vec!["/gitstat-no-such-folder".into()];
    assert!(!s.keep_slots(2));
    s.set_slot_repos(1, Vec::new(), None);
    assert_eq!(s.statuses.len(), 2, "the other folder may have them");
    // `a` went; `c` is new, and waits for its check.
    let (changed, removed) = s.set_slot_repos(0, vec![root.join("b"), root.join("c")], None);
    assert!(changed && removed);
    let names: Vec<(&str, bool)> = s
        .statuses
        .iter()
        .map(|r| (r.path.file_name().unwrap().to_str().unwrap(), r.waiting))
        .collect();
    assert_eq!(names, [("b", false), ("c", true)]);
    assert!(!s.prs.contains_key(&root.join("a")));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn what_is_hidden_or_off_is_neither_kept_nor_shown() {
    let (root, mut last, snapshot) = ran("off");
    let whole = text(&root, &snapshot);
    assert!(whole.contains("o/far") && whole.contains("private title"));
    let with = |change: fn(&mut Config)| {
        let mut config = config(&root);
        change(&mut config);
        of_text(&whole, &config).unwrap()
    };
    let hidden = with(|c| c.ignore = vec!["a".into(), "o/*".into()]);
    assert!(hidden.repos.len() == 1 && hidden.remote.is_empty());
    let off = with(|c| (c.github_prs, c.github_repos) = (false, false));
    assert!(off.repos.iter().all(|r| r.prs.is_none()) && off.remote.is_empty());

    // The app lets go of them as they are turned off; a hidden repo is
    // still listed until its folder is looked through again.
    last.config.ignore = vec!["b".into()];
    last.prs.clear();
    last.set_remote_repos(Vec::new());
    let kept = text(&root, &last.snapshot(tree).unwrap());
    assert!(!kept.contains("o/far") && !kept.contains("private title"));
    assert!(!kept.contains(root.join("b").to_str().unwrap()));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_file_that_is_not_whole_or_not_ours_is_no_snapshot() {
    let (root, _, snapshot) = ran("torn");
    let config = config(&root);
    let file = root.join("data").join(FILE);
    assert!(read(&file, &config).is_none(), "none there");
    let roots = vec![root.clone()];
    assert!(write(&file, roots.clone(), snapshot.clone()));
    assert_eq!(read(&file, &config).unwrap().repos.len(), 2);
    // Written again only when it differs.
    let written = || std::fs::metadata(&file).unwrap().modified().unwrap();
    let first = written();
    assert!(write(&file, roots, snapshot.clone()));
    assert_eq!(written(), first);

    let whole = std::fs::read_to_string(&file).unwrap();
    for at in (0..whole.len() - 1).filter(|&i| whole.is_char_boundary(i)) {
        // Every cut near a line's end, and some of the rest.
        let near = whole[at..].starts_with('\n') || whole[..at].ends_with('\n');
        if near || at % 97 == 0 {
            assert!(of_text(&whole[..at], &config).is_none(), "cut at {at}");
        }
    }
    let zeros = "\0".repeat(whole.len());
    std::fs::write(&file, zeros).unwrap();
    assert!(read(&file, &config).is_none());
    std::fs::write(&file, [0xff, 0xfe]).unwrap();
    assert!(read(&file, &config).is_none());

    let format = format!("\"format\":{FORMAT}");
    assert!(of_text(&whole.replacen(&format, "\"format\":0", 1), &config).is_none());
    let other = Config {
        more_paths: vec!["/gitstat-no-such-folder".into()],
        ..config
    };
    assert!(of_text(&whole, &other).is_none(), "other folders");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn the_file_has_a_size_it_does_not_pass() {
    let (root, _, snapshot) = ran("size");
    let config = config(&root);
    let whole = text(&root, &snapshot);
    let longest = whole.lines().map(str::len).max().unwrap();
    let roots = || vec![root.clone()];
    let some = to_text(roots(), snapshot.clone(), whole.len() - longest).unwrap();
    assert!(some.len() < whole.len());
    let left = of_text(&some, &config).unwrap();
    // The rows first, then the trees from the top of the panel down.
    assert_eq!(left.repos.len(), 2);
    assert!(left.repos[0].tree.is_some());
    let none = to_text(roots(), snapshot, 10).unwrap();
    assert!(of_text(&none, &config).unwrap().repos.is_empty());
    let _ = std::fs::remove_dir_all(&root);
}
