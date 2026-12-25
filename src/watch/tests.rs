use super::*;
use notify::event::{DataChange, MetadataKind, RenameMode};

const MODIFY: EventKind = EventKind::Modify(ModifyKind::Data(DataChange::Content));
const ATTRIB: EventKind = EventKind::Modify(ModifyKind::Metadata(MetadataKind::Any));
const CREATE: EventKind = EventKind::Create(CreateKind::Any);
const REMOVE: EventKind = EventKind::Remove(RemoveKind::Any);
const RENAME: EventKind = EventKind::Modify(ModifyKind::Name(RenameMode::To));
const RENAME_FROM: EventKind = EventKind::Modify(ModifyKind::Name(RenameMode::From));
const RENAME_ANY: EventKind = EventKind::Modify(ModifyKind::Name(RenameMode::Any));

/// Test paths don't exist: a name with an extension is a file, the rest
/// are folders.
fn fake_folder(path: &Path) -> bool {
    path.extension().is_none()
}

fn route(path: &str, git_dir: &str, common_dir: &str) -> RepoRoute {
    RepoRoute {
        path: path.into(),
        git_dir: git_dir.into(),
        common_dir: common_dir.into(),
        ignored: Vec::new(),
    }
}

/// `/dev` holds repo `r`, its linked worktree `wt`, and `gitstat` with the config.
fn router() -> Router {
    let mut router = Router::new("/dev".into(), 3, "/dev/gitstat/config.json".into());
    router.is_folder = fake_folder;
    router.set_repos(vec![
        route("/dev/r", "/dev/r/.git", "/dev/r/.git"),
        route("/dev/wt", "/dev/r/.git/worktrees/wt", "/dev/r/.git"),
        route("/dev/gitstat", "/dev/gitstat/.git", "/dev/gitstat/.git"),
    ]);
    router
}

fn classes(router: &Router, path: &str, kind: EventKind) -> Vec<(Option<String>, Class)> {
    router
        .classify(Path::new(path), &kind)
        .into_iter()
        .map(|(repo, class)| (repo.map(|r| r.to_string_lossy().into_owned()), class))
        .collect()
}

fn one(repo: &str, class: Class) -> Vec<(Option<String>, Class)> {
    vec![(Some(repo.to_string()), class)]
}

#[test]
fn git_dir_whitelist() {
    let router = router();
    for path in [
        "/dev/r/.git/index.lock",
        "/dev/r/.git/HEAD.lock",
        "/dev/r/.git/refs/heads/main.lock",
        "/dev/r/.git/objects/ab/cdef",
        "/dev/r/.git/objects/maintenance.lock",
        "/dev/r/.git/logs/HEAD",
        "/dev/r/.git/logs/refs/heads/main",
        "/dev/r/.git/FETCH_HEAD",
        "/dev/r/.git/ORIG_HEAD",
        "/dev/r/.git/MERGE_MSG",
        "/dev/r/.git/COMMIT_EDITMSG",
        "/dev/r/.git/rebase-merge/done",
        "/dev/r/.git/info/exclude",
        "/dev/r/.git/hooks/pre-commit",
        "/dev/r/.git/fsmonitor--daemon/cookies/1-2",
        "/dev/r/.git",
    ] {
        assert_eq!(
            classes(&router, path, MODIFY),
            one("/dev/r", Class::Ignore),
            "{path}"
        );
    }
    for path in [
        "/dev/r/.git/HEAD",
        "/dev/r/.git/index",
        "/dev/r/.git/config",
        "/dev/r/.git/packed-refs",
        "/dev/r/.git/refs/heads/main",
        "/dev/r/.git/refs/heads/feature/x",
        "/dev/r/.git/refs/tags/v1",
        "/dev/r/.git/refs/stash",
        "/dev/r/.git/MERGE_HEAD",
        "/dev/r/.git/rebase-merge",
        "/dev/r/.git/rebase-merge/msgnum",
    ] {
        let expect =
            if path.ends_with("HEAD") || path.ends_with("index") || path.contains("rebase-merge") {
                one("/dev/r", Class::GitMeta)
            } else {
                // Shared with the linked worktree.
                vec![
                    (Some("/dev/r".into()), Class::GitMeta),
                    (Some("/dev/wt".into()), Class::GitMeta),
                ]
            };
        assert_eq!(classes(&router, path, MODIFY), expect, "{path}");
    }
    assert_eq!(
        classes(&router, "/dev/r/.git/refs/remotes/origin/main", RENAME),
        vec![
            (Some("/dev/r".into()), Class::RemoteRefs),
            (Some("/dev/wt".into()), Class::RemoteRefs),
        ]
    );
}

#[test]
fn linked_worktree_routing() {
    let router = router();
    assert_eq!(
        classes(&router, "/dev/r/.git/worktrees/wt/HEAD", MODIFY),
        one("/dev/wt", Class::GitMeta)
    );
    assert_eq!(
        classes(&router, "/dev/r/.git/worktrees/wt/index", MODIFY),
        one("/dev/wt", Class::GitMeta)
    );
    assert_eq!(
        classes(&router, "/dev/r/.git/worktrees/wt/index.lock", CREATE),
        one("/dev/wt", Class::Ignore)
    );
    // A worktree that isn't one of ours.
    assert_eq!(
        classes(&router, "/dev/r/.git/worktrees/other/HEAD", MODIFY),
        one("/dev/r", Class::Ignore)
    );
    assert_eq!(
        classes(&router, "/dev/wt/src/main.rs", MODIFY),
        one("/dev/wt", Class::Worktree)
    );
    // A `.git` file pointing elsewhere is just a worktree file.
    assert_eq!(
        classes(&router, "/dev/wt/.git", MODIFY),
        one("/dev/wt", Class::Ignore)
    );
}

