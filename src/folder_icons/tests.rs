use super::*;
use FolderIconMode::{RepoSvg, Status};
use std::cell::RefCell;
use std::collections::HashMap;

#[derive(Default)]
struct Fake {
    ineligible: HashSet<PathBuf>,
    tracked: HashSet<PathBuf>,
    foreign: HashSet<PathBuf>,
    missing: HashSet<PathBuf>,
    no_ini: HashSet<PathBuf>,
    git_fails: HashSet<PathBuf>,
    svgs: HashMap<PathBuf, String>,
    calls: RefCell<Vec<&'static str>>,
}

impl Probe for Fake {
    fn eligible(&self, p: &Path) -> bool {
        self.calls.borrow_mut().push("eligible");
        !self.ineligible.contains(p)
    }
    fn ini_tracked(&self, p: &Path) -> Option<bool> {
        self.calls.borrow_mut().push("tracked");
        (!self.git_fails.contains(p)).then(|| self.tracked.contains(p))
    }
    fn foreign_ini(&self, p: &Path) -> bool {
        self.calls.borrow_mut().push("foreign");
        self.foreign.contains(p)
    }
    fn exists(&self, p: &Path) -> bool {
        !self.missing.contains(p)
    }
    fn ini_present(&self, p: &Path) -> bool {
        !self.no_ini.contains(p)
    }
    fn repo_svg(&self, p: &Path) -> Option<String> {
        self.svgs.get(p).cloned()
    }
}

fn repo(name: &str) -> RepoStatus {
    RepoStatus {
        name: name.into(),
        path: PathBuf::from(format!("D:/dev/{name}")),
        has_upstream: true,
        ..Default::default()
    }
}

fn ledger_of(statuses: &[RepoStatus]) -> Ledger {
    let mut ledger = Ledger::default();
    for s in statuses {
        ledger.entries.insert(
            key(&s.path),
            Entry {
                path: s.path.clone(),
                state: FolderState::of(s),
                tip: tip(s),
                created_ini: true,
                had_readonly: false,
                icon_version: ICON_VERSION,
                mode: Status,
                svg: None,
                svg_error: None,
                repo_icon: None,
            },
        );
    }
    ledger
}

fn apply(s: &RepoStatus) -> Op {
    apply_in(s, Status, None)
}

fn apply_in(s: &RepoStatus, mode: FolderIconMode, svg: Option<&str>) -> Op {
    Op::Apply {
        path: s.path.clone(),
        state: FolderState::of(s),
        tip: tip(s),
        mode,
        svg: svg.map(str::to_string),
    }
}

/// The ledger after applying `op`, as the engine records it.
fn record(ledger: &mut Ledger, op: &Op, svg_error: Option<&str>) {
    let Op::Apply {
        path,
        state,
        tip,
        mode,
        svg,
    } = op
    else {
        panic!("not an apply: {op:?}");
    };
    let repo_icon = (svg.is_some() && svg_error.is_none()).then(|| format!("repo-{state:?}"));
    ledger.entries.insert(
        key(path),
        Entry {
            path: path.clone(),
            state: *state,
            tip: tip.clone(),
            created_ini: true,
            had_readonly: false,
            icon_version: ICON_VERSION,
            mode: *mode,
            svg: svg.clone(),
            svg_error: svg_error.map(str::to_string),
            repo_icon,
        },
    );
}

