//! The settings window: every option, grouped into a few pages, each change
//! saved to config.json at once. The tray menu keeps only what's used day to
//! day. Changes go through the app's input channel as `TrayAction`s, the same
//! path the tray takes, and the window redraws from the state, so a hand edit
//! of config.json shows here too.

use crate::config::{
    BadgeNumber, Category, Config, Corner, Filter, FolderIconMode, RepoClick, RepoSort,
};
use crate::motion::{self, Mark, Rolling};
use crate::scene::parts::lerp_color;
use crate::state::{AppState, Input};
use crate::tray::TrayAction;
use crate::view::{self, Palette, Ui};
use crate::win;
use gpui::{
    AnyElement, App, AppContext, Bounds, Context, Div, Entity, FocusHandle, FontWeight, Global,
    IntoElement, ParentElement, PathPromptOptions, Render, SharedString, Styled, Subscription,
    Window, WindowBounds, WindowHandle, WindowKind, WindowOptions, div, point, prelude::*, px,
    size,
};
mod categories;
use categories::{categories_page, label_key, sort_stepper};
mod controls;
use controls::{
    config_banner, flag, folder_row, group, group_with_note, radio_row, row_base, row_text,
    segmented, setting_row, slider, step_button, stepper, switch, text_button, toggle_row,
};

/// The bar at the open page in the list of them.
const NAV_BAR: (gpui::Pixels, gpui::Pixels) = (px(3.0), px(16.0));

/// The window's opening size in logical px.
const WINDOW_SIZE: (f32, f32) = (780.0, 600.0);

/// The on/off settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Setting {
    Watch,
    Panel,
    Window,
    Overlay,
    FloatHealth,
    FloatPrs,
    FloatCards,
    FloatOnCommit,
    FloatOnBranch,
    FloatOnPr,
    FloatOnChanges,
    OverlayHideSynced,
    OverlayHideFullscreen,
    FolderIcons,
    GithubPrs,
    GithubRepos,
    ScrollTogether,
    FlipAnimation,
    RecordFrames,
    NotifyReview,
    NotifyChecks,
    NotifyReady,
    NotifyBehind,
    NotifyNewPr,
    NotifyNewBranch,
    NotifyNewCommits,
}

impl Setting {
    pub fn is_on(self, cfg: &Config) -> bool {
        match self {
            Setting::Watch => cfg.watch,
            Setting::Panel => cfg.panel,
            Setting::Window => cfg.window,
            Setting::FloatHealth => cfg.float.health,
            Setting::FloatPrs => cfg.float.prs,
            Setting::FloatCards => cfg.float.cards,
            Setting::FloatOnCommit => cfg.float.on_commit,
            Setting::FloatOnBranch => cfg.float.on_branch,
            Setting::FloatOnPr => cfg.float.on_pr,
            Setting::FloatOnChanges => cfg.float.on_changes,
            Setting::Overlay => cfg.overlay.enabled,
            Setting::OverlayHideSynced => cfg.overlay.hide_when_synced,
            Setting::OverlayHideFullscreen => cfg.overlay.hide_in_fullscreen,
            Setting::FolderIcons => cfg.folder_icons,
            Setting::GithubPrs => cfg.github_prs,
            Setting::GithubRepos => cfg.github_repos,
            Setting::ScrollTogether => cfg.scroll_together,
            Setting::FlipAnimation => cfg.flip_animation,
            Setting::RecordFrames => cfg.record_frames,
            Setting::NotifyReview => cfg.notify.review_requested,
            Setting::NotifyChecks => cfg.notify.checks_failed,
            Setting::NotifyReady => cfg.notify.ready,
            Setting::NotifyBehind => cfg.notify.behind,
            Setting::NotifyNewPr => cfg.notify.new_pr,
            Setting::NotifyNewBranch => cfg.notify.new_branch,
            Setting::NotifyNewCommits => cfg.notify.new_commits,
        }
    }

    pub fn toggle(self, cfg: &mut Config) {
        let field = match self {
            Setting::Watch => &mut cfg.watch,
            Setting::Panel => &mut cfg.panel,
            Setting::Window => &mut cfg.window,
            Setting::FloatHealth => &mut cfg.float.health,
            Setting::FloatPrs => &mut cfg.float.prs,
            Setting::FloatCards => &mut cfg.float.cards,
            Setting::FloatOnCommit => &mut cfg.float.on_commit,
            Setting::FloatOnBranch => &mut cfg.float.on_branch,
            Setting::FloatOnPr => &mut cfg.float.on_pr,
            Setting::FloatOnChanges => &mut cfg.float.on_changes,
            Setting::Overlay => &mut cfg.overlay.enabled,
            Setting::OverlayHideSynced => &mut cfg.overlay.hide_when_synced,
            Setting::OverlayHideFullscreen => &mut cfg.overlay.hide_in_fullscreen,
            Setting::FolderIcons => &mut cfg.folder_icons,
            Setting::GithubPrs => &mut cfg.github_prs,
            Setting::GithubRepos => &mut cfg.github_repos,
            Setting::ScrollTogether => &mut cfg.scroll_together,
            Setting::FlipAnimation => &mut cfg.flip_animation,
            Setting::RecordFrames => &mut cfg.record_frames,
            Setting::NotifyReview => &mut cfg.notify.review_requested,
            Setting::NotifyChecks => &mut cfg.notify.checks_failed,
            Setting::NotifyReady => &mut cfg.notify.ready,
            Setting::NotifyBehind => &mut cfg.notify.behind,
            Setting::NotifyNewPr => &mut cfg.notify.new_pr,
            Setting::NotifyNewBranch => &mut cfg.notify.new_branch,
            Setting::NotifyNewCommits => &mut cfg.notify.new_commits,
        };
        *field = !*field;
    }
}

