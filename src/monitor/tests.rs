use super::*;
use std::process::Command as Process;
use std::sync::mpsc::Receiver;

#[test]
fn jitter_stays_within_ten_percent() {
    let interval = Duration::from_secs(300);
    let root = Path::new("/dev");
    let values: Vec<Duration> = (0..200).map(|n| jittered(interval, root, n)).collect();
    assert!(values.iter().all(|d| *d >= Duration::from_secs(270)));
    assert!(values.iter().all(|d| *d <= Duration::from_secs(330)));
    let distinct: HashSet<_> = values.iter().collect();
    assert!(distinct.len() > 100, "jitter varies between sweeps");
    assert_eq!(jittered(interval, root, 7), jittered(interval, root, 7));
    assert_ne!(
        jittered(interval, root, 7),
        jittered(interval, Path::new("/other"), 7)
    );
}

#[test]
fn respell_keeps_paths_outside_the_root() {
    let dir = temp("respell");
    let root = dir.join("root");
    std::fs::create_dir_all(root.join("r/.git")).unwrap();
    let real = root.canonicalize().unwrap().join("r/.git");
    assert_eq!(respell(&real, &root), root.join("r/.git"));
    assert_eq!(respell(&dir, &root), dir);
    let missing = dir.join("missing");
    assert_eq!(respell(&missing, &root), missing);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn unreadable_worktree_routes_are_marked() {
    let dir = temp("route");
    init_repo(&dir.join("r"));
    let wt = dir.join("wt");
    git(
        &dir.join("r"),
        &["worktree", "add", "-q", wt.to_str().unwrap()],
    );
    let (route, resolved) = route_for(&wt, &dir);
    assert!(resolved);
    assert_ne!(route.common_dir, wt.join(".git"));
    // Its metadata gone (pruned, or not written yet): a fallback route,
    // which `rediscover` retries.
    std::fs::write(wt.join(".git"), "gitdir: /nonexistent/gitstat\n").unwrap();
    let (route, resolved) = route_for(&wt, &dir);
    assert!(!resolved);
    assert_eq!(route.git_dir, wt.join(".git"));
    assert!(route_for(&dir.join("r"), &dir).1);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn same_root_spellings() {
    let dir = temp("same-root");
    std::fs::create_dir_all(dir.join("x")).unwrap();
    assert!(same_root(&dir, &dir.join(".")));
    assert!(same_root(&dir.join("x/.."), &dir));
    assert!(!same_root(&dir.join("x"), &dir));
    assert!(!same_root(&dir, &dir.join("missing")));
    assert!(same_root(Path::new("/no/such/a/"), Path::new("/no/such/a")));
    let _ = std::fs::remove_dir_all(&dir);
}

// Integration tests: a real watcher (inotify here, ReadDirectoryChangesW
// on Windows CI) on a temp root, driven through `Monitor`.

/// How long to wait for something that should happen: only a stop for a
/// test that hangs. A busy PC (a game, a recording, tests run at idle
/// priority beside the other tests' watchers and git runs) can hold an
/// update up for minutes; a wait ends as soon as the update comes, so
/// this only slows down a test that is failing anyway.
const WAIT: Duration = Duration::from_secs(300);
/// How long to watch for something that shouldn't happen after the
/// thing that should: a second reload, a second look.
const AFTER: Duration = Duration::from_millis(1500);

fn temp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("gitstat-mon-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn git(dir: &Path, args: &[&str]) {
    let out = Process::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "init.defaultBranch=main", "-c", "core.autocrlf=false"])
        .args(args)
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@t")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@t")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?} in {}: {}",
        dir.display(),
        String::from_utf8_lossy(&out.stderr)
    );
}

/// A repo with one commit.
fn init_repo(path: &Path) {
    std::fs::create_dir_all(path).unwrap();
    git(path, &["init", "-q"]);
    std::fs::write(path.join("README"), "hi\n").unwrap();
    git(path, &["add", "README"]);
    git(path, &["commit", "-q", "-m", "init"]);
}

struct Harness {
    dir: PathBuf,
    root: PathBuf,
    config_file: PathBuf,
    rx: Receiver<Update>,
    monitor: Option<Monitor>,
}