#[test]
fn repo_svg_changes_apply_once() {
    let (a, b) = (repo("a"), repo("b"));
    let mut fake = Fake {
        svgs: HashMap::from([(a.path.clone(), "h1".to_string())]),
        ..Default::default()
    };
    let both = [a.clone(), b.clone()];
    // Switching modes re-applies every folder, with or without an icon.svg.
    let mut ledger = ledger_of(&both);
    let ops = plan(&ledger, &both, true, RepoSvg, &fake);
    assert_eq!(
        ops,
        vec![
            apply_in(&a, RepoSvg, Some("h1")),
            apply_in(&b, RepoSvg, None)
        ]
    );
    for op in &ops {
        record(&mut ledger, op, None);
    }
    assert_eq!(plan(&ledger, &both, true, RepoSvg, &fake), vec![]);

    // A new picture, once.
    fake.svgs.insert(a.path.clone(), "h2".into());
    let ops = plan(&ledger, &both, true, RepoSvg, &fake);
    assert_eq!(ops, vec![apply_in(&a, RepoSvg, Some("h2"))]);
    record(&mut ledger, &ops[0], None);
    assert_eq!(plan(&ledger, &both, true, RepoSvg, &fake), vec![]);

    // One that can't be drawn: applied once, then noted every time.
    fake.svgs.insert(a.path.clone(), "bad".into());
    let ops = plan(&ledger, &both, true, RepoSvg, &fake);
    assert_eq!(ops, vec![apply_in(&a, RepoSvg, Some("bad"))]);
    record(&mut ledger, &ops[0], Some("icon.svg isn't usable SVG"));
    for _ in 0..2 {
        assert_eq!(
            plan(&ledger, &both, true, RepoSvg, &fake),
            vec![Op::Note(a.path.clone(), "icon.svg isn't usable SVG".into())]
        );
    }

    // An icon.svg added or removed counts too; the state as well.
    fake.svgs.insert(b.path.clone(), "h3".into());
    fake.svgs.remove(&a.path);
    let mut dirty_b = b.clone();
    dirty_b.dirty = true;
    let changed = [a.clone(), dirty_b.clone()];
    let ops = plan(&ledger, &changed, true, RepoSvg, &fake);
    assert_eq!(
        ops,
        vec![
            apply_in(&a, RepoSvg, None),
            apply_in(&dirty_b, RepoSvg, Some("h3"))
        ]
    );
    for op in &ops {
        record(&mut ledger, op, None);
    }
    assert_eq!(plan(&ledger, &changed, true, RepoSvg, &fake), vec![]);

    // And back to the status folders: all again, the icon.svg unread.
    let ops = plan(&ledger, &changed, true, Status, &fake);
    assert_eq!(ops, vec![apply(&a), apply(&dirty_b)]);
    for op in &ops {
        record(&mut ledger, op, None);
    }
    assert_eq!(plan(&ledger, &changed, true, Status, &fake), vec![]);
    // Off reverts whatever the mode.
    assert_eq!(
        plan(&ledger, &changed, false, RepoSvg, &fake),
        vec![Op::Revert(a.path.clone()), Op::Revert(b.path.clone())]
    );
}

/// Counts icon.svg reads.
struct Reads<'a>(&'a Fake, RefCell<usize>);

impl Probe for Reads<'_> {
    fn eligible(&self, p: &Path) -> bool {
        self.0.eligible(p)
    }
    fn ini_tracked(&self, p: &Path) -> Option<bool> {
        self.0.ini_tracked(p)
    }
    fn foreign_ini(&self, p: &Path) -> bool {
        self.0.foreign_ini(p)
    }
    fn exists(&self, p: &Path) -> bool {
        self.0.exists(p)
    }
    fn ini_present(&self, p: &Path) -> bool {
        self.0.ini_present(p)
    }
    fn repo_svg(&self, p: &Path) -> Option<String> {
        *self.1.borrow_mut() += 1;
        self.0.repo_svg(p)
    }
}

#[test]
fn icon_svgs_are_read_only_when_needed() {
    let (a, b, c) = (repo("a"), repo("b"), repo("c"));
    let fake = Fake {
        ineligible: HashSet::from([b.path.clone()]),
        foreign: HashSet::from([c.path.clone()]),
        svgs: HashMap::from([(a.path.clone(), "h".to_string())]),
        ..Default::default()
    };
    let all = [a.clone(), b.clone(), c.clone()];
    let reads = Reads(&fake, RefCell::new(0));
    // Skipped folders aren't read; the one applied is, once.
    let ops = plan(&Ledger::default(), &all, true, RepoSvg, &reads);
    assert_eq!(ops[0], apply_in(&a, RepoSvg, Some("h")));
    assert_eq!(*reads.1.borrow(), 1);
    // Up to date: one read each to tell. Status mode: none.
    let mut ledger = Ledger::default();
    record(&mut ledger, &ops[0], None);
    *reads.1.borrow_mut() = 0;
    assert_eq!(
        plan(&ledger, std::slice::from_ref(&a), true, RepoSvg, &reads),
        vec![]
    );
    assert_eq!(*reads.1.borrow(), 1);
    *reads.1.borrow_mut() = 0;
    plan(&ledger, &all, true, Status, &reads);
    assert_eq!(*reads.1.borrow(), 0);
}