#[test]
fn git_dir_outside_the_root() {
    let mut router = Router::new("/dev".into(), 3, "/cfg/config.json".into());
    router.set_repos(vec![route(
        "/dev/wt",
        "/elsewhere/main/.git/worktrees/wt",
        "/elsewhere/main/.git",
    )]);
    assert_eq!(
        classes(&router, "/elsewhere/main/.git/worktrees/wt/HEAD", MODIFY),
        one("/dev/wt", Class::GitMeta)
    );
    assert_eq!(
        classes(&router, "/elsewhere/main/.git/refs/heads/main", MODIFY),
        one("/dev/wt", Class::GitMeta)
    );
    // The main repo's own HEAD isn't the worktree's.
    assert_eq!(
        classes(&router, "/elsewhere/main/.git/HEAD", MODIFY),
        vec![(None, Class::Ignore)]
    );
    assert_eq!(classes(&router, "/elsewhere/main/file", MODIFY), vec![]);
}

#[test]
fn top_level_and_repo_set() {
    let mut router = router();
    // A folder the last walk went into, so its removal counts.
    router.set_entered(&[PathBuf::from("/dev/new")]);
    for kind in [CREATE, REMOVE, RENAME] {
        assert_eq!(
            classes(&router, "/dev/new", kind),
            vec![(None, Class::RepoSet)]
        );
        assert_eq!(
            classes(&router, "/dev/r", kind),
            vec![(None, Class::RepoSet)]
        );
        assert_eq!(
            classes(&router, "/dev/x/.git", kind),
            vec![(None, Class::RepoSet)],
            "{kind:?}"
        );
        assert_eq!(
            classes(&router, "/dev/r/.git", kind),
            vec![(None, Class::RepoSet)]
        );
    }
    for kind in [MODIFY, ATTRIB] {
        assert_eq!(
            classes(&router, "/dev/r", kind),
            vec![(None, Class::Ignore)]
        );
    }
    // Outside the root, or the root itself.
    assert_eq!(classes(&router, "/dev", CREATE), vec![]);
    assert_eq!(classes(&router, "/other/r/x", CREATE), vec![]);
    assert_eq!(classes(&router, "/devx/r/x", CREATE), vec![]);
    // Inside a folder that isn't a repo.
    assert_eq!(
        classes(&router, "/dev/notes/todo.txt", MODIFY),
        vec![(None, Class::Ignore)]
    );
    assert_eq!(
        classes(&router, "/dev/x/.git/HEAD", CREATE),
        vec![(None, Class::Ignore)]
    );
}

/// `/d` (a whole drive, say) with repos at depths 1, 2 and 3.
fn deep_router(depth: usize) -> Router {
    let mut router = Router::new("/d".into(), depth, "/cfg/config.json".into());
    router.is_folder = fake_folder;
    // What the walk went into at depth 3.
    router.set_entered(&[
        PathBuf::from("/d/dev"),
        PathBuf::from("/d/dev/grp"),
        PathBuf::from("/d/old"),
    ]);
    router.set_repos(vec![
        route("/d/a", "/d/a/.git", "/d/a/.git"),
        route("/d/dev/b", "/d/dev/b/.git", "/d/dev/b/.git"),
        route("/d/dev/grp/c", "/d/dev/grp/c/.git", "/d/dev/grp/c/.git"),
    ]);
    router
}

const NEW_DIR: EventKind = EventKind::Create(CreateKind::Folder);
const NEW_FILE: EventKind = EventKind::Create(CreateKind::File);
const GONE_FILE: EventKind = EventKind::Remove(RemoveKind::File);
const GONE_DIR: EventKind = EventKind::Remove(RemoveKind::Folder);

#[test]
fn routes_repos_at_any_depth() {
    let router = deep_router(3);
    assert_eq!(
        classes(&router, "/d/dev/grp/c/src/main.rs", MODIFY),
        one("/d/dev/grp/c", Class::Worktree)
    );
    assert_eq!(
        classes(&router, "/d/dev/grp/c/.git/HEAD", MODIFY),
        one("/d/dev/grp/c", Class::GitMeta)
    );
    assert_eq!(
        classes(&router, "/d/dev/grp/c/.git/refs/remotes/o/m", RENAME),
        one("/d/dev/grp/c", Class::RemoteRefs)
    );
    assert_eq!(
        classes(&router, "/d/dev/b/deep/er/x.rs", CREATE),
        one("/d/dev/b", Class::Worktree)
    );
    assert_eq!(
        classes(&router, "/d/dev/b/desktop.ini", CREATE),
        one("/d/dev/b", Class::Ignore)
    );
    // A repo folder's own attributes (our folder icon) don't count.
    assert_eq!(
        classes(&router, "/d/dev/grp/c", ATTRIB),
        vec![(None, Class::Ignore)]
    );
    // `c2` only shares a prefix with `c`.
    assert_eq!(
        classes(&router, "/d/dev/grp/c2/x", MODIFY),
        vec![(None, Class::Ignore)]
    );
    // Longest prefix wins, should a repo ever sit inside another.
    let mut nested = deep_router(3);
    let mut routes: Vec<RepoRoute> = nested.routes().cloned().collect();
    routes.push(route(
        "/d/dev/b/inner",
        "/d/dev/b/inner/.git",
        "/d/dev/b/inner/.git",
    ));
    nested.set_repos(routes);
    assert_eq!(
        classes(&nested, "/d/dev/b/inner/f", MODIFY),
        one("/d/dev/b/inner", Class::Worktree)
    );
    assert_eq!(
        classes(&nested, "/d/dev/b/f", MODIFY),
        one("/d/dev/b", Class::Worktree)
    );
}