/// The pages, in the sidebar's order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Page {
    General,
    Views,
    Categories,
    Badges,
    FolderIcons,
    Github,
    Diagnostics,
}

const PAGES: [(Page, &str, &str); 7] = [
    (Page::General, "⚙", "General"),
    (Page::Views, "▤", "Status views"),
    (Page::Categories, "☰", "Categories"),
    (Page::Badges, "◉", "Icon and badge"),
    (Page::FolderIcons, "▣", "Folder icons"),
    (Page::Github, "⑂", "GitHub"),
    (Page::Diagnostics, "⚑", "Diagnostics"),
];

const SORTS: [(RepoSort, &str, &str); 7] = [
    (RepoSort::Name, "Name", ""),
    (
        RepoSort::Status,
        "Status",
        "Worst first: errors, diverged, behind, ahead, dirty",
    ),
    (
        RepoSort::LastCommit,
        "Last commit",
        "Newest commit on any branch first",
    ),
    (
        RepoSort::LastWorked,
        "Last worked on",
        "Where HEAD moved last first",
    ),
    (RepoSort::LastPullRequest, "Last pull request activity", ""),
    (
        RepoSort::OpenPullRequests,
        "Most open pull requests",
        "Those needing you count first",
    ),
    (RepoSort::HangingBranches, "Most hanging branches", ""),
];

const BADGE_NUMBERS: [(BadgeNumber, &str, &str); 8] = [
    (
        BadgeNumber::Unsynced,
        "Unsynced repos",
        "Dirty, ahead, behind, no upstream or erroring",
    ),
    (BadgeNumber::Dirty, "Repos with uncommitted changes", ""),
    (BadgeNumber::Ahead, "Repos to push", ""),
    (BadgeNumber::Behind, "Repos to pull", ""),
    (BadgeNumber::PullRequests, "Open pull requests", ""),
    (
        BadgeNumber::PullRequestsForYou,
        "Pull requests needing you",
        "A review asked of you, failing checks, conflicts or requested changes",
    ),
    (BadgeNumber::ReviewRequests, "Reviews asked of you", ""),
    (
        BadgeNumber::NeedsYou,
        "In flight, needing you",
        "Reviews, failed checks, conflicts, and work that is ready",
    ),
];

const CORNERS: [(Corner, &str); 4] = [
    (Corner::TopLeft, "Top left"),
    (Corner::TopRight, "Top right"),
    (Corner::BottomLeft, "Bottom left"),
    (Corner::BottomRight, "Bottom right"),
];

/// The check intervals the − and + buttons step through, in minutes.
const INTERVALS: [f64; 14] = [
    1.0, 2.0, 3.0, 5.0, 10.0, 15.0, 20.0, 30.0, 60.0, 120.0, 240.0, 480.0, 720.0, 1440.0,
];

#[derive(Default)]
struct SettingsSlot {
    handle: Option<WindowHandle<SettingsView>>,
}

impl Global for SettingsSlot {}

/// Brings the settings window to the front, opening it in the middle of the
/// primary work area if it isn't open.
pub fn show(cx: &mut App) {
    if let Some(handle) = cx.try_global::<SettingsSlot>().and_then(|s| s.handle)
        && handle
            .update(cx, |_, window, _| window.activate_window())
            .is_ok()
    {
        return;
    }
    let Some(state) = cx.try_global::<Ui>().map(|ui| ui.state.clone()) else {
        return;
    };
    let mon = win::primary_monitor();
    let scale = view::sane_scale(mon.scale);
    let (work_w, work_h) = (
        mon.work.width() as f32 / scale,
        mon.work.height() as f32 / scale,
    );
    let (w, h) = (WINDOW_SIZE.0.min(work_w), WINDOW_SIZE.1.min(work_h));
    let x = mon.work.left as f32 / scale + (work_w - w) / 2.0;
    let y = mon.work.top as f32 / scale + (work_h - h) / 2.0;
    let handle = cx
        .open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                    point(px(x), px(y)),
                    size(px(w), px(h)),
                ))),
                kind: WindowKind::Normal,
                titlebar: Some(gpui::TitlebarOptions {
                    title: Some("gitstat settings".into()),
                    ..Default::default()
                }),
                window_min_size: Some(size(px(560.), px(400.))),
                ..Default::default()
            },
            |window, cx| {
                if let Some(h) = crate::win::hwnd(window) {
                    crate::win::keep_refresh(h);
                }
                window.activate_window();
                cx.new(|cx| SettingsView::new(state, cx))
            },
        )
        .ok();
    cx.default_global::<SettingsSlot>().handle = handle;
}