#[test]
fn old_ledgers_mean_status_mode() {
    let old = r#"{ "entries": { "x": { "path": "x", "state": "synced", "tip": "t",
            "created_ini": true, "had_readonly": false, "icon_version": 2 } } }"#;
    let old: Ledger = serde_json::from_str(old).unwrap();
    let e = &old.entries["x"];
    assert_eq!(
        (e.mode, &e.svg, &e.svg_error, &e.repo_icon),
        (Status, &None, &None, &None)
    );
    assert!(old.kept.is_empty());
    // Status-mode entries are written as before.
    let text = serde_json::to_string(&ledger_of(&[repo("a")])).unwrap();
    assert!(
        !text.contains("svg") && !text.contains("repo_icon") && !text.contains("kept"),
        "{text}"
    );
}

#[test]
fn a_new_render_version_redraws_once() {
    let a = repo("a");
    let svg = b"<svg/>";
    let fake = Fake {
        svgs: HashMap::from([(a.path.clone(), repo_icon::fingerprint_of(svg))]),
        ..Default::default()
    };
    // Drawn by the version before.
    let old = repo_icon::fingerprint_at(repo_icon::RENDER_VERSION.wrapping_sub(1), svg);
    let mut ledger = Ledger::default();
    record(&mut ledger, &apply_in(&a, RepoSvg, Some(&old)), None);
    let ops = plan(&ledger, std::slice::from_ref(&a), true, RepoSvg, &fake);
    let now = repo_icon::fingerprint_of(svg);
    assert_eq!(ops, vec![apply_in(&a, RepoSvg, Some(&now))]);
    record(&mut ledger, &ops[0], None);
    assert_eq!(
        plan(&ledger, std::slice::from_ref(&a), true, RepoSvg, &fake),
        vec![]
    );
}

fn file_error(message: &str) -> repo_icon::Error {
    repo_icon::Error {
        message: message.into(),
        transient: false,
    }
}

fn transient(message: &str) -> repo_icon::Error {
    repo_icon::Error {
        message: message.into(),
        transient: true,
    }
}

