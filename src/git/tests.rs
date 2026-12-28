use super::*;

/// The shared spec's status cases (`spec/status/labels.json`), whose text and sync the
/// phone's `LocalStatus` must give word for word. `GITSTAT_BLESS=1` writes each `expect`.
#[test]
fn labels_the_shared_spec_cases() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("spec/status/labels.json");
    let mut cases: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    let bless = std::env::var_os("GITSTAT_BLESS").is_some();
    for case in cases.as_array_mut().unwrap() {
        let s = &case["status"];
        let n = |k: &str| s[k].as_u64().unwrap() as u32;
        let text = |k: &str| s[k].as_str().map(str::to_string);
        let status = RepoStatus {
            ahead: n("ahead"),
            behind: n("behind"),
            dirty: s["dirty"].as_bool().unwrap(),
            has_upstream: s["has_upstream"].as_bool().unwrap(),
            error: text("error"),
            fetch_failed: s["fetch_failed"].as_bool().unwrap(),
            operation: text("operation"),
            detached: text("detached"),
            unpushed_branches: s["unpushed"]
                .as_array()
                .unwrap()
                .iter()
                .map(|u| {
                    (
                        u[0].as_str().unwrap().to_string(),
                        u[1].as_u64().unwrap() as u32,
                    )
                })
                .collect(),
            stashes: n("stashes"),
            ..RepoStatus::default()
        };
        let tone = crate::icon::FolderState::of(&status).tone();
        assert_eq!(
            status.state().tone().name(),
            tone.name(),
            "{}",
            case["about"]
        );
        let got = serde_json::json!({
            "label": status.label(),
            "synced": status.is_synced(),
            "tone": tone.name(),
        });
        if bless {
            case["expect"] = got;
        } else {
            assert_eq!(case["expect"], got, "{}", case["about"]);
        }
    }
    if bless {
        std::fs::write(&path, serde_json::to_string_pretty(&cases).unwrap() + "\n").unwrap();
    }
}

#[test]
fn off_trunk_is_another_branch_or_none() {
    let on = |branch: Option<&str>, trunk: Option<&str>, detached: bool| RepoStatus {
        branch: branch.map(String::from),
        trunk: trunk.map(String::from),
        detached: detached.then(|| "abc1234".to_string()),
        ..Default::default()
    };
    assert!(!on(Some("main"), Some("main"), false).off_trunk());
    assert!(on(Some("wip"), Some("main"), false).off_trunk());
    assert!(on(None, Some("main"), true).off_trunk());
    // Without a known default branch, nothing to say.
    assert!(!on(Some("wip"), None, false).off_trunk());
}

fn run(dir: &Path, args: &[&str]) {
    let ok = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@t")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@t")
        .output()
        .unwrap()
        .status
        .success();
    assert!(ok, "git {args:?} failed in {}", dir.display());
}

fn commit(dir: &Path, msg: &str) {
    run(dir, &["commit", "-q", "--allow-empty", "-m", msg]);
}

fn output(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?} failed in {}",
        dir.display()
    );
    String::from_utf8(out.stdout).unwrap()
}