/// Rereads "Start with Windows", which lives in the registry, not the config.
pub fn autostart_changed(cx: &mut App) {
    if let Some(handle) = cx.try_global::<SettingsSlot>().and_then(|s| s.handle) {
        handle
            .update(cx, |view, _, cx| {
                view.autostart = crate::autostart::is_enabled();
                cx.notify();
            })
            .ok();
    }
}

/// The categories were put in another order, `from` saying where each was:
/// the label being typed goes along with its category.
pub fn categories_moved(from: &[Option<usize>], cx: &mut App) {
    if let Some(handle) = cx.try_global::<SettingsSlot>().and_then(|s| s.handle) {
        handle
            .update(cx, |view, _, cx| {
                view.editing = view.editing.take().and_then(|(at, text)| {
                    let now = from.iter().position(|f| *f == Some(at))?;
                    Some((now, text))
                });
                cx.notify();
            })
            .ok();
    }
}

fn send(action: TrayAction, cx: &mut App) {
    if let Some(ui) = cx.try_global::<Ui>() {
        let _ = ui.input.unbounded_send(Input::Action(action));
    }
}

pub struct SettingsView {
    state: Entity<AppState>,
    page: Page,
    autostart: bool,
    /// The category whose label is being typed, and what it says so far.
    editing: Option<(usize, String)>,
    focus: FocusHandle,
    scroll: Rolling,
    _observe: Subscription,
}

impl SettingsView {
    fn new(state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let observe = cx.observe(&state, |_, _, cx| cx.notify());
        Self {
            state,
            page: Page::General,
            autostart: crate::autostart::is_enabled(),
            editing: None,
            focus: cx.focus_handle(),
            scroll: Rolling::new(gpui::Axis::Vertical),
            _observe: observe,
        }
    }
}