#[test]
fn only_the_files_own_faults_are_remembered() {
    let bytes = b"<svg/>".to_vec();
    let seen = repo_icon::fingerprint_of(&bytes);
    let planned = || "planned".to_string();
    let loaded = || Ok(Some(bytes.clone()));
    let unreachable = |_: &[u8]| -> Result<String, repo_icon::Error> { panic!("drawn") };
    // Drawn.
    assert_eq!(
        draw_repo_svg(planned(), loaded, |_| Ok("repo-1.ico".into())),
        SvgOutcome {
            svg: Some(seen.clone()),
            repo_icon: Some("repo-1.ico".into()),
            ..Default::default()
        }
    );
    // The file's fault: remembered with what was drawn, not what plan
    // saw, so it waits for the file to change.
    assert_eq!(
        draw_repo_svg(planned(), loaded, |_| Err(file_error("bad"))),
        SvgOutcome {
            svg: Some(seen),
            svg_error: Some("bad".into()),
            repo_icon: None,
            note: Some("bad".into()),
        }
    );
    assert_eq!(
        draw_repo_svg(planned(), || Err(file_error("a link")), unreachable),
        SvgOutcome {
            svg: Some(planned()),
            svg_error: Some("a link".into()),
            repo_icon: None,
            note: Some("a link".into()),
        }
    );
    // Anything else: noted this time, and no fingerprint, so the next
    // sync tries again.
    let retry = |why: &str| SvgOutcome {
        note: Some(why.into()),
        ..Default::default()
    };
    assert_eq!(
        draw_repo_svg(planned(), loaded, |_| Err(transient("too long"))),
        retry("too long")
    );
    assert_eq!(
        draw_repo_svg(planned(), || Err(transient("locked")), unreachable),
        retry("locked")
    );
    // Gone since: nothing to note.
    assert_eq!(
        draw_repo_svg(planned(), || Ok(None), unreachable),
        SvgOutcome::default()
    );

    // As plan sees them: a remembered fault is only noted, a transient
    // one is tried again, every time until it works.
    let a = repo("a");
    let fake = Fake {
        svgs: HashMap::from([(a.path.clone(), "h".to_string())]),
        ..Default::default()
    };
    let mut ledger = Ledger::default();
    let op = apply_in(&a, RepoSvg, Some("h"));
    record(&mut ledger, &op, Some("bad"));
    assert_eq!(
        plan(&ledger, std::slice::from_ref(&a), true, RepoSvg, &fake),
        vec![Op::Note(a.path.clone(), "bad".into())]
    );
    let retried = apply_in(&a, RepoSvg, None);
    record(&mut ledger, &retried, None);
    for _ in 0..2 {
        assert_eq!(
            plan(&ledger, std::slice::from_ref(&a), true, RepoSvg, &fake),
            vec![op.clone()]
        );
    }
}

#[test]
fn a_folder_let_go_of_keeps_its_repo_icon() {
    let (a, b) = (repo("a"), repo("b"));
    let mut ledger = ledger_of(&[a.clone(), b.clone()]);
    ledger.entries.get_mut(&key(&a.path)).unwrap().repo_icon = Some("repo-1-green-2.ico".into());
    let names = || ["repo-1-green-2.ico".to_string()];
    assert!(stale_repo_icons(&ledger, names()).is_empty());
    // Forgotten (desktop.ini tracked now): still used.
    ledger.forget(&a.path);
    ledger.forget(&b.path);
    assert!(ledger.entries.is_empty());
    let kept = Kept {
        path: a.path.clone(),
        repo_icon: "repo-1-green-2.ico".into(),
    };
    assert_eq!(ledger.kept, std::slice::from_ref(&kept));
    assert!(stale_repo_icons(&ledger, names()).is_empty());
    // Applied and forgotten again: kept once.
    let mut again = ledger_of(std::slice::from_ref(&a));
    again.entries.get_mut(&key(&a.path)).unwrap().repo_icon = Some("repo-1-green-2.ico".into());
    ledger.entries.append(&mut again.entries);
    ledger.forget(&a.path);
    assert_eq!(ledger.kept, std::slice::from_ref(&kept));
    // Saved and loaded with the ledger.
    let text = serde_json::to_string(&ledger).unwrap();
    assert_eq!(serde_json::from_str::<Ledger>(&text).unwrap(), ledger);
    // Until its folder shows another icon.
    assert!(!ledger.prune_kept(|_, _| true));
    assert_eq!(ledger.kept, [kept]);
    assert!(ledger.prune_kept(|path, name| path != a.path || name != "repo-1-green-2.ico"));
    assert!(ledger.kept.is_empty());
    assert_eq!(stale_repo_icons(&ledger, names()), names());
}

#[test]
fn desktop_ini_pointing_at_an_icon() {
    let ini = "[.ShellClassInfo]\r\nIconResource=C:\\Users\\me\\AppData\\Local\\gitstat\\icons\\Repo-1-GREEN-2.ico,0\r\n";
    assert!(ini_points_at(ini, "repo-1-green-2.ico"));
    assert!(!ini_points_at(ini, "repo-1-amber-2.ico"));
    assert!(ini_points_at(
        "[.ShellClassInfo]\nIconFile=D:/x/repo-1-green-2.ico\n",
        "repo-1-green-2.ico"
    ));
    assert!(!ini_points_at(
        "[.ShellClassInfo]\nInfoTip=repo-1-green-2.ico\n",
        "repo-1-green-2.ico"
    ));
}