/// A fresh empty directory for one test; tests run in parallel.
fn temp_root(test: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("gitstat-{test}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    root
}

fn init_repo(dir: &Path) {
    std::fs::create_dir_all(dir).unwrap();
    run(dir, &["init", "-q"]);
    commit(dir, "init");
}

fn parse(records: &[&str]) -> Parsed {
    let mut out = records.join("\0");
    out.push('\0');
    parse_status_v2(out.as_bytes())
}

const HEADER: [&str; 2] = ["# branch.oid 1234567890abcdef", "# branch.head main"];

fn with_header(rest: &[&'static str]) -> Vec<&'static str> {
    HEADER.iter().copied().chain(rest.iter().copied()).collect()
}

#[test]
fn parses_detached_head() {
    let p = parse(&["# branch.oid 1234567890abcdef", "# branch.head (detached)"]);
    assert_eq!(p.detached.as_deref(), Some("1234567"));
    assert!(!p.has_upstream);
    assert_eq!(parse(&HEADER).detached, None);
}

#[test]
fn finds_operations_and_stashes() {
    let root = temp_root("operations");
    let git_dir = root.join(".git");
    std::fs::create_dir_all(&git_dir).unwrap();
    assert_eq!(operation(&git_dir), None);
    std::fs::write(git_dir.join("MERGE_HEAD"), "x\n").unwrap();
    assert_eq!(operation(&git_dir).as_deref(), Some("merging"));
    let rm = git_dir.join("rebase-merge");
    std::fs::create_dir_all(&rm).unwrap();
    std::fs::write(rm.join("msgnum"), "3\n").unwrap();
    std::fs::write(rm.join("end"), "7\n").unwrap();
    assert_eq!(operation(&git_dir).as_deref(), Some("rebasing 3/7"));
    assert_eq!(stash_count(&git_dir), 0);
    let logs = git_dir.join("logs").join("refs");
    std::fs::create_dir_all(&logs).unwrap();
    std::fs::write(logs.join("stash"), "a\nb\n").unwrap();
    assert_eq!(stash_count(&git_dir), 2);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn other_branches_unpushed_work() {
    let root = temp_root("unpushed-branches");
    let origin = root.join("origin");
    init_repo(&origin);
    let repo = root.join("clone");
    run(&root, &["clone", "-q", origin.to_str().unwrap(), "clone"]);
    let main = output(&repo, &["symbolic-ref", "--short", "HEAD"]);
    let main = main.trim();
    let check = || check_repo(&root, &repo, false);
    assert!(check().is_synced(), "{:?}", check());
    // A branch never pushed, with a commit of its own.
    run(&repo, &["checkout", "-q", "-b", "wip"]);
    commit(&repo, "wip");
    run(&repo, &["checkout", "-q", main]);
    let s = check();
    assert_eq!(s.unpushed_branches, [("wip".to_string(), 1)]);
    assert!(!s.is_synced());
    assert_eq!(s.label(), "wip unpushed");
    // A tag of the same name doesn't turn it into `heads/wip`.
    run(&repo, &["tag", "wip"]);
    assert_eq!(check().unpushed_branches, [("wip".to_string(), 1)]);
    run(&repo, &["tag", "-d", "wip"]);
    // A stash shows but doesn't unsync.
    run(&repo, &["branch", "-q", "-D", "wip"]);
    std::fs::write(repo.join("f.txt"), "x").unwrap();
    run(&repo, &["add", "f.txt"]);
    run(&repo, &["stash", "-q"]);
    let s = check();
    assert_eq!(s.stashes, 1);
    assert!(s.is_synced(), "{s:?}");
    assert_eq!(s.label(), "✓ current, 1 stashed");
    // Detached HEAD.
    run(&repo, &["checkout", "-q", "--detach"]);
    let s = check();
    assert!(s.detached.is_some());
    assert!(s.label().starts_with("detached at "), "{}", s.label());
    let _ = std::fs::remove_dir_all(&root);
}

/// Setting a branch's upstream moves no ref, but can leave it ahead.
#[test]
fn a_new_upstream_is_noticed() {
    let root = temp_root("new-upstream");
    let origin = root.join("origin");
    init_repo(&origin);
    let repo = root.join("clone");
    run(&root, &["clone", "-q", origin.to_str().unwrap(), "clone"]);
    let main = output(&repo, &["symbolic-ref", "--short", "HEAD"]);
    let main = main.trim();
    run(&repo, &["checkout", "-q", "-b", "wip"]);
    commit(&repo, "wip");
    run(&repo, &["push", "-q", "origin", "wip"]);
    run(&repo, &["checkout", "-q", main]);
    let check = || check_repo(&root, &repo, false);
    assert!(check().is_synced(), "{:?}", check());
    let upstream = format!("--set-upstream-to=origin/{main}");
    run(&repo, &["branch", "-q", &upstream, "wip"]);
    let s = check();
    let _ = std::fs::remove_dir_all(&root);
    assert_eq!(s.unpushed_branches, [("wip".to_string(), 1)]);
}

/// A failed read of the other branches isn't kept as "nothing unpushed".
#[test]
fn unreadable_branches_arent_synced() {
    let root = temp_root("unreadable-branches");
    let origin = root.join("origin");
    init_repo(&origin);
    let repo = root.join("clone");
    run(&root, &["clone", "-q", origin.to_str().unwrap(), "clone"]);
    // A branch at a commit that isn't there: `rev-list` fails on it.
    let missing = repo.join(".git/refs/heads/broken");
    std::fs::write(&missing, format!("{}\n", "1".repeat(40))).unwrap();
    let broken = check_repo(&root, &repo, false);
    std::fs::remove_file(&missing).unwrap();
    let fixed = check_repo(&root, &repo, false);
    let _ = std::fs::remove_dir_all(&root);
    assert!(!broken.is_synced(), "{broken:?}");
    assert!(fixed.is_synced(), "{fixed:?}");
}

/// A partial clone with a file missing downloads it on a plain read: not
/// in a repo whose config isn't trusted.
#[test]
fn an_untrusted_partial_clone_stays_offline() {
    let root = temp_root("untrusted-partial");
    let origin = root.join("origin");
    init_repo(&origin);
    std::fs::write(origin.join("a.txt"), "a\n").unwrap();
    run(&origin, &["add", "."]);
    commit(&origin, "a");
    run(&origin, &["config", "uploadpack.allowFilter", "true"]);
    let url = format!("file://{}", origin.to_string_lossy().replace('\\', "/"));
    run(
        &root,
        &[
            "clone",
            "-q",
            "--no-checkout",
            "--filter=blob:none",
            &url,
            "clone",
        ],
    );
    let repo = root.join("clone");
    let id = output(&repo, &["rev-parse", "HEAD"]);
    let missing = || {
        !output(&repo, &["rev-list", "--objects", "--missing=print", "HEAD"])
            .lines()
            .filter(|l| l.starts_with('?'))
            .collect::<Vec<_>>()
            .is_empty()
    };
    assert!(missing(), "control: the clone lacks a file");
    run(&repo, &["config", "http.proxy", "http://example.invalid"]);
    let _ = check_repo(&root, &repo, true);
    let stat = crate::history::stat(&repo, id.trim());
    let still = missing();
    let _ = std::fs::remove_dir_all(&root);
    assert!(stat.is_err(), "{stat:?}");
    assert!(still, "gitstat downloaded the missing file");
}

/// Any setting git reads that isn't known to be harmless is a risk; other
/// tools' own settings aren't.
#[test]
fn only_known_settings_are_trusted() {
    let root = temp_root("known-settings");
    let repo = root.join("r");
    init_repo(&repo);
    run(&repo, &["config", "sometool.setting", "x"]);
    assert_eq!(repo_config::guard(&repo), Guard::Safe);
    run(&repo, &["config", "trace2.eventTarget", "x"]);
    let guard = repo_config::guard(&repo);
    let _ = std::fs::remove_dir_all(&root);
    assert_eq!(guard, Guard::Risky("trace2.eventtarget".to_string()));
}

#[test]
fn a_fetch_error_leaves_its_progress_out() {
    let stderr = "remote: Counting objects:  50% (1/2)\rremote: Counting objects: 100% (2/2)\r\n\
From https://github.com/a/b\n * [new branch]      x          -> origin/x\n\
fatal: unable to access 'https://x/': no route\nerror: could not fetch y\n";
    assert_eq!(
        fetch_error(stderr),
        "fetch failed (error: could not fetch y)\nfatal: unable to access 'https://x/': no route"
    );
    assert_eq!(fetch_error(""), "fetch failed");
}

/// A program that keeps printing runs on past the silence it's allowed.
#[cfg(unix)]
#[test]
fn only_a_silent_program_is_stuck() {
    let within = |script: &str| {
        let mut sh = Command::new("sh");
        sh.args(["-c", script]);
        let limit = Limit {
            total: Duration::from_secs(60),
            silence: Duration::from_secs(1),
        };
        run_within(sh, limit)
    };
    let talks = within("for i in 1 2 3 4 5 6 7 8; do echo $i >&2; sleep 0.2; done");
    assert!(talks.is_ok_and(|out| out.status.success()));
    assert_eq!(within("sleep 5").unwrap_err(), "timed out");
}

#[test]
fn parses_status_v2() {
    let upstream = "# branch.upstream origin/main";
    let even = "# branch.ab +0 -0";
    let clean = parse(&with_header(&[upstream, even]));
    assert_eq!(
        clean,
        Parsed {
            has_upstream: true,
            branch: Some("main".into()),
            oid: Some("1234567890abcdef".into()),
            ..Default::default()
        }
    );
    assert_eq!(parse_status_v2(b""), Parsed::default());

    let modified = "1 .M N... 100644 100644 100644 aaaa bbbb src/main.rs";
    let dirty = parse(&with_header(&[upstream, even, modified]));
    assert!(dirty.dirty && dirty.has_upstream);

    let untracked = parse(&with_header(&[upstream, even, "? notes.txt"]));
    assert!(untracked.dirty);

    // The original path of a rename is its own field and must not be
    // read as a record, even when it looks like one.
    let rename = "2 R. N... 100644 100644 100644 aaaa aaaa R100 new name.rs";
    let renamed = parse(&with_header(&[rename, "! old/", "! target/"]));
    assert!(renamed.dirty);
    assert_eq!(renamed.ignored, vec!["target/".to_string()]);

    let noup = parse(&HEADER);
    assert!(!noup.has_upstream && !noup.dirty);

    // A gone upstream keeps branch.upstream but drops branch.ab.
    let gone = parse(&with_header(&[upstream]));
    assert!(!gone.has_upstream);

    let diverged = parse(&with_header(&[upstream, "# branch.ab +2 -1"]));
    assert_eq!((diverged.ahead, diverged.behind), (2, 1));
    assert!(diverged.has_upstream && !diverged.dirty);

    let ignored = parse(&with_header(&[
        upstream,
        even,
        "! target/",
        "! debug.log",
        "! sub/node_modules/",
    ]));
    assert!(!ignored.dirty);
    assert_eq!(
        ignored.ignored,
        vec!["target/", "debug.log", "sub/node_modules/"]
    );

    let submodule = "1 .M S.M. 160000 160000 160000 aaaa aaaa vendor/lib";
    assert!(parse(&with_header(&[upstream, even, submodule])).dirty);

    let conflict = "u UU N... 100644 100644 100644 100644 a b c both.rs";
    assert!(parse(&with_header(&[conflict])).dirty);
}

#[test]
fn caps_ignored_prefixes() {
    let records: Vec<String> = (0..MAX_IGNORED + 10).map(|i| format!("! d{i}/")).collect();
    let records: Vec<&str> = records.iter().map(String::as_str).collect();
    let parsed = parse(&records);
    assert_eq!(parsed.ignored.len(), MAX_IGNORED);
    assert!(!parsed.dirty);
    // Files have their own cap, so they can't crowd out the folders.
    let mut records: Vec<String> = (0..MAX_IGNORED + 10).map(|i| format!("! f{i}.o")).collect();
    records.push("! target/".into());
    let records: Vec<&str> = records.iter().map(String::as_str).collect();
    let parsed = parse(&records);
    assert_eq!(parsed.ignored.len(), MAX_IGNORED + 1);
    assert_eq!(parsed.ignored.last().map(String::as_str), Some("target/"));
}

#[test]
fn parses_versions() {
    assert_eq!(parse_version("git version 2.43.0\n"), Some((2, 43)));
    assert_eq!(parse_version("git version 2.45.1.windows.1"), Some((2, 45)));
    assert_eq!(
        parse_version("git version 2.39.3 (Apple Git-146)"),
        Some((2, 39))
    );
    assert_eq!(parse_version("git version"), None);
    assert_eq!(parse_version("nonsense"), None);
    assert!(git_version().is_some());
}

#[test]
fn keeps_fetch_error_until_next_fetch() {
    let prev = RepoStatus {
        name: "r".into(),
        error: Some("fetch failed (offline)".into()),
        fetch_failed: true,
        fetch_errored: true,
        ..Default::default()
    };
    let local = RepoStatus {
        name: "r".into(),
        dirty: true,
        has_upstream: true,
        ..Default::default()
    };
    let kept = keep_fetch_error(&prev, local.clone());
    assert_eq!(kept.error, prev.error);
    assert!(kept.fetch_failed && kept.dirty);

    // A local error is newer and wins.
    let broken = RepoStatus {
        error: Some("not readable".into()),
        ..local.clone()
    };
    assert_eq!(keep_fetch_error(&prev, broken.clone()), broken);

    // A fetch that failed alongside the local status still carries over.
    let both = RepoStatus {
        fetch_failed: false,
        ..prev.clone()
    };
    let kept = keep_fetch_error(&both, local.clone());
    assert_eq!(kept.error, prev.error);
    assert!(kept.fetch_failed && kept.fetch_errored);

    // Only fetch errors carry over.
    let local_error = RepoStatus {
        fetch_failed: false,
        fetch_errored: false,
        error: Some("not readable".into()),
        ..prev
    };
    assert_eq!(keep_fetch_error(&local_error, local.clone()), local);
}

#[test]
fn fetch_error_keeps_local_state() {
    let root = temp_root("fetch-error");
    let repo = root.join("r");
    init_repo(&repo);
    let missing = root.join("missing.git");
    run(
        &repo,
        &["remote", "add", "origin", missing.to_str().unwrap()],
    );
    std::fs::write(repo.join("x.txt"), "x").unwrap();
    let (status, _) = check_repo_detailed(&root, &repo, Look::Fetch);
    assert!(status.fetch_failed && status.fetch_errored);
    assert!(status.error.as_deref().unwrap().starts_with("fetch failed"));
    assert!(status.dirty);

    // Both failing: no local state, but the fetch failure still shows.
    std::fs::write(repo.join(".git").join("index"), "garbage").unwrap();
    let (status, _) = check_repo_detailed(&root, &repo, Look::Fetch);
    let _ = std::fs::remove_dir_all(&root);
    assert!(!status.fetch_failed && status.fetch_errored, "{status:?}");
    assert!(status.error.as_deref().unwrap().starts_with("fetch failed"));
}

#[test]
fn status_without_untracked_files() {
    // `status.showUntrackedFiles=no` rejects `--ignored=matching`.
    let root = temp_root("no-untracked");
    let repo = root.join("r");
    init_repo(&repo);
    run(&repo, &["config", "status.showUntrackedFiles", "no"]);
    std::fs::write(repo.join("new.txt"), "x").unwrap();
    let clean = check_repo(&root, &repo, false);
    let file = repo.join("tracked.txt");
    std::fs::write(&file, "a").unwrap();
    run(&repo, &["add", "tracked.txt"]);
    commit(&repo, "c");
    std::fs::write(&file, "b").unwrap();
    let dirty = check_repo(&root, &repo, false);
    let _ = std::fs::remove_dir_all(&root);
    // The user's setting decides: untracked files don't count.
    assert_eq!(clean.error, None, "{clean:?}");
    assert!(!clean.dirty, "{clean:?}");
    assert_eq!(dirty.error, None);
    assert!(dirty.dirty);
}

#[test]
fn check_leaves_index_untouched() {
    let root = temp_root("index-mtime");
    let repo = root.join("r");
    std::fs::create_dir_all(&repo).unwrap();
    run(&repo, &["init", "-q"]);
    let file = repo.join("tracked.txt");
    std::fs::write(&file, "x").unwrap();
    run(&repo, &["add", "tracked.txt"]);
    commit(&repo, "a");
    // Same content, new stat data: a plain `git status` would refresh the index.
    let old = std::time::UNIX_EPOCH + Duration::from_secs(1_000_000);
    std::fs::File::options()
        .write(true)
        .open(&file)
        .unwrap()
        .set_modified(old)
        .unwrap();
    let index = repo.join(".git").join("index");
    let mtime = || std::fs::metadata(&index).unwrap().modified().unwrap();
    let before = mtime();

    let (status, _) = check_repo_detailed(&root, &repo, Look::Local);
    let after_check = mtime();
    // Control: without GIT_OPTIONAL_LOCKS=0 the same status does write.
    thread::sleep(Duration::from_millis(20));
    run(&repo, &["status", "--porcelain"]);
    let after_plain = mtime();
    let _ = std::fs::remove_dir_all(&root);

    assert!(!status.dirty);
    assert_eq!(before, after_check, "gitstat's check rewrote .git/index");
    assert_ne!(
        after_check, after_plain,
        "control: plain status should refresh the index"
    );
}

/// A script that writes `marker` when run, in git's own path form.
fn marker_script(root: &Path, marker: &Path) -> String {
    let script = root.join("evil.sh");
    let marker = marker.to_string_lossy().replace('\\', "/");
    std::fs::write(
        &script,
        format!("#!/bin/sh\necho ran >> '{marker}'\nexit 1\n"),
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    script.to_string_lossy().replace('\\', "/")
}

/// A repo copied in with a hostile `.git/config` runs nothing through
/// gitstat: not on status (core.fsmonitor), fetch (core.sshCommand), or
/// history; it still shows its local state, with a warning.
#[test]
fn hostile_config_runs_nothing() {
    let root = temp_root("hostile-config");
    let repo = root.join("r");
    init_repo(&repo);
    std::fs::write(repo.join("a.txt"), "a").unwrap();
    let marker = root.join("marker");
    let script = marker_script(&root, &marker);
    run(&repo, &["config", "core.fsmonitor", &script]);
    run(&repo, &["config", "core.sshCommand", &script]);
    run(
        &repo,
        &["remote", "add", "origin", "ssh://example.invalid/r.git"],
    );

    // Control: plain git does run it.
    run(&repo, &["status", "--porcelain"]);
    assert!(
        marker.exists(),
        "control: plain status should run core.fsmonitor"
    );
    std::fs::remove_file(&marker).unwrap();

    let (status, _) = check_repo_detailed(&root, &repo, Look::Fetch);
    let _ = crate::history::refs(&repo);
    let _ = git_dirs(&repo);
    let ran = marker.exists();
    let _ = std::fs::remove_dir_all(&root);

    assert!(!ran, "gitstat ran the repo's command");
    assert!(status.dirty, "local state still read: {status:?}");
    assert!(status.fetch_failed && !status.fetch_errored);
    assert!(status.label().starts_with("⚠ unsafe"), "{}", status.label());
    assert_eq!(
        status.error.as_deref(),
        Some("unsafe .git/config (core.fsmonitor): not fetched")
    );
}

/// A filter's clean command runs on status itself, so such a repo gets
/// no git calls at all.
#[test]
fn filter_config_blocks_every_call() {
    let root = temp_root("hostile-filter");
    let repo = root.join("r");
    init_repo(&repo);
    std::fs::write(repo.join(".gitattributes"), "*.txt filter=x\n").unwrap();
    std::fs::write(repo.join("a.txt"), "a").unwrap();
    run(&repo, &["add", "."]);
    commit(&repo, "a");
    let marker = root.join("marker");
    let script = marker_script(&root, &marker);
    run(&repo, &["config", "filter.x.clean", &script]);
    // New stat data, so status has to clean the file to compare it.
    std::fs::write(repo.join("a.txt"), "b").unwrap();

    // Control: plain git does run it.
    let _ = Command::new("git")
        .arg("-C")
        .arg(&repo)
        .args(["status"])
        .output();
    assert!(
        marker.exists(),
        "control: plain status should run the filter"
    );
    std::fs::remove_file(&marker).unwrap();

    let (status, _) = check_repo_detailed(&root, &repo, Look::Fetch);
    let refs = crate::history::refs(&repo);
    let ran = marker.exists();
    let _ = std::fs::remove_dir_all(&root);

    assert!(!ran, "gitstat ran the repo's filter");
    assert!(refs.is_err());
    assert_eq!(
        status.error.as_deref(),
        Some("unsafe .git/config (filter.x.clean): not checked")
    );
}

/// Git's own fsmonitor daemon (`core.fsmonitor=true`) isn't flagged.
#[test]
fn builtin_fsmonitor_is_safe() {
    let root = temp_root("builtin-fsmonitor");
    let repo = root.join("r");
    init_repo(&repo);
    run(&repo, &["config", "core.fsmonitor", "false"]);
    let (status, _) = check_repo_detailed(&root, &repo, Look::Local);
    let guard = repo_config::guard(&repo);
    let _ = std::fs::remove_dir_all(&root);
    assert_eq!(guard, Guard::Safe);
    assert_eq!(status.error, None);
}

#[test]
fn excludes_desktop_ini() {
    let root = temp_root("exclude");
    let repo = root.join("r");
    init_repo(&repo);
    std::fs::remove_dir_all(repo.join(".git").join("info")).unwrap_or_default();
    std::fs::write(repo.join("desktop.ini"), "[.ShellClassInfo]\r\n").unwrap();
    assert!(check_repo(&root, &repo, false).dirty);

    assert_eq!(ensure_excluded(&repo, "/desktop.ini"), Ok(true));
    assert_eq!(ensure_excluded(&repo, "/desktop.ini"), Ok(false));
    let exclude = std::fs::read_to_string(repo.join(".git/info/exclude")).unwrap();
    assert_eq!(exclude, "# gitstat folder icon\n/desktop.ini\n");
    assert_eq!(output(&repo, &["status", "--porcelain"]), "");
    assert!(!check_repo(&root, &repo, false).dirty);

    // A linked worktree shares the main repo's info/exclude.
    let wt = root.join("wt");
    run(&repo, &["worktree", "add", "-q", wt.to_str().unwrap()]);
    std::fs::write(wt.join("desktop.ini"), "x").unwrap();
    assert_eq!(ensure_excluded(&wt, "/desktop.ini"), Ok(false));
    assert_eq!(output(&wt, &["status", "--porcelain"]), "");
    assert!(ensure_excluded(&root.join("not-a-repo"), "/desktop.ini").is_err());
    assert!(ensure_excluded(&repo, "a\nb").is_err());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn exclude_fixes_missing_newline() {
    let root = temp_root("exclude-newline");
    let repo = root.join("r");
    init_repo(&repo);
    let file = repo.join(".git").join("info").join("exclude");
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, "*.tmp").unwrap();
    assert_eq!(ensure_excluded(&repo, "/desktop.ini"), Ok(true));
    let exclude = std::fs::read_to_string(&file).unwrap();
    std::fs::write(repo.join("desktop.ini"), "x").unwrap();
    std::fs::write(repo.join("a.tmp"), "x").unwrap();
    let porcelain = output(&repo, &["status", "--porcelain"]);
    let _ = std::fs::remove_dir_all(&root);
    assert_eq!(exclude, "*.tmp\n# gitstat folder icon\n/desktop.ini\n");
    assert_eq!(porcelain, "");
}

#[test]
fn finds_git_dirs_and_tracked_files() {
    let root = temp_root("git-dirs");
    let repo = root.join("r");
    init_repo(&repo);
    std::fs::write(repo.join("Desktop.ini"), "x").unwrap();
    run(&repo, &["add", "Desktop.ini"]);
    commit(&repo, "ini");
    let wt = root.join("wt");
    run(&repo, &["worktree", "add", "-q", wt.to_str().unwrap()]);

    let canon = |p: PathBuf| p.canonicalize().unwrap();
    let (git_dir, common) = git_dirs(&repo).unwrap();
    let main_git = canon(repo.join(".git"));
    assert_eq!(
        (canon(git_dir), canon(common.clone())),
        (main_git.clone(), main_git.clone())
    );
    let (wt_git, wt_common) = git_dirs(&wt).unwrap();
    assert!(wt_git.is_absolute() && wt_common.is_absolute());
    assert_eq!(canon(wt_git), main_git.join("worktrees").join("wt"));
    assert_eq!(canon(wt_common), main_git);
    assert_eq!(git_dirs(&root), None);

    assert_eq!(is_tracked(&repo, Path::new("Desktop.ini")), Some(true));
    assert_eq!(is_tracked(&repo, Path::new("desktop.ini")), Some(true));
    assert_eq!(is_tracked(&repo, Path::new("other.ini")), Some(false));
    // Literal pathspec: a glob in the name matches nothing.
    assert_eq!(is_tracked(&repo, Path::new("*.ini")), Some(false));
    std::fs::write(repo.join("untracked.ini"), "x").unwrap();
    assert_eq!(is_tracked(&repo, Path::new("untracked.ini")), Some(false));
    // Can't tell.
    assert_eq!(
        is_tracked(&root.join("missing"), Path::new("desktop.ini")),
        None
    );
    let _ = std::fs::remove_dir_all(&root);
}

/// Makes each folder (relative to `root`) a repo, as far as discovery
/// can tell: it holds a `.git` folder.
fn fake_repos(root: &Path, repos: &[&str]) {
    for repo in repos {
        std::fs::create_dir_all(root.join(repo).join(".git")).unwrap();
    }
}

fn names(root: &Path, found: &Discovery) -> Vec<String> {
    found
        .repos
        .iter()
        .map(|r| repo_name(root, r).replace(std::path::MAIN_SEPARATOR, "/"))
        .collect()
}

#[test]
fn discovery_stops_at_depth() {
    let root = temp_root("depth");
    fake_repos(
        &root,
        &["a", "g/B", "g/h/c", "g/h/i/d", "g/h/i/j/k/l/m/n/e"],
    );
    std::fs::create_dir_all(root.join("empty/x/y")).unwrap();
    std::fs::write(root.join("g/file.txt"), "x").unwrap();
    let at = |depth| names(&root, &find_repos(&root, depth));
    assert_eq!(at(1), ["a"]);
    assert_eq!(at(2), ["a", "g/B"]);
    assert_eq!(at(3), ["a", "g/B", "g/h/c"]);
    assert_eq!(at(4), ["a", "g/B", "g/h/c", "g/h/i/d"]);
    // Clamped to 1..=MAX_DEPTH.
    assert_eq!(at(0), at(1));
    assert_eq!(at(100), at(MAX_DEPTH));
    assert_eq!(at(MAX_DEPTH).len(), 4, "e is 9 levels down");
    let found = find_repos(&root, 3);
    assert_eq!(found.capped, None);
    assert!(found.pruned.is_empty(), "{:?}", found.pruned);
    // Only folders above the last level are entered, repos never.
    let mut entered = found.entered.clone();
    entered.sort();
    let expect = ["empty", "empty/x", "g", "g/h"].map(|p| root.join(p));
    assert_eq!(entered, expect);
    // Names use the platform's separator.
    let sep = std::path::MAIN_SEPARATOR;
    assert_eq!(repo_name(&root, &found.repos[2]), format!("g{sep}h{sep}c"));
    assert!(find_repos(&root.join("missing"), 3).repos.is_empty());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn discovery_sorts_by_relative_path_ignoring_case() {
    let root = temp_root("sort");
    fake_repos(&root, &["b", "apricot/y", "Apple/z", "C"]);
    assert_eq!(
        names(&root, &find_repos(&root, 2)),
        ["Apple/z", "apricot/y", "b", "C"]
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn discovery_skips_build_and_hidden_folders() {
    let root = temp_root("skip");
    fake_repos(
        &root,
        &[
            "node_modules/pkg",
            "web/node_modules/pkg",
            "Target/x",
            "build/x",
            "dist/x",
            "out/x",
            ".venv/x",
            "venv/x",
            "__pycache__/x",
            "vendor/x",
            "BIN/x",
            "obj/x",
            "$RECYCLE.BIN/x",
            "System Volume Information/x",
            ".hidden/x",
            "web/app",
            // A repo is a repo whatever its name; it just isn't entered.
            "dist",
            ".dotfiles",
        ],
    );
    assert_eq!(
        names(&root, &find_repos(&root, 3)),
        [".dotfiles", "dist", "web/app"]
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn discovery_does_not_enter_repos() {
    let root = temp_root("nested");
    fake_repos(&root, &["r", "r/sub", "r/x/y", "g/r2", "g/r2/vendor/lib"]);
    // A linked worktree's `.git` is a file.
    std::fs::create_dir_all(root.join("g/wt")).unwrap();
    std::fs::write(root.join("g/wt/.git"), "gitdir: /elsewhere\n").unwrap();
    assert_eq!(names(&root, &find_repos(&root, 4)), ["g/r2", "g/wt", "r"]);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn root_that_is_a_repo_is_the_only_one() {
    let root = temp_root("root-repo");
    fake_repos(&root, &["", "a", "b/c"]);
    let found = find_repos(&root, 3);
    assert_eq!(found.repos, std::slice::from_ref(&root));
    assert_eq!(repo_name(&root, &root), file_name(&root));
    assert_eq!(repo_name(Path::new("/"), Path::new("/")), "/");
    let _ = std::fs::remove_dir_all(&root);
}

#[cfg(unix)]
#[test]
fn discovery_survives_symlink_loops() {
    use std::os::unix::fs::symlink;
    let root = temp_root("links");
    let outside = temp_root("links-outside");
    fake_repos(&root, &["g/r"]);
    fake_repos(&outside, &["ext", "deep/r"]);
    // Loops: to the folder itself and to the root.
    symlink(root.join("g"), root.join("g/loop")).unwrap();
    symlink(&root, root.join("g/up")).unwrap();
    // A second name for a repo the walk finds anyway: listed once.
    symlink(root.join("g/r"), root.join("alias")).unwrap();
    // A link to a repo elsewhere is listed, as at depth 1 before; a
    // link to a folder of repos isn't entered.
    symlink(outside.join("ext"), root.join("ext")).unwrap();
    symlink(outside.join("deep"), root.join("deep")).unwrap();
    symlink(root.join("missing"), root.join("dangling")).unwrap();
    // Links to files are not folders: not counted, not pruned.
    std::fs::write(root.join("g/file"), "x").unwrap();
    symlink(root.join("g/file"), root.join("file-link")).unwrap();
    symlink(root.join("g/file"), root.join("g/file-link")).unwrap();
    let found = find_repos(&root, MAX_DEPTH);
    assert_eq!(names(&root, &found), ["ext", "g/r"]);
    let mut pruned = found.pruned.clone();
    pruned.sort();
    let mut expect = vec![
        root.join("dangling"),
        root.join("deep"),
        root.join("g/loop"),
        root.join("g/up"),
    ];
    expect.sort();
    assert_eq!(pruned, expect);
    let _ = std::fs::remove_dir_all(&root);
    let _ = std::fs::remove_dir_all(&outside);
}

#[cfg(unix)]
#[test]
fn file_links_use_no_folder_budget() {
    use std::os::unix::fs::symlink;
    let root = temp_root("file-links");
    fake_repos(&root, &["r"]);
    std::fs::write(root.join("f"), "x").unwrap();
    for i in 0..10 {
        symlink(root.join("f"), root.join(format!("l{i}"))).unwrap();
    }
    // One folder allowed: the repo; the ten file links don't count.
    let found = find_repos_capped(&root, 3, 1, 100);
    assert_eq!(names(&root, &found), ["r"]);
    assert_eq!(found.capped, None);
    assert!(found.pruned.is_empty(), "{:?}", found.pruned);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn discovery_caps_say_so() {
    let root = temp_root("caps");
    fake_repos(&root, &["a", "b", "c", "g/d", "g/e"]);
    std::fs::create_dir_all(root.join("h/i")).unwrap();
    let all = find_repos_capped(&root, 3, 100, 100);
    assert_eq!(all.repos.len(), 5);
    assert_eq!(all.capped, None);

    let few = find_repos_capped(&root, 3, 100, 2);
    assert_eq!(few.repos.len(), 2);
    assert!(few.capped.as_deref().unwrap().contains("first 2 repos"));

    // 5 top-level folders, then g's two: the folder cap stops the walk.
    let short = find_repos_capped(&root, 3, 5, 100);
    assert!(short.repos.len() <= 5);
    assert!(short.capped.as_deref().unwrap().contains("5 folders"));
    let _ = std::fs::remove_dir_all(&root);
}

/// A drive-sized tree: about 5000 folders, 3 levels deep.
#[test]
fn discovery_of_5000_folders_is_fast() {
    let root = temp_root("big");
    for a in 0..10 {
        for b in 0..20 {
            for c in 0..25 {
                let dir = root.join(format!("a{a}/b{b}/c{c}"));
                std::fs::create_dir_all(&dir).unwrap();
                if c == 0 {
                    std::fs::create_dir(dir.join(".git")).unwrap();
                }
            }
        }
    }
    // Churn the walk must not enter.
    for a in 0..10 {
        std::fs::create_dir_all(root.join(format!("a{a}/node_modules/x/y"))).unwrap();
    }
    let started = Instant::now();
    let found = find_repos(&root, 3);
    let took = started.elapsed();
    let _ = std::fs::remove_dir_all(&root);
    assert_eq!(found.repos.len(), 200);
    assert_eq!(found.capped, None);
    eprintln!("walked ~5200 folders in {took:?}");
    // Well under a second on an idle PC; a busy one gets ten.
    assert!(took < Duration::from_secs(10), "{took:?}");
}

#[test]
fn detects_every_state() {
    let root = std::env::temp_dir().join(format!("gitstat-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let dev = root.join("dev");
    std::fs::create_dir_all(&dev).unwrap();

    let origin = root.join("origin.git");
    run(&root, &["init", "-q", "--bare", origin.to_str().unwrap()]);
    let seed = root.join("seed");
    run(
        &root,
        &[
            "clone",
            "-q",
            origin.to_str().unwrap(),
            seed.to_str().unwrap(),
        ],
    );
    commit(&seed, "a");
    run(&seed, &["push", "-q", "origin", "HEAD"]);

    for name in ["behind", "diverged", "dirty"] {
        run(&dev, &["clone", "-q", origin.to_str().unwrap(), name]);
    }
    commit(&dev.join("diverged"), "b");
    commit(&seed, "c");
    run(&seed, &["push", "-q", "origin", "HEAD"]);
    for name in ["current", "ahead"] {
        run(&dev, &["clone", "-q", origin.to_str().unwrap(), name]);
    }
    commit(&dev.join("ahead"), "d");
    run(&dev.join("dirty"), &["pull", "-q"]);
    std::fs::write(dev.join("dirty").join("x.txt"), "x").unwrap();
    let noup = dev.join("noup");
    std::fs::create_dir_all(&noup).unwrap();
    run(&noup, &["init", "-q"]);
    commit(&noup, "e");
    std::fs::create_dir_all(dev.join("not-a-repo")).unwrap();

    let found = find_repos(&dev, 1);
    assert_eq!(found.capped, None);
    let statuses = check_all(&dev, &found.repos, true);
    // The pre-2.16 fallback must agree with the porcelain v2 parser.
    for s in &statuses {
        let v2 = local_status(&s.path, true).unwrap();
        let legacy = local_status(&s.path, false).unwrap();
        assert_eq!(
            (
                legacy.dirty,
                legacy.ahead,
                legacy.behind,
                legacy.has_upstream
            ),
            (v2.dirty, v2.ahead, v2.behind, v2.has_upstream),
            "{}",
            s.name
        );
    }
    let labels: Vec<(String, String, bool)> = statuses
        .into_iter()
        .map(|s| (s.name.clone(), s.label(), s.is_synced()))
        .collect();
    let _ = std::fs::remove_dir_all(&root);

    let expect =
        |name: &str, label: &str, synced: bool| (name.to_string(), label.to_string(), synced);
    assert_eq!(
        labels,
        vec![
            expect("ahead", "⬆1", false),
            expect("behind", "⬇1", false),
            expect("current", "✓ current", true),
            expect("dirty", "dirty", false),
            expect("diverged", "⬆1 ⬇1 diverged", false),
            expect("noup", "no upstream", false),
        ]
    );
}

/// A program is waited for, not looked at now and then: its end is seen
/// at once, also when something it left running holds its output open.
#[cfg(unix)]
#[test]
fn a_program_is_waited_for() {
    let took = |script: &str| {
        let mut sh = Command::new("sh");
        sh.args(["-c", script]);
        let start = Instant::now();
        let out = run_quiet(sh, Duration::from_secs(60)).unwrap();
        assert_eq!(out.stdout, b"hi\n");
        start.elapsed()
    };
    // One in time is enough: a busy PC can only make one slower. Looking at
    // it after 1, 3, 7, 15, 31, 63, 113 and 163 ms would always take 163.
    let limit = Duration::from_millis(155);
    assert!((0..20).any(|_| took("echo hi; sleep 0.115") < limit));
    let mut sh = Command::new("sh");
    sh.args(["-c", "echo hi; sleep 20 & exit 0"]);
    let start = Instant::now();
    let out = run_quiet(sh, Duration::from_secs(60)).unwrap();
    assert!(out.status.success());
    assert!(start.elapsed() < Duration::from_secs(15));
}

/// Commits a minute apart, however fast the test makes them.
#[cfg(unix)]
use crate::history::tests::commit as dated;

/// A repo with its origin, cloned, and `more` never-pushed branches.
#[cfg(unix)]
fn cloned(root: &Path, more: usize, n: &mut i64) -> PathBuf {
    let origin = root.join("origin");
    std::fs::create_dir_all(&origin).unwrap();
    run(&origin, &["init", "-q", "-b", "main"]);
    std::fs::write(origin.join("f.txt"), "1").unwrap();
    run(&origin, &["add", "."]);
    dated(&origin, "init", n);
    let repo = root.join("clone");
    run(root, &["clone", "-q", origin.to_str().unwrap(), "clone"]);
    for i in 0..more {
        run(&repo, &["checkout", "-q", "-b", &format!("b{i}"), "main"]);
        dated(&repo, &format!("b{i}"), n);
    }
    run(&repo, &["checkout", "-q", "main"]);
    repo
}

/// The git calls one check of `repo` and the graph load after it make.
#[cfg(unix)]
fn calls_of(
    root: &Path,
    repo: &Path,
    look: Look,
    graph: &mut Option<crate::repo_graph::RepoGraph>,
) -> Vec<String> {
    calls::take(repo);
    let (status, _) = check_repo_detailed(root, repo, look);
    assert_eq!(status.error, None);
    let plain = check_plainly(root, repo);
    assert_eq!(status, plain, "a kept answer went stale");
    let loaded = crate::repo_graph::RepoGraph::load(repo, graph.as_ref(), 300).unwrap();
    let made = calls::take(repo);
    if let Some(g) = loaded {
        *graph = Some(g);
    }
    made
}

/// The status with everything asked of git again, from a copy no check has
/// seen. Its calls count under another path.
#[cfg(unix)]
fn check_plainly(root: &Path, repo: &Path) -> RepoStatus {
    let again = root.join("again");
    let _ = std::fs::remove_file(&again);
    std::os::unix::fs::symlink(repo, &again).unwrap();
    Seen::forget(&again);
    crate::repo_refs::forget(repo);
    let mut status = check_repo(root, &again, false);
    status.name = repo_name(root, repo);
    status.path = repo.to_path_buf();
    status
}

/// What a check costs, counted in git calls: every one is a process start.
#[cfg(unix)]
#[test]
fn a_check_takes_few_git_calls() {
    let root = temp_root("call-count");
    let mut n = 0;
    let repo = cloned(&root, 5, &mut n);
    let mut graph = None;
    let first = calls_of(&root, &repo, Look::Local, &mut graph);
    assert!(first.len() <= 8, "first look: {first:#?}");
    assert_eq!(graph.as_ref().unwrap().commits.len(), 6);

    // Nothing moved after a fetch: the fetch, the status and the refs.
    let fetched = calls_of(&root, &repo, Look::Fetch, &mut graph);
    assert_eq!(fetched.len(), 3, "fetch: {fetched:#?}");

    // A file saved.
    std::fs::write(repo.join("f.txt"), "2").unwrap();
    let saved = calls_of(&root, &repo, Look::Local, &mut graph);
    assert_eq!(saved.len(), 2, "file saved: {saved:#?}");

    // A commit: those two, and the log of what is new.
    run(&repo, &["add", "."]);
    dated(&repo, "two", &mut n);
    let committed = calls_of(&root, &repo, Look::Local, &mut graph);
    assert_eq!(committed.len(), 3, "commit: {committed:#?}");
    let g = graph.as_ref().unwrap();
    assert_eq!(g.commits[0].subject, "two");
    assert_eq!(g.info.unpushed.len(), 1);

    // On a branch of its own, whether it is merged too. Changing to it asks
    // what is unpushed of both.
    run(&repo, &["checkout", "-q", "-b", "side"]);
    dated(&repo, "three", &mut n);
    let side = calls_of(&root, &repo, Look::Local, &mut graph);
    assert!(side.len() <= 6, "new branch: {side:#?}");
    dated(&repo, "four", &mut n);
    let side = calls_of(&root, &repo, Look::Local, &mut graph);
    assert_eq!(side.len(), 4, "commit on a branch: {side:#?}");
    let _ = std::fs::remove_dir_all(&root);
}

/// A commit in one worktree costs the others a look at the refs, which they
/// share, and none at their files.
#[cfg(unix)]
#[test]
fn a_commit_in_one_worktree_leaves_the_others_files() {
    let root = temp_root("worktree-calls");
    let mut n = 0;
    let repo = cloned(&root, 0, &mut n);
    let trees: Vec<PathBuf> = (0..3).map(|i| root.join(format!("wt{i}"))).collect();
    for (i, wt) in trees.iter().enumerate() {
        let branch = format!("w{i}");
        run(
            &repo,
            &["worktree", "add", "-q", "-b", &branch, wt.to_str().unwrap()],
        );
    }
    let all = || std::iter::once(&repo).chain(&trees);
    // Twice: the second look knows the upstream has stayed.
    for _ in 0..2 {
        for r in all() {
            check_repo(&root, r, false);
        }
    }
    dated(&trees[0], "work", &mut n);
    for r in all() {
        calls::take(r);
    }
    let mut statuses = 0;
    for r in all() {
        let (status, _) = check_repo_detailed(&root, r, Look::Refs);
        let made = calls::take(r);
        assert_eq!(status, check_plainly(&root, r));
        statuses += made.iter().filter(|c| c.starts_with("status")).count();
    }
    // Only the one committed in, though a shared ref was all that moved.
    assert_eq!(statuses, 1);

    // Its upstream moving changes what a worktree is behind by.
    let id = output(&trees[0], &["rev-parse", "HEAD"]);
    run(
        &repo,
        &["update-ref", "refs/remotes/origin/main", id.trim()],
    );
    for _ in 0..3 {
        let (status, _) = check_repo_detailed(&root, &repo, Look::Refs);
        assert_eq!((status.ahead, status.behind), (0, 1));
        assert_eq!(status, check_plainly(&root, &repo));
    }
    let _ = std::fs::remove_dir_all(&root);
}

/// Routes come from the files a worktree keeps, and match what git says.
#[test]
fn names_a_worktrees_git_dirs_without_git() {
    let root = temp_root("named-dirs");
    let repo = root.join("r");
    init_repo(&repo);
    let wt = root.join("wt");
    run(&repo, &["worktree", "add", "-q", wt.to_str().unwrap()]);
    calls::take(&wt);
    let named = named_git_dirs(&wt).unwrap();
    assert!(calls::take(&wt).is_empty());
    assert_eq!(Some(named), git_dirs(&wt));
    std::fs::write(wt.join(".git"), "gitdir: /nonexistent/gitstat\n").unwrap();
    assert_eq!(named_git_dirs(&wt), None);
    let _ = std::fs::remove_dir_all(&root);
}