#[test]
fn repo_set_at_depth() {
    let router = deep_router(3);
    let repo_set = vec![(None, Class::RepoSet)];
    let ignore = vec![(None, Class::Ignore)];
    // Folders appearing at levels 1 to 3, whatever their name.
    for kind in [CREATE, NEW_DIR, RENAME, RENAME_ANY] {
        for path in [
            "/d/new",
            "/d/dev/new",
            "/d/dev/grp/new",
            "/d/dev/node_modules",
            "/d/dev/.config",
        ] {
            assert_eq!(classes(&router, path, kind), repo_set, "{path} {kind:?}");
        }
    }
    // Folders the walk went into going away; others can't take a repo
    // with them (a repo is routed, see below).
    for kind in [REMOVE, GONE_DIR, RENAME_FROM, RENAME_ANY] {
        for path in ["/d/dev", "/d/dev/grp", "/d/old"] {
            assert_eq!(classes(&router, path, kind), repo_set, "{path} {kind:?}");
        }
    }
    for kind in [REMOVE, GONE_DIR, RENAME_FROM] {
        for path in ["/d/dev/new", "/d/dev/node_modules", "/d/dev/grp/x"] {
            assert_eq!(classes(&router, path, kind), ignore, "{path} {kind:?}");
        }
    }
    for kind in [CREATE, NEW_DIR, REMOVE, RENAME] {
        // Known repos coming and going, and `.git` at levels 0 to 3.
        for path in [
            "/d/a",
            "/d/dev/grp/c",
            "/d/.git",
            "/d/new/.git",
            "/d/dev/new/.git",
            "/d/dev/grp/new/.git",
            "/d/dev/grp/c/.git",
            "/d/dev/node_modules/.git",
        ] {
            assert_eq!(classes(&router, path, kind), repo_set, "{path} {kind:?}");
        }
        // Too deep, inside a skipped folder, or inside a repo.
        for path in [
            "/d/dev/grp/new/x",
            "/d/dev/grp/new/deeper/.git",
            "/d/dev/node_modules/pkg",
            "/d/dev/node_modules/pkg/.git",
            "/d/Target/x",
            "/d/.cache/x",
            "/d/.cache/x/.git",
            "/d/$Recycle.Bin/S-1-5",
            "/d/dev/new/.git/HEAD",
        ] {
            assert_eq!(classes(&router, path, kind), ignore, "{path} {kind:?}");
        }
        assert_eq!(
            classes(&router, "/d/dev/grp/c/sub/.git", kind),
            one("/d/dev/grp/c", Class::Worktree),
            "{kind:?}"
        );
    }
    // Files don't make repos, however they are reported: Windows says
    // Remove(Any) for every removal and Create(Any) when the file is
    // already gone, and renames don't say on any OS.
    for kind in [
        NEW_FILE,
        GONE_FILE,
        MODIFY,
        CREATE,
        REMOVE,
        RENAME,
        RENAME_FROM,
        RENAME_ANY,
    ] {
        assert_eq!(
            classes(&router, "/d/dev/notes.txt", kind),
            ignore,
            "{kind:?}"
        );
        assert_eq!(
            classes(&router, "/d/Downloads/x.crdownload", kind),
            ignore,
            "{kind:?}"
        );
    }
    // A worktree `.git` file is created as a file.
    assert_eq!(classes(&router, "/d/dev/wt/.git", NEW_FILE), repo_set);

    // At depth 1 only the root's own folders count, as before.
    let shallow = deep_router(1);
    assert_eq!(classes(&shallow, "/d/dev", NEW_DIR), repo_set);
    assert_eq!(classes(&shallow, "/d/dev/new", NEW_DIR), ignore);
    assert_eq!(classes(&shallow, "/d/new/.git", NEW_DIR), repo_set);
    assert_eq!(classes(&shallow, "/d/dev/new/.git", NEW_DIR), ignore);
    // The repos deeper down still route.
    assert_eq!(
        classes(&shallow, "/d/dev/grp/c/x", MODIFY),
        one("/d/dev/grp/c", Class::Worktree)
    );
}

#[test]
fn pruned_folders_are_ignored() {
    let mut router = deep_router(3);
    router.set_pruned(&[PathBuf::from("/d/link"), PathBuf::from("/d/dev/Hidden")]);
    let ignore = vec![(None, Class::Ignore)];
    for path in ["/d/link/x", "/d/link/x/.git", "/d/dev/Hidden/r"] {
        assert_eq!(classes(&router, path, NEW_DIR), ignore, "{path}");
    }
    // The folder itself may be replaced by a plain one. Its removal
    // can't take a repo with it: the walk didn't go in.
    assert_eq!(
        classes(&router, "/d/link", NEW_DIR),
        vec![(None, Class::RepoSet)]
    );
    assert_eq!(classes(&router, "/d/link", REMOVE), ignore);
    router.set_pruned(&[]);
    assert_eq!(
        classes(&router, "/d/link/x", NEW_DIR),
        vec![(None, Class::RepoSet)]
    );
}

#[test]
fn capped_walk_ignores_what_it_did_not_list() {
    let mut router = deep_router(3);
    router.set_capped(true);
    let ignore = vec![(None, Class::Ignore)];
    let repo_set = vec![(None, Class::RepoSet)];
    // Repo 501 (unlisted), or a folder past the folder cap.
    for (path, kind) in [
        ("/d/dev/r501/target", NEW_DIR),
        ("/d/dev/r501/x.rs", REMOVE),
        ("/d/dev/new", NEW_DIR),
        ("/d/dev", REMOVE),
        ("/d/dev/new/.git", NEW_DIR),
        ("/d/.git", NEW_DIR),
    ] {
        assert_eq!(classes(&router, path, kind), ignore, "{path}");
    }
    // A listed repo going away may make room for another.
    assert_eq!(classes(&router, "/d/dev/grp/c", REMOVE), repo_set);
    assert_eq!(classes(&router, "/d/dev/grp/c/.git", REMOVE), repo_set);
    assert_eq!(
        classes(&router, "/d/a/x", MODIFY),
        one("/d/a", Class::Worktree)
    );
    router.set_capped(false);
    assert_eq!(classes(&router, "/d/dev/new", NEW_DIR), repo_set);
}

#[test]
fn root_that_is_a_repo() {
    let mut router = Router::new("/r".into(), 3, "/cfg/config.json".into());
    router.set_repos(vec![route("/r", "/r/.git", "/r/.git")]);
    assert_eq!(
        classes(&router, "/r/src/x", NEW_DIR),
        one("/r", Class::Worktree)
    );
    assert_eq!(
        classes(&router, "/r/.git/index", MODIFY),
        one("/r", Class::GitMeta)
    );
    // A nested repo is part of the worktree; the root's own `.git` isn't.
    assert_eq!(
        classes(&router, "/r/sub/.git", NEW_DIR),
        one("/r", Class::Worktree)
    );
    assert_eq!(
        classes(&router, "/r/.git", REMOVE),
        vec![(None, Class::RepoSet)]
    );
    assert_eq!(classes(&router, "/r", REMOVE), vec![]);
}