#[test]
fn unused_repo_icons_are_stale() {
    let (a, b) = (repo("a"), repo("b"));
    let mut ledger = ledger_of(&[a.clone(), b.clone()]);
    ledger.entries.get_mut(&key(&a.path)).unwrap().repo_icon = Some("repo-1-green-2.ico".into());
    let names = [
        "repo-1-green-2.ico",
        "repo-1-amber-2.ico",
        "repo-3-red-4.ico",
        "repo-1-green-2.ico.tmp",
        "synced-v2.ico",
        "dirty-v2.ico.tmp",
        "notes.txt",
    ]
    .map(String::from);
    assert_eq!(
        stale_repo_icons(&ledger, names),
        [
            "repo-1-amber-2.ico",
            "repo-3-red-4.ico",
            "repo-1-green-2.ico.tmp"
        ]
    );
}

#[test]
fn applies_only_on_change() {
    let (a, mut b) = (repo("a"), repo("b"));
    let fake = Fake::default();
    assert_eq!(
        plan(
            &Ledger::default(),
            &[a.clone(), b.clone()],
            true,
            Status,
            &fake
        ),
        vec![apply(&a), apply(&b)]
    );

    let ledger = ledger_of(&[a.clone(), b.clone()]);
    fake.calls.borrow_mut().clear();
    assert_eq!(
        plan(&ledger, &[a.clone(), b.clone()], true, Status, &fake),
        vec![]
    );
    assert!(fake.calls.borrow().is_empty(), "up to date: no probing");

    b.ahead = 2;
    assert_eq!(
        plan(&ledger, &[a.clone(), b.clone()], true, Status, &fake),
        vec![apply(&b)]
    );
    // The tip alone changing counts too.
    let mut b3 = b.clone();
    b3.ahead = 3;
    let ledger = ledger_of(&[a.clone(), b.clone()]);
    assert_eq!(
        plan(&ledger, &[a, b3.clone()], true, Status, &fake),
        vec![apply(&b3)]
    );
}

#[test]
fn new_icon_version_is_reapplied_once() {
    let (a, b) = (repo("a"), repo("b"));
    let mut ledger = ledger_of(&[a.clone(), b.clone()]);
    ledger.entries.get_mut(&key(&a.path)).unwrap().icon_version = ICON_VERSION - 1;
    let fake = Fake::default();
    assert_eq!(
        plan(&ledger, &[a.clone(), b.clone()], true, Status, &fake),
        vec![apply(&a)]
    );
    // A ledger written before the field existed reads as version 0.
    let old = r#"{ "entries": { "x": { "path": "x", "state": "synced", "tip": "t",
            "created_ini": true, "had_readonly": false } } }"#;
    let old: Ledger = serde_json::from_str(old).unwrap();
    assert_eq!(old.entries["x"].icon_version, 0);
}

#[test]
fn missing_ini_is_reapplied() {
    let a = repo("a");
    let ledger = ledger_of(std::slice::from_ref(&a));
    let fake = Fake {
        no_ini: HashSet::from([a.path.clone()]),
        ..Default::default()
    };
    assert_eq!(
        plan(&ledger, std::slice::from_ref(&a), true, Status, &fake),
        vec![apply(&a)]
    );
}

#[test]
fn drive_root_is_never_given_an_icon() {
    let root = RepoStatus {
        path: PathBuf::from(if cfg!(windows) { "D:\\" } else { "/" }),
        ..repo("root")
    };
    let fake = Fake::default();
    assert_eq!(
        plan(
            &Ledger::default(),
            std::slice::from_ref(&root),
            true,
            Status,
            &fake
        ),
        vec![Op::Skip(root.path.clone(), SKIP_INELIGIBLE)]
    );
}