impl Render for SettingsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        motion::begin_frame(cx);
        self.scroll.step(window);
        let p = Palette::for_appearance(window.appearance());
        let (cfg, config_error, github_problem) = {
            let s = self.state.read(cx);
            (
                s.config.clone(),
                s.config_error.clone(),
                s.github_problem.clone(),
            )
        };

        // The open page's plate and bar, which glide to the next one.
        let mark = Mark::default();
        let (plate, accent, muted) = (p.hover, p.button, p.muted);
        let nav = div()
            .relative()
            .flex()
            .flex_col()
            .flex_none()
            .w(px(220.))
            .h_full()
            .px_3()
            .pt_5()
            .pb_4()
            .gap_1()
            .child(mark.clone().glide("page-mark", move |at, window| {
                let bar = Bounds::new(
                    point(
                        at.origin.x,
                        at.origin.y + (at.size.height - NAV_BAR.1) / 2.0,
                    ),
                    size(NAV_BAR.0, NAV_BAR.1),
                );
                window.paint_quad(gpui::fill(at, plate).corner_radii(px(6.0)));
                window.paint_quad(gpui::fill(bar, accent).corner_radii(NAV_BAR.0 / 2.0));
            }))
            .child(
                div()
                    .px_3()
                    .pb_4()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .text_lg()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("gitstat"),
                    )
                    .child(div().text_xs().text_color(p.muted).child("Settings")),
            )
            .children(PAGES.iter().map(|&(page, glyph, label)| {
                let on = page == self.page;
                div()
                    .id(label)
                    .flex()
                    .items_center()
                    .gap_3()
                    .h(px(36.))
                    .pr_3()
                    .rounded_md()
                    .text_sm()
                    .cursor_pointer()
                    .child(motion::lit(p.wash(6.0).faint(0.6), !on))
                    .when(on, |d| d.child(mark.here()))
                    // The bar's room.
                    .child(div().w(NAV_BAR.0))
                    .child(motion::follow("glyph", on, move |on| {
                        div()
                            .w(px(18.))
                            .flex()
                            .justify_center()
                            .text_color(lerp_color(muted, accent, on))
                            .child(glyph)
                            .into_any_element()
                    }))
                    .child(label)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.page = page;
                        this.scroll.stop();
                        this.editing = None;
                        cx.notify();
                    }))
                    .into_any_element()
            }))
            .child(div().flex_1())
            .child(
                div()
                    .id("edit-config")
                    .px_3()
                    .py_2()
                    .rounded_md()
                    .text_xs()
                    .text_color(p.muted)
                    .cursor_pointer()
                    .hover(|s| s.text_color(p.text))
                    .child(motion::lit(p.wash(6.0), true))
                    .child("Edit config.json…")
                    .on_click(|_, _, cx| send(TrayAction::EditConfig, cx)),
            )
            .child(
                div()
                    .px_3()
                    .text_xs()
                    .text_color(p.muted.opacity(0.7))
                    .child(concat!("gitstat ", env!("CARGO_PKG_VERSION"))),
            );

        let cfg_keys = cfg.clone();
        let (title, body) = match self.page {
            Page::General => ("General", self.general(&cfg, &p)),
            Page::Views => ("Status views", views(&cfg, &p)),
            Page::Categories => (
                "Categories",
                categories_page(&cfg, self.editing.as_ref(), &cx.entity(), &p),
            ),
            Page::Badges => ("Icon and badge", badges(&cfg, &p)),
            Page::FolderIcons => ("Folder icons", folder_icons(&cfg, &p)),
            Page::Github => ("GitHub", github(&cfg, github_problem.as_deref(), &p)),
            Page::Diagnostics => ("Diagnostics", diagnostics(&cfg, &p)),
        };
        let scroll = self.scroll.clone();
        let content = div()
            .id("content")
            .flex_1()
            .h_full()
            .min_w_0()
            // Scrolled by `scroll`, not by GPUI: it glides.
            .overflow_y_hidden()
            .track_scroll(&self.scroll.scroll)
            .on_scroll_wheel(move |e, window, _| scroll.turned_list(e, window))
            .border_l_1()
            .border_color(p.border)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_6()
                    .px_8()
                    .pt_6()
                    .pb_8()
                    .max_w(px(720.))
                    .child(
                        div()
                            .text_2xl()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(title),
                    )
                    .when_some(config_error, |d, e| d.child(config_banner(&e, &p)))
                    .children(body),
            );

        div()
            .flex()
            .size_full()
            .bg(p.bg)
            .text_color(p.text)
            .track_focus(&self.focus)
            .on_key_down(cx.listener(move |this, event, _, cx| {
                if label_key(this, event, &cfg_keys, cx) {
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .child(nav)
            .child(content)
    }
}

impl SettingsView {
    fn general(&self, cfg: &Config, p: &Palette) -> Vec<AnyElement> {
        let fates = cfg.folders();
        let mut folders: Vec<AnyElement> = std::iter::once(&cfg.path)
            .chain(&cfg.more_paths)
            .enumerate()
            .map(|(i, path)| folder_row(i, path, fates.get(i), p))
            .collect();
        folders.push(
            row_base()
                .child(
                    div()
                        .text_xs()
                        .text_color(p.muted)
                        .child("Repos are looked for in each folder and the folders below it."),
                )
                .child(
                    text_button("add-folder", "Add folder…", p).on_click(|_, _, cx| {
                        pick_folder(None, cx);
                    }),
                )
                .into_any_element(),
        );

        let minutes = cfg.interval().as_secs_f64() / 60.0;
        let depth = cfg.depth() as i64;
        let max_depth = crate::git::MAX_DEPTH as i64;
        vec![
            group(
                "Startup",
                vec![toggle_row(
                    "autostart",
                    "Start with Windows",
                    "Run gitstat in the tray when you sign in.",
                    self.autostart,
                    true,
                    TrayAction::SetAutostart(!self.autostart),
                    p,
                )],
                p,
            ),
            group("Repo folders", folders, p),
            group(
                "Checking",
                vec![
                    setting_row(
                        "Folder depth",
                        "How many levels below each folder to look for repos.",
                        stepper(
                            "depth",
                            if depth == 1 {
                                "1 level".into()
                            } else {
                                format!("{depth} levels")
                            },
                            (depth > 1).then(|| TrayAction::SetDepth(depth - 1)),
                            (depth < max_depth).then(|| TrayAction::SetDepth(depth + 1)),
                            p,
                        ),
                        p,
                    ),
                    flag(
                        "watch",
                        "Watch for changes",
                        "Update a repo as soon as its files change. Off: only on the interval.",
                        Setting::Watch,
                        true,
                        cfg,
                        p,
                    ),
                    setting_row(
                        "Check every",
                        "How often to fetch from the remotes and check every repo.",
                        stepper(
                            "interval",
                            interval_text(minutes),
                            INTERVALS
                                .iter()
                                .rev()
                                .find(|&&m| m < minutes - 0.01)
                                .map(|&m| TrayAction::SetInterval(m)),
                            INTERVALS
                                .iter()
                                .find(|&&m| m > minutes + 0.01)
                                .map(|&m| TrayAction::SetInterval(m)),
                            p,
                        ),
                        p,
                    ),
                ],
                p,
            ),
        ]
    }
}

/// Tools for looking into how gitstat behaves, all off by default.
fn diagnostics(cfg: &Config, p: &Palette) -> Vec<AnyElement> {
    let folder = cfg.frames_folder();
    let shown = folder.display().to_string();
    vec![group_with_note(
        "Animations",
        "For checking the flip and the panel's slide frame by frame.",
        vec![
            flag(
                "record-frames",
                "Record frames",
                "Each flip and slide saves every frame of the screen under it as \
                 pictures. Grabbing the screen slows the animations a little while on.",
                Setting::RecordFrames,
                true,
                cfg,
                p,
            ),
            row_base()
                .child(row_text("Recordings folder", shown, p))
                .child(
                    text_button("open-frames", "Open", p).on_click(move |_, _, cx| {
                        let _ = std::fs::create_dir_all(&folder);
                        cx.open_with_system(&folder);
                    }),
                )
                .into_any_element(),
            row_base()
                .child(row_text(
                    "Measure",
                    "Opens two test windows for about fifteen seconds and writes what it \
                     measured (window swaps, drawing speed) into the recordings folder. \
                     Leave the mouse and the screen under them alone meanwhile.",
                    p,
                ))
                .child(
                    text_button("run-probes", "Run", p).on_click(|_, _, cx| crate::probe::run(cx)),
                )
                .into_any_element(),
        ],
        p,
    )]
}

fn views(cfg: &Config, p: &Palette) -> Vec<AnyElement> {
    let sorts = SORTS
        .iter()
        .enumerate()
        .map(|(i, &(s, label, desc))| {
            radio_row(
                ("sort", i),
                label,
                desc,
                s == cfg.sort,
                TrayAction::SetSort(s),
                p,
            )
        })
        .collect();
    vec![
        group(
            "Views",
            vec![
                flag(
                    "panel",
                    "Status panel",
                    "Clicking the tray icon opens a panel above it.",
                    Setting::Panel,
                    true,
                    cfg,
                    p,
                ),
                flag(
                    "window",
                    "Status window",
                    "A normal window with every repo's history side by side.",
                    Setting::Window,
                    true,
                    cfg,
                    p,
                ),
                flag(
                    "scroll-together",
                    "Scroll columns together",
                    "The window's columns scroll row for row, with lines between the rows.",
                    Setting::ScrollTogether,
                    cfg.window,
                    cfg,
                    p,
                ),
                setting_row(
                    "Panel slides in",
                    "From the taskbar's side, or the badge's, when the panel opens.",
                    segmented(
                        "panel-slide",
                        [
                            (0, "Off"),
                            (100, "Fast"),
                            (150, "Normal"),
                            (300, "Slow"),
                            (1500, "Very slow"),
                        ]
                        .into_iter()
                        .map(|(ms, label)| {
                            (
                                label,
                                cfg.panel_slide_ms == ms,
                                TrayAction::SetPanelSlide(ms),
                            )
                        })
                        .collect(),
                        cfg.panel,
                        p,
                    ),
                    p,
                ),
                flag(
                    "flip-animation",
                    "Flip animation",
                    "Opening the window from the panel turns each repo's strip into its column.",
                    Setting::FlipAnimation,
                    cfg.window && cfg.panel,
                    cfg,
                    p,
                ),
                setting_row(
                    "Flip speed",
                    "How long the panel takes to turn into the window, and back. Very slow (5 s) is for looking at each frame.",
                    segmented(
                        "flip-speed",
                        [
                            (350, "Fast"),
                            (560, "Normal"),
                            (900, "Slow"),
                            (5000, "Very slow"),
                        ]
                        .into_iter()
                        .map(|(ms, label)| (label, cfg.flip_ms == ms, TrayAction::SetFlipSpeed(ms)))
                        .collect(),
                        cfg.window && cfg.panel && cfg.flip_animation,
                        p,
                    ),
                    p,
                ),
                setting_row(
                    "Clicking a repo opens",
                    "A repo not on GitHub always opens its folder.",
                    segmented(
                        "repo-click",
                        vec![
                            (
                                "Folder",
                                cfg.repo_click == RepoClick::Folder,
                                TrayAction::SetRepoClick(RepoClick::Folder),
                            ),
                            (
                                "GitHub page",
                                cfg.repo_click == RepoClick::Github,
                                TrayAction::SetRepoClick(RepoClick::Github),
                            ),
                        ],
                        true,
                        p,
                    ),
                    p,
                ),
            ],
            p,
        ),
        group("Sort repos by", sorts, p),
    ]
}

fn badges(cfg: &Config, p: &Palette) -> Vec<AnyElement> {
    vec![
        notifications(cfg, p),
        corner_badge(cfg, p),
        floating_view(cfg, p),
        badge_number(cfg, p),
    ]
}

/// The notifications Windows shows.
fn notifications(cfg: &Config, p: &Palette) -> AnyElement {
    group_with_note(
        "Notifications",
        "Shown by Windows, which holds them back in Do not disturb.",
        vec![
            flag(
                "notify-review",
                "A review is asked of you",
                "When a pull request in your repos asks for your review.",
                Setting::NotifyReview,
                cfg.github_prs,
                cfg,
                p,
            ),
            flag(
                "notify-new-pr",
                "A pull request is opened",
                "When someone opens a pull request in one of your repos.",
                Setting::NotifyNewPr,
                cfg.github_prs,
                cfg,
                p,
            ),
            flag(
                "notify-checks",
                "Checks fail",
                "When an open pull request's checks turn red.",
                Setting::NotifyChecks,
                cfg.github_prs,
                cfg,
                p,
            ),
            flag(
                "notify-ready",
                "Work is ready for you",
                "When a pull request has gone quiet and its checks pass.",
                Setting::NotifyReady,
                cfg.github_prs,
                cfg,
                p,
            ),
            flag(
                "notify-behind",
                "A repo falls behind",
                "When a fetch brings in commits you haven't pulled.",
                Setting::NotifyBehind,
                true,
                cfg,
                p,
            ),
            flag(
                "notify-new-branch",
                "A new branch appears",
                "When a fetch brings in a branch that wasn't on the remote before.",
                Setting::NotifyNewBranch,
                true,
                cfg,
                p,
            ),
            flag(
                "notify-new-commits",
                "New commits arrive",
                "When a fetch brings in commits on any remote branch, not your own pushes.",
                Setting::NotifyNewCommits,
                true,
                cfg,
                p,
            ),
        ],
        p,
    )
}

/// The corner badge: whether it shows, where, and when it hides.
fn corner_badge(cfg: &Config, p: &Palette) -> AnyElement {
    let on = cfg.overlay.enabled;
    // Dragged out of its corner it is in none, so each can be picked.
    let dragged = cfg.overlay.offset_x.is_some() || cfg.overlay.offset_y.is_some();
    let corners = CORNERS
        .iter()
        .map(|&(c, label)| {
            let here = c == cfg.overlay.corner && !dragged;
            (label, here, TrayAction::SetCorner(c))
        })
        .collect();
    group(
        "Corner badge",
        vec![
            toggle_row(
                "overlay",
                "Show the corner badge",
                "A badge in a corner of the screen. Drag it to move it.",
                on,
                true,
                TrayAction::Toggle(Setting::Overlay),
                p,
            ),
            setting_row(
                "Corner",
                "Picking a corner puts a dragged badge back in it.",
                segmented("corner", corners, on, p),
                p,
            )
            .into_any_element(),
            flag(
                "hide-synced",
                "Hide when all synced",
                "",
                Setting::OverlayHideSynced,
                on,
                cfg,
                p,
            ),
            flag(
                "hide-fullscreen",
                "Hide in fullscreen",
                "While a fullscreen app or game is in front.",
                Setting::OverlayHideFullscreen,
                on,
                cfg,
                p,
            ),
        ],
        p,
    )
}

/// The floating view the badge grows into, and what brings repos into it.
fn floating_view(cfg: &Config, p: &Palette) -> AnyElement {
    let on = cfg.overlay.enabled;
    let days = if cfg.float_recent_secs().is_some() {
        cfg.float.recent_days
    } else {
        0.0
    };
    let auto = on && days > 0.0;
    let recent = [
        (0.0, "Off"),
        (1.0, "1 day"),
        (3.0, "3 days"),
        (7.0, "A week"),
    ]
    .into_iter()
    .map(|(d, label)| (label, d == days, TrayAction::SetFloatRecent(d)))
    .collect();
    group_with_note(
        "Floating view",
        "Right-click the badge and it grows into a small view that stays on top: a row \
         per repo, its tree and its icon. It lists the repos you pin from their menu and \
         the ones something new happened in lately. Right-click it again and it is the badge.",
        vec![
            setting_row(
                "Corners",
                "Of the badge and the view, from square to round.",
                slider(
                    1,
                    cfg.overlay_radius(),
                    (0.0, cfg.overlay_size() / 2.0, 1.0),
                    on,
                    TrayAction::SetOverlayRadius,
                    p,
                ),
                p,
            ),
            setting_row(
                "Background",
                "From see-through to solid.",
                slider(
                    2,
                    cfg.float_opacity(),
                    (0.2, 1.0, 0.05),
                    on,
                    TrayAction::SetFloatOpacity,
                    p,
                ),
                p,
            ),
            setting_row(
                "Active repos",
                "Something new in a repo brings it in, after the pinned ones, the latest \
                 first, for this long. Middle-click one and it stays out until something \
                 new happens in it again.",
                segmented("float-recent", recent, on, p),
                p,
            ),
            setting_row(
                "Order",
                "Its rows' order. Rows dragged to a place stay there; shake the view hard \
                 while dragging it and they go back to this order.",
                sort_stepper(
                    "float-sort",
                    cfg.float.sort,
                    |to| TrayAction::SetFloatSort(to, cfg.float.reverse),
                    p,
                ),
                p,
            ),
            setting_row(
                "Turned round",
                "What sorts first comes last: with \"Last worked on\", the latest at the \
                 bottom.",
                segmented(
                    "float-reverse",
                    vec![
                        (
                            "Off",
                            !cfg.float.reverse,
                            TrayAction::SetFloatSort(cfg.float.sort, false),
                        ),
                        (
                            "On",
                            cfg.float.reverse,
                            TrayAction::SetFloatSort(cfg.float.sort, true),
                        ),
                    ],
                    on,
                    p,
                ),
                p,
            ),
            flag(
                "float-on-commit",
                "New commits",
                "A commit on any branch, yours or fetched, or a checkout.",
                Setting::FloatOnCommit,
                auto,
                cfg,
                p,
            ),
            flag(
                "float-on-branch",
                "New branches",
                "A branch made here, or one a fetch brings in.",
                Setting::FloatOnBranch,
                auto,
                cfg,
                p,
            ),
            flag(
                "float-on-pr",
                "New pull requests",
                "One opened on its GitHub repo.",
                Setting::FloatOnPr,
                auto && cfg.github_prs,
                cfg,
                p,
            ),
            flag(
                "float-on-changes",
                "Local changes",
                "Files in it start to change.",
                Setting::FloatOnChanges,
                auto,
                cfg,
                p,
            ),
            flag(
                "float-health",
                "Health bar",
                "Along its top: how many repos are synced, need you, or have a problem.",
                Setting::FloatHealth,
                on,
                cfg,
                p,
            ),
            flag(
                "float-prs",
                "Pull requests",
                "Along its bottom: a mark per open pull request.",
                Setting::FloatPrs,
                on && cfg.github_prs,
                cfg,
                p,
            ),
            flag(
                "float-cards",
                "Commit cards",
                "A commit's card when the mouse rests on its dot, as in the panel.",
                Setting::FloatCards,
                on,
                cfg,
                p,
            ),
        ],
        p,
    )
}

/// What the number on the icon and badge counts: one of the kinds of repos, or a category's.
fn badge_number(cfg: &Config, p: &Palette) -> AnyElement {
    let mut numbers: Vec<AnyElement> = BADGE_NUMBERS
        .iter()
        .enumerate()
        .map(|(i, &(n, label, desc))| {
            radio_row(
                ("badge-number", i),
                label,
                desc,
                n == cfg.badge_number,
                TrayAction::SetBadgeNumber(n),
                p,
            )
        })
        .collect();
    // Or the repos of one of the categories.
    for (i, c) in cfg.categories().iter().enumerate() {
        let n = BadgeNumber::Category(i as u8);
        numbers.push(radio_row(
            ("badge-category", i),
            format!("Repos in \"{}\"", c.label),
            "A category's repos",
            n == cfg.badge_number,
            TrayAction::SetBadgeNumber(n),
            p,
        ));
    }
    group_with_note(
        "Number on the icon and badge",
        "Their colour always follows sync: red while any repo is unsynced, else green.",
        numbers,
        p,
    )
}

fn folder_icons(cfg: &Config, p: &Palette) -> Vec<AnyElement> {
    let on = cfg.folder_icons;
    vec![group(
        "Explorer",
        vec![
            toggle_row(
                "folder-icons",
                "Folder icons in Explorer",
                "Show each repo's status as its folder icon. Asks first: it writes a hidden \
                 desktop.ini into each repo folder.",
                on,
                true,
                TrayAction::Toggle(Setting::FolderIcons),
                p,
            ),
            setting_row(
                "Style",
                "Repo icon uses the repo's own .gitstat/icon.svg where it has one.",
                segmented(
                    "folder-icon-mode",
                    vec![
                        (
                            "Status folder",
                            cfg.folder_icon_mode == FolderIconMode::Status,
                            TrayAction::SetFolderIconMode(FolderIconMode::Status),
                        ),
                        (
                            "Repo icon",
                            cfg.folder_icon_mode == FolderIconMode::RepoSvg,
                            TrayAction::SetFolderIconMode(FolderIconMode::RepoSvg),
                        ),
                    ],
                    on,
                    p,
                ),
                p,
            ),
        ],
        p,
    )]
}

fn github(cfg: &Config, problem: Option<&str>, p: &Palette) -> Vec<AnyElement> {
    let mut out = vec![group_with_note(
        "Through the gh CLI",
        "Read only: gitstat never writes to GitHub. Signed in with gh auth login.",
        vec![
            flag(
                "github-prs",
                "Pull requests",
                "Show open pull requests and colour each branch by its pull request.",
                Setting::GithubPrs,
                true,
                cfg,
                p,
            ),
            flag(
                "github-repos",
                "Repos not cloned here",
                "List your GitHub repos, and your organisations', that aren't in your folders.",
                Setting::GithubRepos,
                true,
                cfg,
                p,
            ),
        ],
        p,
    )];
    if let Some(problem) = problem.filter(|_| cfg.github_prs || cfg.github_repos) {
        out.push(
            div()
                .px_4()
                .py_3()
                .rounded_lg()
                .border_1()
                .border_color(p.amber.opacity(0.5))
                .bg(p.amber.opacity(0.08))
                .text_xs()
                .text_color(p.amber)
                .child(problem.to_string())
                .into_any_element(),
        );
    }
    out
}

/// Opens a folder picker; the folder replaces entry `replace` of the
/// folder list (0 is `path`), or is added to it. The entry is found again
/// by its value once the dialog closes: the list may have changed meanwhile.
fn pick_folder(replace: Option<usize>, cx: &mut App) {
    let replace = replace.and_then(|i| {
        let cfg = &cx.global::<Ui>().state.read(cx).config;
        std::iter::once(&cfg.path)
            .chain(&cfg.more_paths)
            .nth(i)
            .map(|old| (i, old.clone()))
    });
    let picked = cx.prompt_for_paths(PathPromptOptions {
        files: false,
        directories: true,
        multiple: false,
        prompt: Some("Choose folder".into()),
    });
    cx.spawn(async move |cx| {
        let Ok(Ok(Some(paths))) = picked.await else {
            return;
        };
        let Some(dir) = paths.into_iter().next() else {
            return;
        };
        // Stored like a new config stores its folder.
        let dir = dir.to_string_lossy().replace('\\', "/");
        cx.update(|cx| {
            let cfg = cx.global::<Ui>().state.read(cx).config.clone();
            // The entry's place now, if it is still listed; else the folder is added.
            let replace = replace.and_then(|(i, old)| {
                let now: Vec<&String> = std::iter::once(&cfg.path).chain(&cfg.more_paths).collect();
                if now.get(i) == Some(&&old) {
                    Some(i)
                } else {
                    now.iter().position(|f| **f == old)
                }
            });
            if let Some(folders) = with_folder(&cfg, replace, dir) {
                send(TrayAction::SetFolders(folders.0, folders.1), cx);
            }
        })
        .ok();
    })
    .detach();
}

/// The folder list with `dir` put in at `replace`, or added; `None` when it
/// is already listed.
fn with_folder(cfg: &Config, replace: Option<usize>, dir: String) -> Option<(String, Vec<String>)> {
    let (mut path, mut more) = (cfg.path.clone(), cfg.more_paths.clone());
    if path == dir || more.contains(&dir) {
        return None;
    }
    match replace {
        Some(0) => path = dir,
        Some(i) => *more.get_mut(i - 1)? = dir,
        None => more.push(dir),
    }
    Some((path, more))
}

fn interval_text(minutes: f64) -> String {
    let whole = (minutes - minutes.round()).abs() < 0.01;
    if whole && minutes >= 60.0 && (minutes as i64) % 60 == 0 {
        match minutes as i64 / 60 {
            1 => "1 hour".into(),
            h => format!("{h} hours"),
        }
    } else if whole {
        format!("{} min", minutes.round() as i64)
    } else {
        format!("{minutes:.1} min")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toggle_flips_exactly_its_setting() {
        let all = [
            Setting::Watch,
            Setting::Panel,
            Setting::Window,
            Setting::FloatHealth,
            Setting::FloatPrs,
            Setting::FloatCards,
            Setting::FloatOnCommit,
            Setting::FloatOnBranch,
            Setting::FloatOnPr,
            Setting::FloatOnChanges,
            Setting::Overlay,
            Setting::OverlayHideSynced,
            Setting::OverlayHideFullscreen,
            Setting::FolderIcons,
            Setting::GithubPrs,
            Setting::GithubRepos,
            Setting::ScrollTogether,
            Setting::FlipAnimation,
            Setting::NotifyReview,
            Setting::NotifyChecks,
            Setting::NotifyBehind,
            Setting::NotifyNewPr,
            Setting::NotifyNewBranch,
            Setting::NotifyNewCommits,
        ];
        for setting in all {
            let before = Config::default();
            let mut after = before.clone();
            setting.toggle(&mut after);
            for other in all {
                let flipped = other.is_on(&before) != other.is_on(&after);
                assert_eq!(flipped, other == setting, "{setting:?} vs {other:?}");
            }
        }
    }

    #[test]
    fn folders_are_replaced_added_and_never_doubled() {
        let cfg = Config {
            path: "D:/dev".into(),
            more_paths: vec!["E:/work".into()],
            ..Config::default()
        };
        assert_eq!(
            with_folder(&cfg, None, "F:/x".into()),
            Some(("D:/dev".into(), vec!["E:/work".into(), "F:/x".into()]))
        );
        assert_eq!(
            with_folder(&cfg, Some(0), "C:/src".into()),
            Some(("C:/src".into(), vec!["E:/work".into()]))
        );
        assert_eq!(
            with_folder(&cfg, Some(1), "G:/y".into()),
            Some(("D:/dev".into(), vec!["G:/y".into()]))
        );
        assert_eq!(with_folder(&cfg, None, "E:/work".into()), None);
        assert_eq!(with_folder(&cfg, Some(5), "H:/z".into()), None);
    }

    #[test]
    fn intervals_read_naturally() {
        assert_eq!(interval_text(1.0), "1 min");
        assert_eq!(interval_text(15.0), "15 min");
        assert_eq!(interval_text(60.0), "1 hour");
        assert_eq!(interval_text(240.0), "4 hours");
        assert_eq!(interval_text(90.0), "90 min");
        assert_eq!(interval_text(2.5), "2.5 min");
    }
}