impl Harness {
    /// `dir/root` holds the repos; the config lives outside it in `dir/app`.
    fn new(name: &str, setup: impl FnOnce(&Path), config: impl FnOnce(&mut Config)) -> Self {
        let dir = temp(name);
        let root = dir.join("root");
        std::fs::create_dir_all(&root).unwrap();
        setup(&root);
        let app = dir.join("app");
        std::fs::create_dir_all(&app).unwrap();
        let config_file = app.join("config.json");
        let mut cfg = Config {
            path: root.to_string_lossy().into_owned(),
            ..Config::default()
        };
        config(&mut cfg);
        write_config(&config_file, &cfg);
        let (tx, rx) = mpsc::channel();
        let monitor = Monitor::start(config_file.clone(), move |u| {
            let _ = tx.send(u);
        });
        Self {
            dir,
            root,
            config_file,
            rx,
            monitor: Some(monitor),
        }
    }

    fn send(&self, c: Command) {
        if let Some(monitor) = &self.monitor {
            monitor.send(c);
        }
    }

    /// The first update matching `pred` within `timeout`.
    fn wait_for(&self, timeout: Duration, pred: impl Fn(&Update) -> bool) -> Option<Update> {
        let deadline = Instant::now() + timeout;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match self.rx.recv_timeout(left) {
                Ok(u) if pred(&u) => return Some(u),
                Ok(_) => {}
                Err(_) => return None,
            }
        }
    }

    /// Every update over the next `window`.
    fn collect(&self, window: Duration) -> Vec<Update> {
        let deadline = Instant::now() + window;
        let mut out = Vec::new();
        while let Ok(u) = self
            .rx
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
        {
            out.push(u);
        }
        out
    }

    /// Every update up to and including the first matching `pred`,
    /// which must come within `WAIT`.
    fn until(&self, pred: impl Fn(&Update) -> bool) -> Vec<Update> {
        let deadline = Instant::now() + WAIT;
        let mut out = Vec::new();
        while let Ok(u) = self
            .rx
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
        {
            let done = pred(&u);
            out.push(u);
            if done {
                return out;
            }
        }
        panic!("nothing expected within {WAIT:?}: {out:?}");
    }

    /// Every update up to and including the next `SweepDone`.
    fn until_sweep_done(&self) -> Vec<Update> {
        self.until(|u| matches!(u, Update::SweepDone))
    }

    /// Waits for the startup sweep to finish; when it never does, says
    /// what came instead.
    fn settle(&self) {
        self.until(|u| matches!(u, Update::SweepDone));
    }

    fn status(&self, repo: &str, timeout: Duration) -> Option<RepoStatus> {
        let path = self.root.join(repo);
        match self.wait_for(
            timeout,
            |u| matches!(u, Update::Status(s, _) if s.path == path),
        ) {
            Some(Update::Status(s, _)) => Some(s),
            _ => None,
        }
    }
}