#[test]
fn skip_reasons() {
    let (a, b, c) = (repo("a"), repo("b"), repo("c"));
    let fake = Fake {
        ineligible: HashSet::from([a.path.clone()]),
        tracked: HashSet::from([b.path.clone()]),
        foreign: HashSet::from([c.path.clone()]),
        ..Default::default()
    };
    let all = [a.clone(), b.clone(), c.clone()];
    assert_eq!(
        plan(&Ledger::default(), &all, true, Status, &fake),
        vec![
            Op::Skip(a.path.clone(), SKIP_INELIGIBLE),
            Op::Skip(b.path.clone(), SKIP_TRACKED),
            Op::Skip(c.path.clone(), SKIP_FOREIGN),
        ]
    );
    // The git probe only runs when the cheap ones pass.
    assert_eq!(
        *fake.calls.borrow(),
        [
            "eligible", "eligible", "foreign", "tracked", "eligible", "foreign"
        ]
    );

    // Folders we had applied: undo where the file is untracked (for a
    // foreign icon, revert removes only our InfoTip), else let go.
    let d = repo("d");
    let mut fake = fake;
    fake.foreign.insert(d.path.clone());
    fake.tracked.insert(d.path.clone());
    let all = [a.clone(), b.clone(), c.clone(), d.clone()];
    let mut changed = all.clone();
    for s in &mut changed {
        s.dirty = true;
    }
    assert_eq!(
        plan(&ledger_of(&all), &changed, true, Status, &fake),
        vec![
            Op::Revert(a.path.clone()),
            Op::Skip(a.path.clone(), SKIP_INELIGIBLE),
            Op::Forget(b.path.clone()),
            Op::Skip(b.path.clone(), SKIP_TRACKED),
            Op::Revert(c.path.clone()),
            Op::Skip(c.path.clone(), SKIP_FOREIGN),
            Op::Forget(d.path.clone()),
            Op::Skip(d.path.clone(), SKIP_FOREIGN),
        ]
    );
}

#[test]
fn stale_entries_are_undone_first() {
    // The same folder under a new spelling: the old entry's revert must
    // run before the new key's apply, or it deletes what apply wrote.
    let old = repo("a");
    let mut new = old.clone();
    new.path = PathBuf::from("S:/a");
    let ledger = ledger_of(std::slice::from_ref(&old));
    assert_eq!(
        plan(
            &ledger,
            std::slice::from_ref(&new),
            true,
            Status,
            &Fake::default()
        ),
        vec![Op::Revert(old.path.clone()), apply(&new)]
    );
}

#[test]
fn fetch_errors_do_not_flap() {
    let a = repo("a");
    let ledger = ledger_of(std::slice::from_ref(&a));
    let mut offline = a.clone();
    offline.error = Some("could not resolve host".into());
    offline.fetch_failed = true;
    assert_eq!(
        plan(&ledger, &[offline.clone()], true, Status, &Fake::default()),
        vec![]
    );

    // A local change still shows while offline.
    offline.dirty = true;
    let mut local = a.clone();
    local.dirty = true;
    assert_eq!(
        plan(&ledger, &[offline], true, Status, &Fake::default()),
        vec![apply(&local)]
    );

    // A real error does change the icon.
    let mut broken = a.clone();
    broken.error = Some("not a git repository".into());
    let ops = plan(&ledger, &[broken], true, Status, &Fake::default());
    assert!(matches!(
        &ops[..],
        [Op::Apply {
            state: FolderState::Error,
            ..
        }]
    ));
}

#[test]
fn a_failed_git_call_forgets_nothing() {
    let a = repo("a");
    let ledger = ledger_of(std::slice::from_ref(&a));
    let fake = Fake {
        git_fails: HashSet::from([a.path.clone()]),
        ..Default::default()
    };
    let mut changed = a.clone();
    changed.dirty = true;
    // Its icon can still be undone, or brought up to date, later.
    assert_eq!(
        plan(&ledger, &[changed], true, Status, &fake),
        vec![Op::Skip(a.path.clone(), SKIP_UNKNOWN)]
    );
}