#[test]
fn our_own_writes_are_ignored() {
    let router = router();
    for kind in [CREATE, MODIFY, ATTRIB, REMOVE, RENAME] {
        assert_eq!(
            classes(&router, "/dev/r/desktop.ini", kind),
            one("/dev/r", Class::Ignore)
        );
        assert_eq!(
            classes(&router, "/dev/r/Desktop.ini", kind),
            one("/dev/r", Class::Ignore)
        );
    }
    // Only the repo folder's own desktop.ini.
    assert_eq!(
        classes(&router, "/dev/r/sub/desktop.ini", CREATE),
        one("/dev/r", Class::Worktree)
    );
}

#[test]
fn repo_icon_changes() {
    let mut router = router();
    let icon = |repo: &str, check: Class| {
        vec![
            (Some(repo.to_string()), Class::RepoIcon),
            (Some(repo.to_string()), check),
        ]
    };
    for kind in [CREATE, MODIFY, REMOVE, RENAME, RENAME_FROM] {
        assert_eq!(
            classes(&router, "/dev/r/.gitstat/icon.svg", kind),
            icon("/dev/r", Class::Worktree),
            "{kind:?}"
        );
        assert_eq!(
            classes(&router, "/dev/r/.gitstat", kind),
            icon("/dev/r", Class::Worktree),
            "{kind:?}"
        );
    }
    // Gitignored, it still counts, without a status check.
    router.set_ignored(Path::new("/dev/r"), vec![".gitstat/".into()]);
    assert_eq!(
        classes(&router, "/dev/r/.gitstat/icon.svg", MODIFY),
        icon("/dev/r", Class::Ignore)
    );
    assert_eq!(
        classes(&router, "/dev/r/.gitstat", CREATE),
        icon("/dev/r", Class::Ignore)
    );
    // Every repo has its own, at any depth.
    let deep = deep_router(3);
    assert_eq!(
        classes(&deep, "/d/dev/grp/c/.gitstat/icon.svg", RENAME),
        icon("/d/dev/grp/c", Class::Worktree)
    );
    // Other files there, deeper ones, and ones outside a repo don't.
    for path in [
        "/dev/r/.gitstat/icon.svg.tmp",
        "/dev/r/.gitstat/other.svg",
        "/dev/r/src/.gitstat/icon.svg",
        "/dev/r/.gitstat/icon.svg/x",
    ] {
        let found = classes(&router, path, MODIFY);
        assert!(
            !found.iter().any(|(_, c)| *c == Class::RepoIcon),
            "{path}: {found:?}"
        );
    }
    assert_eq!(
        classes(&router, "/dev/notes/.gitstat/icon.svg", MODIFY),
        vec![(None, Class::Ignore)]
    );
    #[cfg(not(windows))]
    assert_eq!(
        classes(&self::router(), "/dev/r/.gitstat/Icon.SVG", MODIFY),
        one("/dev/r", Class::Worktree)
    );
    // It never schedules a check of its own.
    let mut d = Debouncer::default();
    d.on_event(Path::new("/dev/r"), Class::RepoIcon, Instant::now());
    assert_eq!(d.next_deadline(room(6)), None);
}

#[test]
fn config_file_inside_a_repo() {
    let router = router();
    assert_eq!(
        classes(&router, "/dev/gitstat/config.json", MODIFY),
        vec![
            (None, Class::Config),
            (Some("/dev/gitstat".into()), Class::Worktree)
        ]
    );
    let outside = Router::new("/dev".into(), 3, "/cfg/config.json".into());
    assert_eq!(
        classes(&outside, "/cfg/config.json", RENAME),
        vec![(None, Class::Config)]
    );
    assert_eq!(classes(&outside, "/cfg/config.json.tmp", CREATE), vec![]);
}

#[test]
fn ignored_prefixes() {
    let mut router = router();
    router.set_ignored(
        Path::new("/dev/r"),
        vec![
            "target/".into(),
            "web/node_modules/".into(),
            "web/server.log".into(),
        ],
    );
    for path in [
        "/dev/r/target",
        "/dev/r/target/debug/x.o",
        "/dev/r/web/node_modules/a/b.js",
        "/dev/r/web/server.log",
    ] {
        assert_eq!(
            classes(&router, path, CREATE),
            one("/dev/r", Class::Ignore),
            "{path}"
        );
    }
    for path in [
        "/dev/r/targets.txt",
        "/dev/r/web/index.js",
        "/dev/r/src/target",
        "/dev/r/server.log",
        "/dev/r/web/server.log.1",
    ] {
        assert_eq!(
            classes(&router, path, CREATE),
            one("/dev/r", Class::Worktree),
            "{path}"
        );
    }
    // Only that repo's prefixes.
    assert_eq!(
        classes(&router, "/dev/gitstat/target/x", CREATE),
        one("/dev/gitstat", Class::Worktree)
    );
    assert_eq!(router.routes().next().map(|r| r.ignored.len()), Some(3));
}