impl Drop for Harness {
    fn drop(&mut self) {
        self.monitor.take();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn write_config(file: &Path, config: &Config) {
    let text = serde_json::to_string_pretty(config).unwrap();
    std::fs::write(file, text).unwrap();
}

fn started(updates: &[Update]) -> Vec<&Update> {
    updates
        .iter()
        .filter(|u| matches!(u, Update::Started { .. }))
        .collect()
}

#[test]
fn startup_reports_config_repos_mode_and_statuses() {
    let h = Harness::new("startup", |root| init_repo(&root.join("a")), |_| {});
    let a = h.root.join("a");
    let updates = h.until_sweep_done();
    assert!(matches!(&updates[0], Update::Config(Ok(c)) if c.repos_dir() == h.root));
    assert!(matches!(
        &updates[1],
        Update::Repos { repos: r, capped: None } if *r == vec![a.clone()]
    ));
    assert!(matches!(&updates[2], Update::Mode(WatchMode::Events)));
    assert!(matches!(&updates[3], Update::SweepStarted));
    assert!(
        updates
            .iter()
            .any(|u| matches!(u, Update::Started { repo, fetch: true } if *repo == a))
    );
    assert!(updates.iter().any(|u| matches!(
        u,
        Update::Status(s, _) if s.path == a && s.error.is_none() && !s.dirty
    )));
}

#[test]
fn edit_reports_dirty() {
    let h = Harness::new("edit", |root| init_repo(&root.join("a")), |_| {});
    h.settle();
    std::fs::write(h.root.join("a").join("README"), "changed\n").unwrap();
    // A recheck the startup sweep's own index write set off can still
    // report clean first.
    let a = h.root.join("a");
    let dirty = h.wait_for(
        WAIT,
        |u| matches!(u, Update::Status(s, _) if s.path == a && s.dirty),
    );
    assert!(dirty.is_some(), "no dirty status after an edit");
}

#[test]
fn commit_reports_clean() {
    let h = Harness::new(
        "commit",
        |root| {
            init_repo(&root.join("a"));
            std::fs::write(root.join("a").join("new.txt"), "x\n").unwrap();
        },
        |_| {},
    );
    h.settle();
    let a = h.root.join("a");
    git(&a, &["add", "new.txt"]);
    git(&a, &["commit", "-q", "-m", "add"]);
    let clean = h.wait_for(
        WAIT,
        |u| matches!(u, Update::Status(s, _) if s.path == a && !s.dirty && s.error.is_none()),
    );
    assert!(clean.is_some(), "no clean status after the commit");
}

#[test]
fn new_and_removed_repos() {
    let h = Harness::new("repos", |root| init_repo(&root.join("a")), |_| {});
    h.settle();
    let a = h.root.join("a");
    let b = h.root.join("b");
    git(&h.root, &["init", "-q", "b"]);
    let added = h.wait_for(WAIT, |u| matches!(u, Update::Repos { .. }));
    assert!(
        matches!(&added, Some(Update::Repos { repos: r, .. }) if *r == vec![a.clone(), b.clone()]),
        "{added:?}"
    );
    // Moving it out of the root is a removal there, and works on every OS
    // without fighting read-only object files.
    std::fs::rename(&b, h.dir.join("b-moved")).unwrap();
    let removed = h.wait_for(WAIT, |u| matches!(u, Update::Repos { .. }));
    assert!(
        matches!(&removed, Some(Update::Repos { repos: r, .. }) if *r == vec![a.clone()]),
        "{removed:?}"
    );
}

#[test]
fn finds_repos_cloned_deeper_down() {
    let h = Harness::new(
        "deep",
        |root| {
            init_repo(&root.join("a"));
            std::fs::create_dir_all(root.join("group")).unwrap();
        },
        |_| {},
    );
    h.settle();
    let a = h.root.join("a");
    let b = h.root.join("group").join("b");
    git(
        &h.root.join("group"),
        &["clone", "-q", a.to_str().unwrap(), "b"],
    );
    let repos = h.wait_for(WAIT, |u| matches!(u, Update::Repos { .. }));
    assert!(
        matches!(&repos, Some(Update::Repos { repos: r, .. }) if *r == vec![a.clone(), b.clone()]),
        "{repos:?}"
    );
    let status = h
        .status("group/b", WAIT)
        .expect("the new repo was never checked");
    let sep = std::path::MAIN_SEPARATOR;
    assert_eq!(status.name, format!("group{sep}b"));
    assert!(!status.dirty, "{status:?}");
    // Its edits route to it.
    std::fs::write(b.join("README"), "changed\n").unwrap();
    let dirty = h.wait_for(
        WAIT,
        |u| matches!(u, Update::Status(s, _) if s.path == b && s.dirty),
    );
    assert!(dirty.is_some(), "no dirty status after an edit");

    // A folder and a repo inside it at once, before any rediscovery:
    // the folder's own event is enough.
    let c = h.root.join("fresh").join("x").join("c");
    std::fs::create_dir_all(c.parent().unwrap()).unwrap();
    git(c.parent().unwrap(), &["init", "-q", "c"]);
    let found = h.wait_for(
        WAIT,
        |u| matches!(u, Update::Repos { repos, .. } if repos.contains(&c)),
    );
    assert!(found.is_some(), "a repo three levels down was not found");
}

#[test]
fn churn_outside_repos_runs_no_git() {
    let h = Harness::new(
        "churn",
        |root| {
            init_repo(&root.join("a"));
            std::fs::create_dir_all(root.join("node_modules/pkg")).unwrap();
            std::fs::create_dir_all(root.join("docs/x/y")).unwrap();
        },
        |_| {},
    );
    h.settle();
    for i in 0..20 {
        // Inside a skipped folder, below the depth limit, and plain files.
        std::fs::create_dir_all(h.root.join(format!("node_modules/pkg/d{i}"))).unwrap();
        std::fs::create_dir_all(h.root.join(format!("docs/x/y/z{i}"))).unwrap();
        std::fs::write(h.root.join(format!("docs/x/n{i}.txt")), "x").unwrap();
    }
    let updates = h.collect(Duration::from_millis(2500));
    assert!(started(&updates).is_empty(), "{updates:?}");
    assert!(
        !updates.iter().any(|u| matches!(u, Update::Repos { .. })),
        "{updates:?}"
    );
}

#[test]
fn steady_folder_churn_still_finds_new_repos() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    let h = Harness::new(
        "steady",
        |root| {
            init_repo(&root.join("a"));
            std::fs::create_dir_all(root.join("tmp")).unwrap();
        },
        |_| {},
    );
    h.settle();
    // A folder appearing every 200ms: each one asks for a walk, and
    // each would push a purely trailing window back again.
    let stop = Arc::new(AtomicBool::new(false));
    let churn = {
        let (stop, tmp) = (stop.clone(), h.root.join("tmp"));
        thread::spawn(move || {
            let mut i = 0;
            while !stop.load(Ordering::Relaxed) && i < 150 {
                let _ = std::fs::create_dir(tmp.join(format!("d{i}")));
                i += 1;
                thread::sleep(Duration::from_millis(200));
            }
        })
    };
    thread::sleep(Duration::from_millis(500));
    let b = h.root.join("b");
    git(&h.root, &["init", "-q", "b"]);
    let found = h.wait_for(
        REPOSET_MAX_WAIT + WAIT,
        |u| matches!(u, Update::Repos { repos, .. } if repos.contains(&b)),
    );
    stop.store(true, Ordering::Relaxed);
    churn.join().unwrap();
    assert!(found.is_some(), "the new repo waited for the churn to stop");
}

#[test]
fn depth_change_rediscovers() {
    let h = Harness::new(
        "depth",
        |root| {
            init_repo(&root.join("a"));
            init_repo(&root.join("group").join("b"));
        },
        |c| c.depth = 1,
    );
    let a = h.root.join("a");
    let b = h.root.join("group").join("b");
    let first = h.wait_for(WAIT, |u| matches!(u, Update::Repos { .. }));
    assert!(
        matches!(&first, Some(Update::Repos { repos: r, .. }) if *r == vec![a.clone()]),
        "{first:?}"
    );
    h.settle();
    let mut config = Config::load_or_create(&h.config_file).unwrap();
    config.depth = 2;
    write_config(&h.config_file, &config);
    let repos = h.wait_for(WAIT, |u| matches!(u, Update::Repos { .. }));
    assert!(
        matches!(&repos, Some(Update::Repos { repos: r, .. }) if *r == vec![a.clone(), b.clone()]),
        "{repos:?}"
    );
    let sweep = h.until_sweep_done();
    assert!(
        sweep
            .iter()
            .any(|u| matches!(u, Update::Started { repo, fetch: true } if *repo == b)),
        "{sweep:?}"
    );
}

#[test]
fn ignored_folder_churn_is_free() {
    let h = Harness::new(
        "ignored",
        |root| {
            let a = root.join("a");
            init_repo(&a);
            std::fs::write(a.join(".gitignore"), "target/\n").unwrap();
            git(&a, &["add", ".gitignore"]);
            git(&a, &["commit", "-q", "-m", "ignore"]);
            std::fs::create_dir_all(a.join("target/debug")).unwrap();
        },
        |_| {},
    );
    h.settle();
    let target = h.root.join("a/target");
    for i in 0..20 {
        std::fs::write(target.join(format!("debug/{i}.o")), "obj").unwrap();
    }
    std::fs::create_dir_all(target.join("release")).unwrap();
    std::fs::write(target.join("release/x"), "x").unwrap();
    // Long enough for a wrongly routed event to clear MIN_GAP and quiet.
    let updates = h.collect(Duration::from_millis(2500));
    assert!(started(&updates).is_empty(), "{updates:?}");
    // The watch itself still works.
    std::fs::write(h.root.join("a/src.txt"), "x").unwrap();
    assert!(
        h.wait_for(WAIT, |u| matches!(u, Update::Started { .. }))
            .is_some()
    );
}

#[test]
fn no_feedback_loop_after_checks_and_fetches() {
    let h = Harness::new(
        "loop",
        |root| {
            let origin = root.parent().unwrap().join("origin.git");
            let seed = root.parent().unwrap().join("seed");
            init_repo(&seed);
            git(
                root,
                &[
                    "clone",
                    "-q",
                    "--bare",
                    seed.to_str().unwrap(),
                    origin.to_str().unwrap(),
                ],
            );
            git(root, &["clone", "-q", origin.to_str().unwrap(), "a"]);
        },
        |_| {},
    );
    h.settle();
    h.send(Command::RefreshAll);
    let a = h.root.join("a");
    let refresh = h.until_sweep_done();
    assert_eq!(
        started(&refresh).len(),
        1,
        "one fetch for the one repo: {refresh:?}"
    );
    assert!(
        refresh
            .iter()
            .any(|u| matches!(u, Update::Status(s, _) if s.path == a && s.is_synced()))
    );
    // ReadDirectoryChangesW can deliver the fetch's own ref writes after
    // it ends, which buys one local recheck (a push from a terminal looks
    // the same). A loop would keep going, so the recheck must be the last.
    let updates = h.collect(Duration::from_secs(3));
    let rechecks = started(&updates);
    assert!(
        rechecks.len() <= 1
            && rechecks
                .iter()
                .all(|u| matches!(u, Update::Started { fetch: false, .. })),
        "{updates:?}"
    );
    if !rechecks.is_empty() {
        let after = h.collect(Duration::from_secs(3));
        assert!(started(&after).is_empty(), "{after:?}");
    }
}

#[test]
fn our_own_folder_writes_are_ignored() {
    let h = Harness::new("ini", |root| init_repo(&root.join("a")), |_| {});
    h.settle();
    let a = h.root.join("a");
    std::fs::write(a.join("desktop.ini"), "[.ShellClassInfo]\n").unwrap();
    // What PathMakeSystemFolder does: an attribute change on the folder.
    let original = std::fs::metadata(&a).unwrap().permissions();
    let mut readonly = original.clone();
    readonly.set_readonly(true);
    std::fs::set_permissions(&a, readonly).unwrap();
    std::fs::set_permissions(&a, original).unwrap();
    let updates = h.collect(Duration::from_millis(2500));
    assert!(started(&updates).is_empty(), "{updates:?}");
}

#[test]
fn repo_icon_changes_are_reported() {
    let h = Harness::new(
        "repo-icon",
        |root| {
            let a = root.join("a");
            init_repo(&a);
            std::fs::write(a.join(".gitignore"), "/.gitstat/\n").unwrap();
            git(&a, &["add", ".gitignore"]);
            git(&a, &["commit", "-q", "-m", "ignore"]);
            std::fs::create_dir_all(a.join(".gitstat")).unwrap();
            std::fs::write(a.join(".gitstat/notes.txt"), "x").unwrap();
        },
        |_| {},
    );
    h.settle();
    let svg = h.root.join("a/.gitstat/icon.svg");
    // An editor's save: a burst of writes, one look.
    for _ in 0..3 {
        std::fs::write(&svg, "<svg/>").unwrap();
    }
    let mut updates = h.until(|u| matches!(u, Update::RepoIcons));
    updates.extend(h.collect(REPO_ICON_QUIET + AFTER));
    let looks = updates
        .iter()
        .filter(|u| matches!(u, Update::RepoIcons))
        .count();
    assert_eq!(looks, 1, "{updates:?}");
    // Gitignored here, so no status check.
    assert!(started(&updates).is_empty(), "{updates:?}");
    // The folder going (with the file) counts as well.
    std::fs::remove_dir_all(h.root.join("a/.gitstat")).unwrap();
    assert!(
        h.wait_for(WAIT, |u| matches!(u, Update::RepoIcons))
            .is_some()
    );
}

#[test]
fn config_rewrite_reloads_once() {
    let h = Harness::new("config", |root| init_repo(&root.join("a")), |_| {});
    h.settle();
    let mut config = Config::load_or_create(&h.config_file).unwrap();
    config.interval_minutes = 7.0;
    // An editor-style save: several writes in a burst.
    write_config(&h.config_file, &config);
    write_config(&h.config_file, &config);
    let mut updates = h.until(|u| matches!(u, Update::Config(_)));
    updates.extend(h.collect(CONFIG_QUIET + AFTER));
    let reloads: Vec<_> = updates
        .iter()
        .filter(|u| matches!(u, Update::Config(_)))
        .collect();
    assert_eq!(reloads.len(), 1, "{updates:?}");
    assert!(matches!(reloads[0], Update::Config(Ok(c)) if c.interval_minutes == 7.0));
    assert!(started(&updates).is_empty(), "same root: nothing to check");
}

#[test]
fn root_change_moves_to_the_new_folder() {
    let h = Harness::new("reroot", |root| init_repo(&root.join("a")), |_| {});
    h.settle();
    let other = h.dir.join("other");
    init_repo(&other.join("b"));
    let b = other.join("b");
    let mut config = Config::load_or_create(&h.config_file).unwrap();
    config.path = other.to_string_lossy().into_owned();
    write_config(&h.config_file, &config);
    let repos = h.wait_for(WAIT, |u| matches!(u, Update::Repos { .. }));
    assert!(
        matches!(&repos, Some(Update::Repos { repos: r, .. }) if *r == vec![b.clone()]),
        "{repos:?}"
    );
    let sweep = h.until_sweep_done();
    assert!(
        sweep
            .iter()
            .any(|u| matches!(u, Update::Started { repo, fetch: true } if *repo == b)),
        "{sweep:?}"
    );
    let a = h.root.join("a");
    assert!(
        !sweep
            .iter()
            .any(|u| matches!(u, Update::Status(s, _) if s.path == a)),
        "{sweep:?}"
    );
    // The old root is no longer watched.
    std::fs::write(a.join("README"), "changed\n").unwrap();
    let updates = h.collect(Duration::from_millis(1500));
    assert!(started(&updates).is_empty(), "{updates:?}");
}

#[test]
fn watch_off_and_back_on() {
    let h = Harness::new(
        "off",
        |root| init_repo(&root.join("a")),
        |c| c.watch = false,
    );
    assert!(
        h.wait_for(WAIT, |u| matches!(u, Update::Mode(WatchMode::Off)))
            .is_some(),
        "no Mode(Off)"
    );
    h.settle();
    let mut config = Config::load_or_create(&h.config_file).unwrap();
    config.watch = true;
    write_config(&h.config_file, &config);
    assert!(
        h.wait_for(WAIT, |u| matches!(u, Update::Mode(WatchMode::Events)))
            .is_some(),
        "config edit didn't turn watching on"
    );
}

#[test]
fn github_pushes_decide_fetches() {
    let h = Harness::new(
        "pushed",
        |root| {
            let origin = root.parent().unwrap().join("origin-pushed.git");
            let seed = root.parent().unwrap().join("seed-pushed");
            init_repo(&seed);
            git(
                root,
                &[
                    "clone",
                    "-q",
                    "--bare",
                    seed.to_str().unwrap(),
                    origin.to_str().unwrap(),
                ],
            );
            git(root, &["clone", "-q", origin.to_str().unwrap(), "a"]);
        },
        |_| {},
    );
    h.settle();
    let a = h.root.join("a");
    let fetched = |h: &Harness, wait: Duration| {
        h.wait_for(
            wait,
            |u| matches!(u, Update::Started { repo, fetch: true } if *repo == a),
        )
        .is_some()
    };
    let pushed = |at: &str| Command::Pushed(HashMap::from([(a.clone(), at.to_string())]));
    // Nothing known yet: a push time alone fetches nothing.
    h.send(pushed("t1"));
    assert!(!fetched(&h, Duration::from_secs(2)));
    // A fetch now records it.
    h.send(Command::Fetch(a.clone()));
    assert!(fetched(&h, WAIT));
    assert!(h.status("a", WAIT).is_some());
    // The same time again: no fetch. A newer one: a fetch at once.
    h.send(pushed("t1"));
    assert!(!fetched(&h, Duration::from_secs(2)));
    h.send(pushed("t2"));
    assert!(fetched(&h, WAIT));
}

#[test]
fn applied_config_works_while_the_file_is_broken() {
    let h = Harness::new("apply", |root| init_repo(&root.join("a")), |_| {});
    h.settle();
    let mut config = Config::load_or_create(&h.config_file).unwrap();
    std::fs::write(&h.config_file, "{ mid-edit").unwrap();
    assert!(
        h.wait_for(WAIT, |u| matches!(u, Update::Config(Err(_))))
            .is_some(),
        "no reload error"
    );
    // A menu toggle that couldn't be saved.
    config.watch = false;
    h.send(Command::Apply(Box::new(config)));
    assert!(
        h.wait_for(WAIT, |u| matches!(u, Update::Mode(WatchMode::Off)))
            .is_some(),
        "the in-memory watch toggle didn't reach the monitor"
    );
}

#[test]
fn sweeps_find_new_repos_without_watching() {
    let h = Harness::new(
        "sweep-discovery",
        |root| init_repo(&root.join("a")),
        |c| c.watch = false,
    );
    h.settle();
    let (a, b) = (h.root.join("a"), h.root.join("b"));
    init_repo(&b);
    h.send(Command::RefreshAll);
    let repos = h.wait_for(WAIT, |u| matches!(u, Update::Repos { .. }));
    assert!(
        matches!(&repos, Some(Update::Repos { repos: r, .. }) if *r == vec![a.clone(), b.clone()]),
        "{repos:?}"
    );
    let sweep = h.until_sweep_done();
    assert!(
        sweep
            .iter()
            .any(|u| matches!(u, Update::Started { repo, fetch: true } if *repo == b)),
        "{sweep:?}"
    );
}

#[test]
fn missing_root_polls() {
    let h = Harness::new(
        "missing",
        |_| {},
        |c| c.path = "/definitely/not/here/gitstat".into(),
    );
    let mode = h.wait_for(WAIT, |u| matches!(u, Update::Mode(_)));
    assert!(
        matches!(mode, Some(Update::Mode(WatchMode::Polling { .. }))),
        "{mode:?}"
    );
    // An empty sweep still completes, so the UI can show "folder not found".
    h.settle();
}

/// A repo `a` in the root with an origin beside it, and worktrees `w0`,
/// `w1`... next to it.
fn with_worktrees(root: &Path, count: usize) {
    let seed = root.parent().unwrap().join("seed");
    init_repo(&seed);
    git(root, &["clone", "-q", seed.to_str().unwrap(), "a"]);
    for i in 0..count {
        let wt = root.join(format!("w{i}"));
        let args = ["worktree", "add", "-q", "--detach", wt.to_str().unwrap()];
        git(&root.join("a"), &args);
    }
}

/// How many fetches gitstat ran in the root's repos since last asked.
fn fetches(h: &Harness, repos: &[&str]) -> usize {
    repos
        .iter()
        .flat_map(|r| crate::git::calls::take(&h.root.join(r)))
        .filter(|call| call.starts_with("fetch"))
        .count()
}

#[test]
fn worktrees_share_one_fetch() {
    let h = Harness::new("shared-fetch", |root| with_worktrees(root, 3), |_| {});
    let repos = ["a", "w0", "w1", "w2"];
    let first = h.until_sweep_done();
    for repo in repos {
        let path = h.root.join(repo);
        let ok =
            |u: &&Update| matches!(u, Update::Status(s, _) if s.path == path && s.error.is_none());
        assert!(first.iter().any(|u| ok(&u)), "{repo}: {first:?}");
    }
    assert_eq!(fetches(&h, &repos), 1);

    // What it brings shows on all of them before the sweep is done.
    let seed = h.dir.join("seed");
    git(&seed, &["commit", "-q", "--allow-empty", "-m", "news"]);
    let head = Process::new("git")
        .arg("-C")
        .arg(&seed)
        .args(["rev-parse", "HEAD"])
        .output()
        .unwrap();
    let head = String::from_utf8(head.stdout).unwrap();
    h.send(Command::RefreshAll);
    let sweep = h.until_sweep_done();
    assert_eq!(fetches(&h, &repos), 1);
    for repo in repos {
        let path = h.root.join(repo);
        let last = sweep.iter().rev().find_map(|u| match u {
            Update::Status(s, _) if s.path == path => Some(s),
            _ => None,
        });
        let tips = &last.unwrap().tips;
        assert!(tips.iter().any(|(_, id)| id == head.trim()), "{repo}");
    }

    // One that fails shows on all of them too, and so does its end.
    let away = h.dir.join("seed-away");
    std::fs::rename(&seed, &away).unwrap();
    let errors = |updates: &[Update]| {
        let mut wrong: HashMap<PathBuf, bool> = HashMap::new();
        for u in updates {
            if let Update::Status(s, _) = u {
                wrong.insert(s.path.clone(), s.fetch_errored);
            }
        }
        repos.map(|r| wrong.get(&h.root.join(r)).copied())
    };
    h.send(Command::RefreshAll);
    assert_eq!(errors(&h.until_sweep_done()), [Some(true); 4]);
    std::fs::rename(&away, &seed).unwrap();
    h.send(Command::RefreshAll);
    assert_eq!(errors(&h.until_sweep_done()), [Some(false); 4]);
}

/// Every repo's own state is out before the sweep is, fetch or no fetch.
#[test]
fn local_results_come_before_the_fetches_end() {
    let h = Harness::new(
        "local-done",
        |root| {
            for name in ["a", "b"] {
                let repo = root.join(name);
                init_repo(&repo);
                let nowhere = root.join("nowhere").join(name);
                git(
                    &repo,
                    &["remote", "add", "origin", nowhere.to_str().unwrap()],
                );
            }
        },
        |_| {},
    );
    let known = h.until(|u| matches!(u, Update::LocalDone));
    for name in ["a", "b"] {
        let path = h.root.join(name);
        assert!(
            known
                .iter()
                .any(|u| matches!(u, Update::Status(s, false) if s.path == path)),
            "{known:?}"
        );
    }
    assert!(!known.iter().any(|u| matches!(u, Update::SweepDone)));
    h.settle();
}

/// The worktree whose fetch the others wait for goes away: another fetches.
#[test]
fn a_gone_worktree_leaves_its_fetch_to_the_next() {
    let h = Harness::new("lead", |root| with_worktrees(root, 1), |_| {});
    let sink_config = h.config_file.clone();
    let (tx, _rx) = mpsc::channel();
    let mut s = Scheduler::new(sink_config, 0, None, Box::new(|_| {}), tx);
    let now = Instant::now();
    let (a, w0) = (h.root.join("a"), h.root.join("w0"));
    s.walk_here(true, now);
    for r in [&a, &w0] {
        let status = git::check_repo(&s.name_base, r, false);
        s.statuses.insert(r.clone(), status);
    }
    s.start_sweep(false, now);
    assert!(s.followers.contains(&w0));
    let all = Room { local: 4, fetch: 6 };
    s.repos.retain(|r| *r != a);
    s.sweep.remove(&a);
    s.debouncer.retain(std::slice::from_ref(&w0));
    s.lead_followers(now);
    assert!(s.followers.is_empty() && s.sweep.contains(&w0));
    assert_eq!(s.debouncer.due(now, all), vec![(w0, Need::Fetch)]);
}

/// A worktree whose first look ends after the fetch it shares doesn't fetch
/// again.
#[test]
fn a_late_first_look_brings_no_second_fetch() {
    let h = Harness::new("late-look", |root| with_worktrees(root, 1), |_| {});
    let (tx, _rx) = mpsc::channel();
    let mut s = Scheduler::new(h.config_file.clone(), 0, None, Box::new(|_| {}), tx);
    let now = Instant::now();
    let (a, w0) = (h.root.join("a"), h.root.join("w0"));
    s.walk_here(true, now);
    let status = git::check_repo(&s.name_base, &a, false);
    s.statuses.insert(a.clone(), status.clone());
    s.start_sweep(false, now);
    assert!(s.followers.contains(&w0) && s.local_first.contains(&w0));
    let all = Room { local: 4, fetch: 6 };
    s.debouncer.due(now, all);
    s.debouncer.finished(&w0, now);
    s.debouncer.finished(&a, now);
    let group = s.debouncer.group(&a);
    s.fetch_ended(&a, &group, &status, now);
    assert_eq!(s.debouncer.due(now, all), [(w0.clone(), Need::Local)]);
    s.debouncer.finished(&w0, now);
    s.look_ended(&w0, &group, now);
    assert_eq!(s.debouncer.due(now, all), []);
    assert!(!s.sweeping);
}