#[test]
fn removed_repos_revert_or_forget() {
    let (a, b, c) = (repo("a"), repo("b"), repo("c"));
    let ledger = ledger_of(&[a.clone(), b.clone(), c.clone()]);
    let fake = Fake {
        missing: HashSet::from([c.path.clone()]),
        ..Default::default()
    };
    assert_eq!(
        plan(&ledger, std::slice::from_ref(&a), true, Status, &fake),
        vec![Op::Revert(b.path.clone()), Op::Forget(c.path.clone())]
    );
}

#[test]
fn disabled_reverts_everything() {
    let (a, b) = (repo("a"), repo("b"));
    let ledger = ledger_of(&[a.clone(), b.clone()]);
    let fake = Fake {
        missing: HashSet::from([b.path.clone()]),
        ..Default::default()
    };
    assert_eq!(
        plan(&ledger, &[a.clone(), b.clone()], false, Status, &fake),
        vec![Op::Revert(a.path.clone()), Op::Forget(b.path.clone())]
    );
    assert_eq!(
        plan(&Ledger::default(), &[a, b], false, Status, &fake),
        vec![]
    );
}

#[test]
fn tips_are_stable() {
    let mut s = repo("a");
    assert_eq!(tip(&s), "gitstat: in sync");
    s.ahead = 2;
    s.dirty = true;
    assert_eq!(tip(&s), "gitstat: ⬆2, uncommitted changes");
    s.has_upstream = false;
    s.ahead = 0;
    assert_eq!(tip(&s), "gitstat: no upstream, uncommitted changes");
    s.error = Some("fatal: bad\nsecond line".into());
    assert_eq!(tip(&s), "gitstat: error: fatal: bad");
    // Nothing time-dependent: the same status gives the same tip.
    assert_eq!(tip(&s), tip(&s.clone()));
    assert!(!tip(&s).chars().any(|c| c.is_ascii_digit()));
}

#[test]
fn icon_files_are_versioned_per_state() {
    let dir = Path::new("/data");
    assert_eq!(
        icon_file(dir, FolderState::NoUpstream),
        Path::new("/data/icons").join(format!("no-upstream-v{ICON_VERSION}.ico"))
    );
    let names: HashSet<_> = FolderState::ALL
        .iter()
        .map(|&s| icon_file(dir, s))
        .collect();
    assert_eq!(names.len(), FolderState::ALL.len());
}