#[cfg(windows)]
#[test]
fn case_and_separators_on_windows() {
    let mut router = Router::new(r"D:\Dev".into(), 3, "d:/dev/gitstat/CONFIG.json".into());
    router.set_repos(vec![
        route(r"D:\Dev\r", "D:/Dev/r/.git", "D:/Dev/r/.git"),
        route(
            r"D:\Dev\gitstat",
            "D:/dev/gitstat/.git",
            "D:/dev/gitstat/.git",
        ),
    ]);
    router.set_ignored(Path::new(r"D:\Dev\r"), vec!["Target/".into()]);
    assert_eq!(
        classes(&router, r"d:\dev\R\.GIT\head", MODIFY),
        one(r"D:\Dev\r", Class::GitMeta)
    );
    assert_eq!(
        classes(&router, r"D:/Dev\r/.git\refs/Remotes/origin/main", MODIFY),
        one(r"D:\Dev\r", Class::RemoteRefs)
    );
    assert_eq!(
        classes(&router, r"D:\DEV\r\target\debug\x.o", CREATE),
        one(r"D:\Dev\r", Class::Ignore)
    );
    assert_eq!(
        classes(&router, r"D:\DEV\r\src\main.rs", MODIFY),
        one(r"D:\Dev\r", Class::Worktree)
    );
    assert_eq!(
        classes(&router, r"D:\Dev\gitstat\config.json", MODIFY),
        vec![
            (None, Class::Config),
            (Some(r"D:\Dev\gitstat".into()), Class::Worktree)
        ]
    );
    assert_eq!(
        classes(&router, r"d:\dev\X\.Git", CREATE),
        vec![(None, Class::RepoSet)]
    );
    assert_eq!(
        classes(&router, r"D:\DEV\r\.GitStat\Icon.SVG", MODIFY),
        vec![
            (Some(r"D:\Dev\r".into()), Class::RepoIcon),
            (Some(r"D:\Dev\r".into()), Class::Worktree)
        ]
    );
    // A whole drive as the root.
    let mut drive = Router::new(r"D:\".into(), 3, r"D:\dev\gitstat\config.json".into());
    drive.is_folder = fake_folder;
    drive.set_repos(vec![route(r"D:\Dev\r", "D:/Dev/r/.git", "D:/Dev/r/.git")]);
    drive.set_pruned(&[PathBuf::from(r"D:\ProgramData")]);
    assert_eq!(
        classes(&drive, r"d:\dev\R\src\x.rs", MODIFY),
        one(r"D:\Dev\r", Class::Worktree)
    );
    assert_eq!(
        classes(&drive, r"D:\Dev\Group\new", CREATE),
        vec![(None, Class::RepoSet)]
    );
    assert_eq!(
        classes(&drive, r"D:\programdata\x\y", CREATE),
        vec![(None, Class::Ignore)]
    );
    assert_eq!(
        classes(&drive, r"D:\$RECYCLE.BIN\S-1\x", CREATE),
        vec![(None, Class::Ignore)]
    );
    assert!(same_path(Path::new(r"D:\Dev\"), Path::new("d:/dev")));
    assert!(is_within(Path::new(r"D:\Dev\x"), Path::new("d:/dev")));
}

#[test]
fn path_helpers() {
    assert!(same_path(Path::new("/dev/"), Path::new("/dev")));
    assert!(is_within(Path::new("/dev/a/b"), Path::new("/dev")));
    assert!(is_within(Path::new("/dev"), Path::new("/dev")));
    assert!(!is_within(Path::new("/devx"), Path::new("/dev")));
}

// Debouncer, with synthetic instants.

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

/// Places for `n` checks of each kind.
fn room(n: usize) -> Room {
    Room { local: n, fetch: n }
}

fn repo() -> PathBuf {
    PathBuf::from("/dev/r")
}

/// Runs one check to completion so the next one is subject to `MIN_GAP`.
fn check(d: &mut Debouncer, at: Instant) -> Vec<(PathBuf, Need)> {
    let due = d.due(at, room(6));
    for (repo, _) in &due {
        d.finished(repo, at);
    }
    due
}

#[test]
fn local_checks_first_then_the_panel_order() {
    let t = Instant::now();
    let mut d = Debouncer::default();
    let (a, b, c) = (
        PathBuf::from("/dev/a"),
        PathBuf::from("/dev/b"),
        PathBuf::from("/dev/c"),
    );
    d.set_order(&[c.clone(), a.clone(), b.clone()]);
    d.request(&a, Need::Fetch, t);
    d.request(&b, Need::Local, t);
    d.request(&c, Need::Fetch, t);
    assert_eq!(
        d.due(t, room(1)),
        vec![(b.clone(), Need::Local), (c.clone(), Need::Fetch)]
    );
    assert_eq!(d.due(t, room(6)), vec![(a, Need::Fetch)]);
}

#[test]
fn trailing_quiet_window() {
    let t = Instant::now();
    let mut d = Debouncer::default();
    d.on_event(&repo(), Class::Worktree, t);
    d.on_event(&repo(), Class::Worktree, t + ms(500));
    assert_eq!(d.next_deadline(room(6)), Some(t + ms(1500)));
    assert!(d.due(t + ms(1499), room(6)).is_empty());
    assert_eq!(d.due(t + ms(1500), room(6)), vec![(repo(), Need::Local)]);
    assert_eq!(d.next_deadline(room(6)), None, "in flight");

    // Git-dir events settle faster.
    let mut d = Debouncer::default();
    d.on_event(&repo(), Class::GitMeta, t);
    assert_eq!(d.next_deadline(room(6)), Some(t + QUIET_META));
    // More of them stretch the window, a worktree event beside them doesn't.
    d.on_event(&repo(), Class::GitMeta, t + ms(100));
    assert_eq!(d.next_deadline(room(6)), Some(t + ms(100) + QUIET_META));
    d.on_event(&repo(), Class::Worktree, t + ms(110));
    assert_eq!(d.next_deadline(room(6)), Some(t + ms(100) + QUIET_META));
    // Ignored classes do nothing.
    let mut d = Debouncer::default();
    for class in [Class::Ignore, Class::RepoSet, Class::Config] {
        d.on_event(&repo(), class, t);
    }
    assert_eq!(d.next_deadline(room(6)), None);
}

#[test]
fn max_wait_under_continuous_events() {
    let t = Instant::now();
    let mut d = Debouncer::default();
    let mut started = None;
    for i in 0..100 {
        let now = t + ms(i * 200);
        d.on_event(&repo(), Class::Worktree, now);
        if !d.due(now, room(6)).is_empty() {
            started = Some(now);
            break;
        }
    }
    assert_eq!(started, Some(t + MAX_WAIT));
}

#[test]
fn min_gap_between_checks() {
    let t = Instant::now();
    let mut d = Debouncer::default();
    d.on_event(&repo(), Class::GitMeta, t);
    assert_eq!(check(&mut d, t + QUIET_META).len(), 1);
    let end = t + QUIET_META;
    d.request(&repo(), Need::Local, end + ms(10));
    assert_eq!(d.next_deadline(room(6)), Some(end + MIN_GAP));
    assert!(d.due(end + MIN_GAP - ms(1), room(6)).is_empty());
    assert_eq!(d.due(end + MIN_GAP, room(6)), vec![(repo(), Need::Local)]);
}

#[test]
fn rerun_while_in_flight() {
    let t = Instant::now();
    let mut d = Debouncer::default();
    d.request(&repo(), Need::Local, t);
    assert_eq!(d.due(t, room(6)), vec![(repo(), Need::Local)]);
    // Never two checks of one repo at once.
    d.on_event(&repo(), Class::Worktree, t + ms(100));
    d.request(&repo(), Need::Local, t + ms(100));
    assert!(d.due(t + ms(5000), room(6)).is_empty());
    assert_eq!(d.next_deadline(room(6)), None);
    let end = t + ms(3000);
    d.finished(&repo(), end);
    assert_eq!(d.next_deadline(room(6)), Some(end + MIN_GAP));
    assert_eq!(d.due(end + MIN_GAP, room(6)), vec![(repo(), Need::Local)]);
    d.finished(&repo(), end + MIN_GAP);
    assert_eq!(d.next_deadline(room(6)), None, "one rerun, not a loop");
}

#[test]
fn running_check_covers_requests() {
    let t = Instant::now();
    let mut d = Debouncer::default();
    d.request(&repo(), Need::Fetch, t);
    assert_eq!(d.due(t, room(6)), vec![(repo(), Need::Fetch)]);
    // A sweep or rescan during a fetch needs nothing more.
    d.request(&repo(), Need::Fetch, t);
    d.request(&repo(), Need::Local, t);
    d.finished(&repo(), t + ms(10));
    assert_eq!(d.next_deadline(room(6)), None);
    // A fetch requested during a local check runs after it.
    d.request(&repo(), Need::Local, t + MIN_GAP * 2);
    assert_eq!(d.due(t + MIN_GAP * 2, room(6)), vec![(repo(), Need::Local)]);
    d.request(&repo(), Need::Fetch, t + MIN_GAP * 2);
    d.finished(&repo(), t + MIN_GAP * 3);
    assert_eq!(d.due(t + MIN_GAP * 4, room(6)), vec![(repo(), Need::Fetch)]);
}

#[test]
fn fetch_absorbs_local() {
    let t = Instant::now();
    let mut d = Debouncer::default();
    d.on_event(&repo(), Class::Worktree, t);
    d.request(&repo(), Need::Fetch, t + ms(100));
    d.on_event(&repo(), Class::GitMeta, t + ms(200));
    let due = d.due(t + QUIET_WORKTREE + ms(200), room(6));
    assert_eq!(due, vec![(repo(), Need::Fetch)]);
    // A request is due immediately.
    let mut d = Debouncer::default();
    d.request(&repo(), Need::Local, t);
    d.request(&repo(), Need::Fetch, t);
    assert_eq!(d.due(t, room(6)), vec![(repo(), Need::Fetch)]);
}

#[test]
fn remote_refs_always_count() {
    let t = Instant::now();
    let end = t + ms(500);
    // A `git push` from a terminal while our fetch runs: the status
    // the fetch reads may predate it, so a Local check follows.
    let mut d = Debouncer::default();
    d.request(&repo(), Need::Fetch, t);
    assert_eq!(d.due(t, room(6)).len(), 1);
    d.on_event(&repo(), Class::RemoteRefs, t + ms(100));
    d.finished(&repo(), end);
    assert_eq!(d.next_deadline(room(6)), Some(end + MIN_GAP));
    assert_eq!(d.due(end + MIN_GAP, room(6)), vec![(repo(), Need::Local)]);
    d.finished(&repo(), end + MIN_GAP);
    assert_eq!(d.next_deadline(room(6)), None, "one rerun, not a loop");
    // Just after a fetch too.
    let mut d = Debouncer::default();
    d.request(&repo(), Need::Fetch, t);
    d.due(t, room(6));
    d.finished(&repo(), end);
    d.on_event(&repo(), Class::RemoteRefs, end + ms(10));
    assert_eq!(d.next_deadline(room(6)), Some(end + MIN_GAP));
    // And during a local check.
    let mut d = Debouncer::default();
    d.request(&repo(), Need::Local, t);
    d.due(t, room(6));
    d.on_event(&repo(), Class::RemoteRefs, t + ms(100));
    d.finished(&repo(), end);
    assert_eq!(
        d.next_deadline(room(6)),
        Some(end + ms(500) * META_GAP_FACTOR)
    );
}

#[test]
fn rescan_reruns_a_running_check() {
    let t = Instant::now();
    let mut d = Debouncer::default();
    d.retain(&[repo()]);
    d.request(&repo(), Need::Local, t);
    assert_eq!(d.due(t, room(6)), vec![(repo(), Need::Local)]);
    // Events lost while the check runs: it may have read status first.
    assert!(d.rescan(t + ms(100)));
    let end = t + ms(500);
    d.finished(&repo(), end);
    assert_eq!(d.due(end + MIN_GAP, room(6)), vec![(repo(), Need::Local)]);
    // `recheck` does the same for one repo, and is plain otherwise.
    d.recheck(&repo(), end + MIN_GAP);
    d.finished(&repo(), end + MIN_GAP * 2);
    assert_eq!(
        d.due(end + MIN_GAP * 4, room(6)),
        vec![(repo(), Need::Local)]
    );
    let mut d = Debouncer::default();
    d.recheck(&repo(), t);
    assert_eq!(d.due(t, room(6)), vec![(repo(), Need::Local)]);
}

#[test]
fn one_fetch_per_common_dir() {
    let t = Instant::now();
    let (r, wt, other) = (
        PathBuf::from("/dev/r"),
        PathBuf::from("/dev/wt"),
        PathBuf::from("/dev/other"),
    );
    let mut d = Debouncer::default();
    d.set_groups(&[
        route("/dev/r", "/dev/r/.git", "/dev/r/.git"),
        route("/dev/wt", "/dev/r/.git/worktrees/wt", "/dev/r/.git"),
        route("/dev/other", "/dev/other/.git", "/dev/other/.git"),
    ]);
    for repo in [&r, &wt, &other] {
        d.request(repo, Need::Fetch, t);
    }
    let first = d.due(t, room(6));
    assert_eq!(first.len(), 2, "{first:?}");
    assert!(first.contains(&(other.clone(), Need::Fetch)));
    let (shared, _) = first.iter().find(|(p, _)| *p != other).unwrap().clone();
    let waiting = if shared == r { wt.clone() } else { r.clone() };
    // Held, not busy-waiting: no deadline until that fetch ends.
    assert_eq!(d.next_deadline(room(6)), None);
    assert!(d.due(t + ms(5000), room(6)).is_empty());
    // A local check in the same common dir isn't held.
    d.on_event(&waiting, Class::Worktree, t);
    assert!(
        d.due(t + ms(5000), room(6)).is_empty(),
        "still a pending fetch"
    );
    let end = t + ms(6000);
    d.finished(&shared, end);
    assert_eq!(d.next_deadline(room(6)), Some(t + QUIET_WORKTREE));
    assert_eq!(d.due(end, room(6)), vec![(waiting, Need::Fetch)]);

    // Without groups (or in different ones) fetches run side by side.
    let mut d = Debouncer::default();
    d.request(&r, Need::Fetch, t);
    d.request(&wt, Need::Fetch, t);
    assert_eq!(d.due(t, room(6)).len(), 2);
}

#[test]
fn root_change_waits_for_old_checks() {
    let t = Instant::now();
    let (a, b) = (PathBuf::from("/dev/a"), PathBuf::from("/dev/b"));
    let mut d = Debouncer::default();
    d.request(&a, Need::Fetch, t);
    d.request(&b, Need::Local, t + ms(1));
    assert_eq!(d.due(t, room(1)), vec![(a.clone(), Need::Fetch)]);
    d.next_root();
    assert_eq!(
        d.next_deadline(room(6)),
        None,
        "b's pending check was the old root's"
    );
    // The new root has `a` again (A -> B -> A): its sweep must not
    // start a second fetch while the old one runs, nor count on it.
    d.retain(std::slice::from_ref(&a));
    d.request(&a, Need::Fetch, t + ms(10));
    assert!(d.due(t + ms(10), room(6)).is_empty());
    let end = t + ms(100);
    d.finished(&a, end);
    assert_eq!(
        d.due(end + MIN_GAP, room(6)),
        vec![(a.clone(), Need::Fetch)]
    );
    // A new-root check is covered as usual.
    d.request(&a, Need::Fetch, end + MIN_GAP);
    d.finished(&a, end + MIN_GAP);
    assert_eq!(d.next_deadline(room(6)), None);

    // An old check of a repo the new root doesn't have just ends.
    let mut d = Debouncer::default();
    d.request(&a, Need::Local, t);
    d.due(t, room(6));
    d.next_root();
    d.retain(&[]);
    d.finished(&a, t + ms(100));
    assert!(d.slots.is_empty());
}

#[test]
fn rescan_is_rate_limited() {
    let t = Instant::now();
    let repos = vec![PathBuf::from("/dev/a"), PathBuf::from("/dev/b")];
    let mut d = Debouncer::default();
    d.retain(&repos);
    assert!(d.rescan(t));
    let due = check(&mut d, t);
    assert_eq!(due.len(), 2);
    assert!(due.iter().all(|(_, need)| *need == Need::Local));
    // A second overflow soon after is deferred, not dropped.
    assert!(!d.rescan(t + ms(1000)));
    assert!(!d.rescan(t + ms(2000)));
    assert_eq!(d.next_deadline(room(6)), Some(t + RESCAN_MIN_GAP));
    assert!(d.due(t + RESCAN_MIN_GAP - ms(1), room(6)).is_empty());
    assert_eq!(d.due(t + RESCAN_MIN_GAP, room(6)).len(), 2);
    assert_eq!(d.next_deadline(room(6)), None);
}

#[test]
fn rescans_back_off_while_overflows_continue() {
    let t = Instant::now();
    let repos = vec![PathBuf::from("/dev/a")];
    let mut d = Debouncer::default();
    d.retain(&repos);
    let mut at = t;
    assert!(d.rescan(at));
    // Each deferred rescan that runs during the churn doubles the gap.
    for gap in [10, 20, 40, 80, 120, 120] {
        assert!(!d.rescan(at + ms(500)));
        at += Duration::from_secs(gap);
        assert_eq!(d.rescan_at, Some(at), "gap {gap}");
        assert!(d.rescan(at));
    }
    // After a quiet spell the gap starts over.
    at += Duration::from_secs(600);
    assert!(d.rescan(at));
    assert!(!d.rescan(at + ms(500)));
    assert_eq!(d.rescan_at, Some(at + RESCAN_MIN_GAP));
}

#[test]
fn free_slots_limit_and_order() {
    let t = Instant::now();
    let mut d = Debouncer::default();
    let a = PathBuf::from("/dev/a");
    let b = PathBuf::from("/dev/b");
    d.request(&b, Need::Local, t);
    d.request(&a, Need::Local, t + ms(1));
    assert!(d.due(t + ms(5), room(0)).is_empty());
    assert_eq!(d.due(t + ms(5), room(1)), vec![(b.clone(), Need::Local)]);
    assert_eq!(d.next_deadline(room(6)), Some(t + ms(1)));
    assert_eq!(d.due(t + ms(5), room(1)), vec![(a, Need::Local)]);
}

#[test]
fn retain_keeps_in_flight_slots() {
    let t = Instant::now();
    let a = PathBuf::from("/dev/a");
    let b = PathBuf::from("/dev/b");
    let mut d = Debouncer::default();
    d.request(&a, Need::Local, t);
    d.request(&b, Need::Local, t);
    assert_eq!(d.due(t, room(1)), vec![(a.clone(), Need::Local)]);
    d.retain(&[]);
    assert_eq!(d.next_deadline(room(6)), None, "b was idle and is gone");
    // `a` is still running: it comes back and must not start twice.
    d.on_event(&a, Class::Worktree, t);
    d.retain(std::slice::from_ref(&a));
    d.request(&a, Need::Local, t);
    assert!(d.due(t + ms(100), room(6)).is_empty());
    d.finished(&a, t + ms(100));
    assert_eq!(d.next_deadline(room(6)), Some(t + ms(100) + MIN_GAP));

    // Removed for good: its slot goes when the check ends.
    let mut d = Debouncer::default();
    d.request(&a, Need::Local, t);
    d.due(t, room(6));
    d.retain(&[]);
    d.finished(&a, t + ms(100));
    assert!(d.slots.is_empty());
}

/// A git-dir event waits for the last check's length a few times over, and
/// not for the files being written beside it.
#[test]
fn a_commit_jumps_the_queue() {
    let t = Instant::now();
    let mut d = Debouncer::default();
    // An agent writing files without a pause, and then a commit.
    for i in 0..5 {
        d.on_event(&repo(), Class::Worktree, t + ms(i * 200));
    }
    d.on_event(&repo(), Class::GitMeta, t + ms(850));
    d.on_event(&repo(), Class::Worktree, t + ms(900));
    let at = t + ms(850) + QUIET_META;
    assert_eq!(d.next_deadline(room(6)), Some(at));
    assert_eq!(d.due(at, room(6)), vec![(repo(), Need::Local)]);
    // The next one, after a quick check, a slow one and a very slow one.
    let mut now = at;
    for (took, gap) in [
        (ms(20), MIN_META_GAP),
        (ms(200), ms(600)),
        (ms(3000), MIN_GAP),
    ] {
        d.on_event(&repo(), Class::GitMeta, now + ms(1));
        d.finished(&repo(), now + took);
        assert_eq!(d.next_deadline(room(6)), Some(now + took + gap));
        now += took + gap;
        assert_eq!(d.due(now, room(6)).len(), 1);
    }
    // One during a check, with files written too: the commit decides.
    d.on_event(&repo(), Class::Worktree, now + ms(1));
    d.on_event(&repo(), Class::GitMeta, now + ms(2));
    d.finished(&repo(), now + ms(20));
    assert_eq!(d.next_deadline(room(6)), Some(now + ms(20) + MIN_META_GAP));
}

/// A rebase never pauses for long: it is still looked at while it runs.
#[test]
fn max_wait_under_continuous_git_events() {
    let t = Instant::now();
    let mut d = Debouncer::default();
    let first = (0..1000).map(|i| t + ms(i * 50)).find(|&now| {
        d.on_event(&repo(), Class::GitMeta, now);
        !d.due(now, room(6)).is_empty()
    });
    assert_eq!(first, Some(t + MAX_WAIT));
}

#[test]
fn fetches_leave_room_for_local_checks() {
    let t = Instant::now();
    let mut d = Debouncer::default();
    let paths: Vec<PathBuf> = (0..8).map(|i| PathBuf::from(format!("/dev/{i}"))).collect();
    for p in &paths[..7] {
        d.request(p, Need::Fetch, t);
    }
    assert_eq!(d.due(t, room(6)).len(), 6);
    let full = Room { local: 4, fetch: 0 };
    assert_eq!(d.next_deadline(full), None, "the seventh fetch waits");
    // A commit in another repo starts though every fetch place is taken...
    d.request(&paths[7], Need::Local, t);
    assert_eq!(d.next_deadline(full), Some(t));
    assert_eq!(d.due(t, full), vec![(paths[7].clone(), Need::Local)]);
    // ...and so does one in the repo whose fetch is waiting for a place.
    d.on_event(&paths[6], Class::GitMeta, t);
    let at = t + QUIET_META;
    assert_eq!(d.next_deadline(full), Some(at));
    assert_eq!(d.due(at, full), vec![(paths[6].clone(), Need::Local)]);
    d.finished(&paths[6], at + ms(20));
    assert_eq!(d.next_deadline(full), None);
    let later = at + ms(20) + MIN_GAP;
    assert_eq!(d.due(later, room(1)), vec![(paths[6].clone(), Need::Fetch)]);
}

/// Only when nothing but shared refs moved may a check skip the files.
#[test]
fn a_shared_ref_alone_leaves_the_files() {
    let t = Instant::now();
    let whole = |ask: &dyn Fn(&mut Debouncer)| {
        let mut d = Debouncer::default();
        ask(&mut d);
        assert_eq!(d.due(t + MAX_WAIT, room(6)).len(), 1);
        d.whole(&repo())
    };
    assert!(!whole(&|d| d.on_ref_event(&repo(), Class::GitMeta, t)));
    assert!(whole(&|d| d.on_event(&repo(), Class::GitMeta, t)));
    assert!(whole(&|d| d.request(&repo(), Need::Local, t)));
    assert!(whole(&|d| {
        d.on_event(&repo(), Class::Worktree, t);
        d.on_ref_event(&repo(), Class::GitMeta, t);
    }));
    // A file saved during a check that skips them: the next one looks.
    let mut d = Debouncer::default();
    d.on_ref_event(&repo(), Class::GitMeta, t);
    let now = t + QUIET_META;
    d.due(now, room(6));
    d.on_event(&repo(), Class::Worktree, now);
    d.on_ref_event(&repo(), Class::GitMeta, now);
    d.finished(&repo(), now);
    assert_eq!(d.due(now + MIN_GAP, room(6)).len(), 1);
    assert!(d.whole(&repo()));
}

#[test]
fn tells_shared_refs_from_a_worktrees_own_files() {
    let r = router();
    let only_refs = |path: &str| r.moves_only_refs(Path::new(path));
    let common = r.routes().next().unwrap().common_dir.clone();
    let common = common.to_str().unwrap();
    for shared in ["packed-refs", "refs/heads/a/b", "refs/tags/v1"] {
        assert!(only_refs(&format!("{common}/{shared}")), "{shared}");
    }
    for own in ["HEAD", "index", "config", "refs/stash", "MERGE_HEAD"] {
        assert!(!only_refs(&format!("{common}/{own}")), "{own}");
    }
}
