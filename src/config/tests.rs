use super::*;

#[test]
fn ignore_patterns() {
    assert!(glob_match(
        "dev\\gitstat\\build\\src",
        "dev/gitstat/build/src"
    ));
    assert!(glob_match("DEV/*/build/src", "dev\\gitstat\\build\\src"));
    assert!(glob_match("*/build/src", "dev\\x\\build\\src"));
    assert!(glob_match("oleroma/*", "oleroma/gitstat"));
    assert!(glob_match("a?c", "abc"));
    assert!(!glob_match("dev/gitstat", "dev/gitstat/build/src"));
    assert!(!glob_match("", "x"));
    assert!(!glob_match("*/src", "dev/srcs"));
    let c = Config {
        ignore: vec!["*\\build\\src".into()],
        ..Config::default()
    };
    assert!(c.is_ignored("dev\\gitstat\\build\\src"));
    assert!(!c.is_ignored("dev\\gitstat"));
}

#[test]
fn expands_home_and_variables() {
    // SAFETY: tests in this module don't read these variables concurrently.
    unsafe {
        std::env::set_var("HOME", "/home/me");
        std::env::remove_var("USERPROFILE");
        std::env::set_var("GITSTAT_TEST", "x");
    }
    assert_eq!(expand("~/dev"), "/home/me/dev");
    assert_eq!(expand("D:/dev"), "D:/dev");
    assert_eq!(expand("%GITSTAT_TEST%/a"), "x/a");
    assert_eq!(expand("$GITSTAT_TEST/a"), "x/a");
    assert_eq!(expand("%NOPE_NOT_SET%/a"), "%NOPE_NOT_SET%/a");
    assert_eq!(expand("100%"), "100%");
}