#[test]
fn ledger_round_trips_and_survives_corruption() {
    let dir = std::env::temp_dir().join(format!("gitstat-ledger-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let file = dir.join(LEDGER_FILE);
    assert_eq!(Ledger::load(&file), Ok(Ledger::default()));

    let ledger = ledger_of(&[repo("a"), repo("B")]);
    ledger.save(&file).unwrap();
    assert_eq!(Ledger::load(&file), Ok(ledger));
    assert!(
        Ledger::load(&file)
            .unwrap()
            .get(Path::new("D:/DEV/b"))
            .is_some()
    );
    assert!(!file.with_extension("json.tmp").exists());

    std::fs::write(&file, "{ not json").unwrap();
    assert_eq!(Ledger::load(&file), Ok(Ledger::default()));
    assert!(
        file.with_extension("json.bad").exists(),
        "kept for inspection"
    );
    std::fs::write(&file, b"\xff\xfe{}").unwrap();
    assert_eq!(Ledger::load(&file), Ok(Ledger::default()), "not UTF-8");

    // Exists but can't be read: an error, not an empty ledger that the
    // next save would write over it.
    let _ = std::fs::remove_file(&file);
    std::fs::create_dir_all(&file).unwrap();
    assert!(Ledger::load(&file).is_err());
    assert!(file.is_dir());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn reads_ini_in_both_encodings() {
    let text = "[.ShellClassInfo]\r\nIconResource=C:\\x\\a.ico,0\r\nInfoTip=gitstat: ⬆1\r\n";
    let utf16: Vec<u8> = "\u{FEFF}"
        .chars()
        .chain(text.chars())
        .collect::<String>()
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    for bytes in [text.as_bytes().to_vec(), utf16] {
        let decoded = decode_ini(&bytes);
        assert_eq!(
            ini_value(&decoded, ".shellclassinfo", "iconresource").as_deref(),
            Some("C:\\x\\a.ico,0")
        );
        assert_eq!(
            ini_value(&decoded, SECTION, "InfoTip").as_deref(),
            Some("gitstat: ⬆1")
        );
    }
    let other = "[ViewState]\nIconResource=nope\n[.ShellClassInfo]\nIconFile=old.ico\n";
    assert_eq!(ini_icon(other).as_deref(), Some("old.ico"));
    assert!(!ini_has_keys("[.ShellClassInfo]\r\n\r\n; note\r\n"));
    assert!(ini_has_keys("[.ShellClassInfo]\r\nConfirmFileOp=0\r\n"));
}

#[test]
fn recognises_our_icons() {
    let icons = Path::new(r"C:\Users\me\AppData\Local\gitstat\icons");
    let env =
        |name: &str| (name == "LOCALAPPDATA").then(|| r"C:\Users\me\AppData\Local".to_string());
    let ours = |v: &str| is_ours(v, icons, &env);
    assert!(ours(
        r"C:\Users\me\AppData\Local\gitstat\icons\dirty-v1.ico,0"
    ));
    assert!(ours(
        r#""c:/users/ME/appdata/local/gitstat/icons/dirty-v1.ico",-3"#
    ));
    assert!(ours(r"%LOCALAPPDATA%\gitstat\icons\synced-v1.ico,0"));
    assert!(!ours(r"C:\Users\me\AppData\Local\gitstat\icons2\x.ico,0"));
    assert!(!ours(r"%SystemRoot%\system32\SHELL32.dll,4"));
    assert!(!ours(""));

    let mine =
        "[.ShellClassInfo]\nIconResource=C:\\Users\\me\\AppData\\Local\\gitstat\\icons\\a.ico,0\n";
    assert!(!foreign(mine, icons, &env));
    assert!(foreign(
        "[.ShellClassInfo]\nIconResource=D:\\art\\x.ico,0\n",
        icons,
        &env
    ));
    assert!(foreign(
        "[.ShellClassInfo]\nLocalizedResourceName=Stuff\n",
        icons,
        &env
    ));
}

#[test]
fn eligibility_helpers() {
    assert_eq!(drive_root(r"D:\dev\a").as_deref(), Some(r"D:\"));
    assert_eq!(drive_root("d:/dev/a").as_deref(), Some(r"d:\"));
    assert_eq!(drive_root(r"\\?\C:\dev").as_deref(), Some(r"C:\"));
    assert_eq!(drive_root(r"\\server\share\a"), None);
    assert_eq!(drive_root(r"\\?\UNC\server\share"), None);
    assert_eq!(drive_root("/home/me"), None);

    let od = r"C:\Users\me\OneDrive";
    assert!(under(r"c:\users\me\onedrive\dev\a", od));
    assert!(under("C:/Users/me/OneDrive", od));
    assert!(!under(r"C:\Users\me\OneDrive - Work\a", od));
    assert!(!under(r"C:\dev", ""));
}

#[test]
fn throttle_bursts_then_waits() {
    let start = Instant::now();
    let mut t = Throttle::default();
    for _ in 0..Throttle::BURST {
        assert_eq!(t.admit(start), Ok(()));
    }
    let later = start + Duration::from_millis(30);
    assert_eq!(t.admit(later), Err(Duration::from_millis(70)));
    assert_eq!(t.admit(start + Throttle::WINDOW), Ok(()));
}

#[test]
fn expands_known_variables_only() {
    let env = |n: &str| (n == "A").then(|| "x".to_string());
    assert_eq!(expand_env("%A%\\b", &env), "x\\b");
    assert_eq!(expand_env("%B%\\%A%", &env), "%B%\\x");
    assert_eq!(expand_env("50%", &env), "50%");
}