#[test]
fn new_config_watches_the_folder_above_gitstat() {
    let dir = std::env::temp_dir().join(format!("gitstat-cfg-{}", std::process::id()));
    let app = dir.join("gitstat");
    std::fs::create_dir_all(&app).unwrap();
    let file = app.join(FILE_NAME);
    let _ = std::fs::remove_file(&file);
    let config = Config::load_or_create(&file).unwrap();
    assert_eq!(config.path, dir.to_string_lossy().replace('\\', "/"));
    assert!(file.exists());
    let again = Config::load_or_create(&file).unwrap();
    assert_eq!(again.path, config.path);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A fresh, empty temp folder per test, so parallel tests never share files.
fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("gitstat-cfg-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn old_two_key_file_loads_with_defaults() {
    let dir = temp_dir("old");
    let file = dir.join(FILE_NAME);
    std::fs::write(&file, r#"{ "path": "D:/dev", "interval_minutes": 10 }"#).unwrap();
    let config = Config::load_or_create(&file).unwrap();
    assert_eq!(
        config,
        Config {
            path: "D:/dev".into(),
            interval_minutes: 10.0,
            ..Config::default()
        }
    );
    assert!(config.watch && config.panel && config.window && !config.folder_icons);
    assert_eq!(config.folder_icon_mode, FolderIconMode::Status);
    assert_eq!(config.overlay, OverlayConfig::default());
    assert!(!config.overlay.enabled && config.overlay.hide_in_fullscreen);
    // A partial overlay section keeps the other overlay defaults.
    std::fs::write(&file, r#"{ "overlay": { "enabled": true } }"#).unwrap();
    let config = Config::load_or_create(&file).unwrap();
    assert!(config.overlay.enabled);
    assert_eq!(config.overlay.size, 44.0);
    assert_eq!(config.overlay.corner, Corner::BottomRight);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn corner_is_kebab_case() {
    for (corner, text) in [
        (Corner::TopLeft, "\"top-left\""),
        (Corner::TopRight, "\"top-right\""),
        (Corner::BottomLeft, "\"bottom-left\""),
        (Corner::BottomRight, "\"bottom-right\""),
    ] {
        assert_eq!(serde_json::to_string(&corner).unwrap(), text);
        assert_eq!(serde_json::from_str::<Corner>(text).unwrap(), corner);
    }
    assert!(serde_json::from_str::<Corner>("\"BottomRight\"").is_err());
}

#[test]
fn roots_drop_blanks_duplicates_and_overlaps() {
    let config = Config {
        path: "/dev".into(),
        more_paths: vec![
            "/work".into(),
            " ".into(),
            "/dev/".into(),
            "/dev/inner".into(),
            "/".into(),
            "/work2".into(),
        ],
        ..Default::default()
    };
    let roots: Vec<PathBuf> = config.roots();
    assert_eq!(
        roots,
        [
            PathBuf::from("/dev"),
            PathBuf::from("/work"),
            PathBuf::from("/work2")
        ]
    );
    assert_eq!(config.root(1), Some(PathBuf::from("/work")));
    assert_eq!(config.root(3), None);
    // Several folders: names start with the folder.
    assert_eq!(config.name_base(Path::new("/work")), PathBuf::from("/"));
    let single = Config {
        path: "/dev".into(),
        ..Default::default()
    };
    assert_eq!(single.roots(), [PathBuf::from("/dev")]);
    assert_eq!(single.name_base(Path::new("/dev")), PathBuf::from("/dev"));
    assert!(
        serde_json::from_str::<Config>("{}")
            .unwrap()
            .more_paths
            .is_empty()
    );
}

#[test]
fn sort_defaults_to_name() {
    let parse = |text: &str| serde_json::from_str::<Config>(text);
    assert_eq!(parse("{}").unwrap().sort, RepoSort::Name);
    let s = parse(r#"{ "sort": "last-worked" }"#).unwrap();
    assert_eq!(s.sort, RepoSort::LastWorked);
    assert!(parse(r#"{ "sort": "newest" }"#).is_err());
}

#[test]
fn badge_number_defaults_to_unsynced() {
    let parse = |text: &str| serde_json::from_str::<Config>(text);
    assert_eq!(parse("{}").unwrap().badge_number, BadgeNumber::Unsynced);
    let n = parse(r#"{ "badge_number": "pull-requests-for-you" }"#).unwrap();
    assert_eq!(n.badge_number, BadgeNumber::PullRequestsForYou);
    assert!(parse(r#"{ "badge_number": "prs" }"#).is_err());
}

#[test]
fn scroll_together_default_on() {
    let parse = |text: &str| serde_json::from_str::<Config>(text);
    assert!(Config::default().scroll_together);
    assert!(parse("{}").unwrap().scroll_together);
    let off = parse(r#"{ "scroll_together": false }"#).unwrap();
    assert!(!off.scroll_together);
}

#[test]
fn flip_animation_default_on() {
    let parse = |text: &str| serde_json::from_str::<Config>(text);
    assert!(Config::default().flip_animation);
    assert!(parse("{}").unwrap().flip_animation);
    let off = parse(r#"{ "flip_animation": false }"#).unwrap();
    assert!(!off.flip_animation);
    assert_eq!(parse("{}").unwrap().flip_ms, 560);
}

#[test]
fn folds_default_and_toggle_one_section() {
    let parse = |text: &str| serde_json::from_str::<Config>(text);
    let c = parse("{}").unwrap();
    let (need, synced) = (Section::Category(0), Section::Category(1));
    assert!(!c.folded(need) && c.folded(synced));
    assert!(!c.folded(Section::PullRequests) && c.folded(Section::GithubOnly));
    let c = parse(r#"{ "folds": { "synced": false } }"#).unwrap();
    assert!(!c.folded(synced) && c.folded(Section::GithubOnly));
    let mut g = c.clone();
    g.toggle_fold(need);
    assert!(g.folded(need));
    assert_eq!(
        [synced, Section::PullRequests, Section::GithubOnly].map(|s| g.folded(s)),
        [synced, Section::PullRequests, Section::GithubOnly].map(|s| c.folded(s)),
    );
    // Changed once, the categories are kept as they are.
    assert_eq!(g.categories.len(), 2);
    assert_eq!(g.categories[0].label, "need you");
}

#[test]
fn categories_read_and_badge_counts_one() {
    let c: Config = serde_json::from_str(
            r#"{ "categories": [ { "label": "Ship", "filters": ["ahead", "dirty"], "all": true, "float": true } ],
                 "badge_number": { "category": 0 } }"#,
        )
        .unwrap();
    let cat = &c.categories()[0];
    assert_eq!(cat.filters, vec![Filter::Ahead, Filter::Dirty]);
    assert!(cat.all && cat.float && cat.panel && cat.window);
    assert_eq!(c.badge_number, BadgeNumber::Category(0));
}

#[test]
fn github_repos_default_on() {
    let parse = |text: &str| serde_json::from_str::<Config>(text);
    assert!(Config::default().github_repos);
    assert!(parse("{}").unwrap().github_repos);
    assert!(!parse(r#"{ "github_repos": false }"#).unwrap().github_repos);
}

#[test]
fn repo_click_defaults_to_folder() {
    let parse = |text: &str| serde_json::from_str::<Config>(text);
    assert_eq!(Config::default().repo_click, RepoClick::Folder);
    assert_eq!(parse("{}").unwrap().repo_click, RepoClick::Folder);
    let gh = parse(r#"{ "repo_click": "github" }"#).unwrap();
    assert_eq!(gh.repo_click, RepoClick::Github);
    assert!(parse(r#"{ "repo_click": "web" }"#).is_err());
}

#[test]
fn folder_icon_mode_defaults_to_status() {
    let parse = |text: &str| serde_json::from_str::<Config>(text);
    // Files from before the key, with or without folder icons on.
    assert_eq!(
        parse(r#"{ "folder_icons": true }"#)
            .unwrap()
            .folder_icon_mode,
        FolderIconMode::Status
    );
    assert_eq!(Config::default().folder_icon_mode, FolderIconMode::Status);
    let svg = parse(r#"{ "folder_icons": true, "folder_icon_mode": "repo-svg" }"#).unwrap();
    assert_eq!(svg.folder_icon_mode, FolderIconMode::RepoSvg);
    assert_eq!(
        parse(r#"{ "folder_icon_mode": "status" }"#)
            .unwrap()
            .folder_icon_mode,
        FolderIconMode::Status
    );
    // Spelled as in the README only.
    assert!(parse(r#"{ "folder_icon_mode": "RepoSvg" }"#).is_err());
    assert!(parse(r#"{ "folder_icon_mode": "svg" }"#).is_err());
    let text = serde_json::to_string(&svg).unwrap();
    assert!(text.contains(r#""folder_icon_mode":"repo-svg""#), "{text}");
    assert_eq!(parse(&text).unwrap(), svg);
}

#[test]
fn overlay_size_and_margin_are_clamped() {
    let with = |size: f32, margin: f32| {
        let mut config = Config::default();
        config.overlay.size = size;
        config.overlay.margin = margin;
        (config.overlay_size(), config.overlay_margin())
    };
    assert_eq!(with(44.0, 16.0), (44.0, 16.0));
    assert_eq!(with(1.0, -5.0), (24.0, 0.0));
    assert_eq!(with(1000.0, 1000.0), (128.0, 200.0));
    assert_eq!(with(f32::INFINITY, f32::NEG_INFINITY), (128.0, 0.0));
    assert_eq!(with(f32::NAN, f32::NAN), (44.0, 16.0));
}

#[test]
fn overlay_offset_defaults_to_the_margin_and_is_clamped() {
    let with = |margin: f32, x: Option<f32>, y: Option<f32>| {
        let mut config = Config::default();
        config.overlay.margin = margin;
        config.overlay.offset_x = x;
        config.overlay.offset_y = y;
        config.overlay_offset()
    };
    assert_eq!(Config::default().overlay_offset(), (16.0, 16.0));
    assert_eq!(with(30.0, None, None), (30.0, 30.0));
    assert_eq!(with(-5.0, None, None), (0.0, 0.0));
    assert_eq!(with(16.0, Some(120.5), None), (120.5, 16.0));
    assert_eq!(with(16.0, Some(-3.0), Some(f32::NAN)), (0.0, 16.0));
    assert_eq!(with(16.0, Some(f32::INFINITY), Some(0.0)), (100_000.0, 0.0));
}

#[test]
fn overlay_offsets_are_optional_in_the_file() {
    // Unset offsets aren't written, so an undragged config is unchanged.
    let text = serde_json::to_string(&Config::default()).unwrap();
    assert!(!text.contains("offset"), "{text}");
    let parse = |text: &str| serde_json::from_str::<Config>(text).unwrap().overlay;
    let old = parse(r#"{ "overlay": { "corner": "top-left", "margin": 8 } }"#);
    assert_eq!((old.offset_x, old.offset_y), (None, None));
    let dragged = parse(r#"{ "overlay": { "offset_x": 240.5, "offset_y": 12 } }"#);
    assert_eq!(
        (dragged.offset_x, dragged.offset_y),
        (Some(240.5), Some(12.0))
    );
    let mut config = Config::default();
    config.overlay.offset_x = Some(240.5);
    let text = serde_json::to_string(&config).unwrap();
    assert!(text.contains("\"offset_x\":240.5") && !text.contains("offset_y"));
    assert_eq!(serde_json::from_str::<Config>(&text).unwrap(), config);
    assert!(serde_json::from_str::<Config>(r#"{ "overlay": { "offset_x": "far" } }"#).is_err());
}

#[test]
fn depth_defaults_and_is_clamped() {
    let depth = |d: i64| {
        Config {
            depth: d,
            ..Config::default()
        }
        .depth()
    };
    assert_eq!(Config::default().depth(), 3);
    assert_eq!(depth(1), 1);
    assert_eq!(depth(8), 8);
    assert_eq!(depth(0), 1);
    assert_eq!(depth(-4), 1);
    assert_eq!(depth(9), 8);
    assert_eq!(depth(i64::MAX), 8);
    let parse = |text: &str| serde_json::from_str::<Config>(text);
    assert_eq!(parse(r#"{ "path": "D:/" }"#).unwrap().depth(), 3);
    assert_eq!(parse(r#"{ "depth": 1 }"#).unwrap().depth(), 1);
    assert_eq!(parse(r#"{ "depth": 50 }"#).unwrap().depth(), 8);
    assert!(parse(r#"{ "depth": "deep" }"#).is_err());
}

#[test]
fn interval_is_clamped() {
    let minutes = |m: f64| {
        Config {
            interval_minutes: m,
            ..Config::default()
        }
        .interval()
        .as_secs_f64()
            / 60.0
    };
    assert_eq!(minutes(5.0), 5.0);
    assert_eq!(minutes(0.0), 1.0);
    assert_eq!(minutes(1e9), 1440.0);
    assert_eq!(minutes(f64::NAN), 5.0);
}

#[test]
fn click_matrix() {
    use ClickAction::*;
    for (panel, window, left, overlay) in [
        (true, true, Panel, Some(Panel)),
        (true, false, Panel, Some(Panel)),
        (false, true, Window, Some(Window)),
        (false, false, Menu, None),
    ] {
        let config = Config {
            panel,
            window,
            ..Config::default()
        };
        assert_eq!(config.left_click(), left, "panel={panel} window={window}");
        assert_eq!(
            config.overlay_click(),
            overlay,
            "panel={panel} window={window}"
        );
    }
}

#[test]
fn save_round_trips_without_leaving_a_tmp() {
    let dir = temp_dir("save");
    let file = dir.join(FILE_NAME);
    let mut config = Config {
        path: "D:/dev".into(),
        ..Config::default()
    };
    config.overlay.corner = Corner::TopLeft;
    config.overlay.enabled = true;
    config.folder_icons = true;
    config.folder_icon_mode = FolderIconMode::RepoSvg;
    // Creates a missing file.
    config.save(&file).unwrap();
    assert_eq!(Config::load_or_create(&file).unwrap(), config);
    // Overwrites a valid one, and saving what was loaded is stable.
    config.watch = false;
    config.save(&file).unwrap();
    let loaded = Config::load_or_create(&file).unwrap();
    assert_eq!(loaded, config);
    let text = std::fs::read_to_string(&file).unwrap();
    loaded.save(&file).unwrap();
    assert_eq!(std::fs::read_to_string(&file).unwrap(), text);
    assert!(text.contains("\"top-left\""));
    assert!(!dir.join("config.json.tmp").exists());
    let names: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .flatten()
        .map(|e| e.file_name())
        .collect();
    assert_eq!(names, [FILE_NAME]);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn save_writes_no_null_for_an_infinite_float() {
    let file = temp_dir("finite").join("config.json");
    let mut config = Config::default();
    config.overlay.size = f32::INFINITY;
    config.overlay.offset_x = Some(f32::NAN);
    config.interval_minutes = f64::NAN;
    config.save(&file).unwrap();
    let loaded = Config::load_or_create(&file).unwrap();
    assert_eq!(loaded.overlay.size, OverlayConfig::default().size);
    assert_eq!(loaded.overlay.offset_x, None);
    assert_eq!(loaded.interval_minutes, Config::default().interval_minutes);
}

#[test]
fn save_over_keeps_an_unreloaded_hand_edit() {
    let file = temp_dir("save-over").join("config.json");
    let base = Config::default();
    base.save(&file).unwrap();
    let mut edit = base.clone();
    edit.interval_minutes += 7.0;
    edit.save(&file).unwrap();
    let mut change = base.clone();
    change.watch = !change.watch;
    assert!(change.save_over(&file, &base).is_err());
    // The app takes the edit in first, and its own change goes on top.
    assert_eq!(Config::edited(&file, &base), Some(edit.clone()));
    assert_eq!(Config::edited(&file, &edit), None);
    assert_eq!(Config::load_or_create(&file).unwrap(), edit);
    // Once the edit is the base, saves go through, and are remembered.
    let mut change = edit.clone();
    change.watch = !change.watch;
    change.save_over(&file, &edit).unwrap();
    assert_eq!(Config::load_or_create(&file).unwrap(), change);
    assert_eq!(Config::last_good(&file), Some(change));
}

#[test]
fn save_refuses_to_overwrite_an_unparsable_file() {
    let dir = temp_dir("refuse");
    let file = dir.join(FILE_NAME);
    for broken in [r#"{ "path": "D:/dev", "#, "", r#"{ "watch": "yes" }"#] {
        std::fs::write(&file, broken).unwrap();
        assert!(Config::default().save(&file).is_err(), "{broken:?}");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), broken);
        assert!(!dir.join("config.json.tmp").exists());
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn data_dir_prefers_local_app_data() {
    assert_eq!(
        data_dir_in(Some("C:/Users/me/AppData/Local".into())),
        Path::new("C:/Users/me/AppData/Local").join("gitstat")
    );
    assert_eq!(
        data_dir_in(Some("".into())),
        std::env::temp_dir().join("gitstat")
    );
    assert_eq!(data_dir_in(None), std::env::temp_dir().join("gitstat"));
}

#[test]
fn folders_with_the_same_name_start_names_higher_up() {
    let config = Config {
        path: "/home/dev".into(),
        more_paths: vec!["/old/dev".into(), "/work".into()],
        ..Default::default()
    };
    let name = |root: &str, repo: &str| {
        crate::git::repo_name(&config.name_base(Path::new(root)), Path::new(repo))
            .replace(std::path::MAIN_SEPARATOR, "/")
    };
    assert_eq!(name("/home/dev", "/home/dev/api"), "home/dev/api");
    assert_eq!(name("/old/dev", "/old/dev/api"), "old/dev/api");
    assert_eq!(name("/work", "/work/api"), "work/api");
}

/// Two drives' folders of one name: only the whole path tells them apart.
#[cfg(windows)]
#[test]
fn same_folders_on_two_drives_are_named_whole() {
    let config = Config {
        path: "C:/dev".into(),
        more_paths: vec!["D:/dev".into()],
        ..Default::default()
    };
    let base = config.name_base(Path::new("D:/dev"));
    assert_eq!(
        crate::git::repo_name(&base, Path::new(r"D:\dev\api")),
        r"D:\dev\api"
    );
}

#[test]
fn a_second_folder_keeps_hidden_and_pinned_repos() {
    let sep = std::path::MAIN_SEPARATOR;
    let mut c = Config {
        path: "/dev".into(),
        ignore: vec!["old".into(), "*-tmp".into()],
        ..Default::default()
    };
    c.float.pinned = vec!["api".into()];
    c.float.taken_out.insert("web".into(), 5);
    let before = c.clone();
    c.set_folders("/dev".into(), vec!["/work".into()]);
    assert_eq!(c.ignore, [format!("dev{sep}old"), "*-tmp".into()]);
    assert_eq!(c.float.pinned, [format!("dev{sep}api")]);
    assert_eq!(c.float.taken_out.get(&format!("dev{sep}web")), Some(&5));
    // A repo of the folder that goes keeps its name; the others' go back.
    c.float.pinned.push(format!("work{sep}x"));
    c.set_folders("/dev".into(), Vec::new());
    assert_eq!(c.ignore, before.ignore);
    assert_eq!(c.float.taken_out, before.float.taken_out);
    assert_eq!(c.float.pinned, ["api".to_string(), format!("work{sep}x")]);
}

#[test]
fn a_folder_around_a_watched_one_is_told_apart() {
    let config = Config {
        path: "/dev/a".into(),
        more_paths: vec!["/dev".into(), "/dev/a/b".into()],
        ..Default::default()
    };
    let a = PathBuf::from("/dev/a");
    assert_eq!(
        config.folders(),
        [
            Folder::Watched(a.clone()),
            Folder::Holds(a.clone()),
            Folder::Covered(a)
        ]
    );
}

#[test]
fn the_badge_follows_its_category() {
    let mut c = Config {
        badge_number: BadgeNumber::Category(0),
        ..Default::default()
    };
    let mut categories = c.categories();
    categories.swap(0, 1);
    c.set_categories(categories.clone(), &[Some(1), Some(0)]);
    assert_eq!(c.badge_number, BadgeNumber::Category(1));
    c.set_categories(categories[..1].to_vec(), &[Some(0)]);
    assert_eq!(c.badge_number, BadgeNumber::Unsynced);
}

#[test]
fn a_byte_order_mark_is_no_error() {
    let file = temp_dir("bom").join(FILE_NAME);
    std::fs::write(&file, "\u{feff}{ \"path\": \"/dev\" }").unwrap();
    let config = Config::load_or_create(&file).unwrap();
    assert_eq!(config.path, "/dev");
    let new = Config {
        depth: 2,
        ..config.clone()
    };
    new.save_over(&file, &config).unwrap();
    assert_eq!(Config::load_or_create(&file).unwrap(), new);
}
