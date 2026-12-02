//! `config.json` next to the executable: which folder to watch, how often, and
//! which parts of the UI are on.

use crate::git::{DEFAULT_DEPTH, MAX_DEPTH};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub const FILE_NAME: &str = "config.json";

/// The floating view's width, logical px, at its least and at its most.
pub const FLOAT_MIN_WIDTH: f32 = 120.0;
pub const FLOAT_MAX_WIDTH: f32 = 1600.0;

/// Work-area corner of the primary monitor that holds the overlay badge.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Corner {
    TopLeft,
    TopRight,
    BottomLeft,
    #[default]
    BottomRight,
}

/// What a repo folder's icon in Explorer is drawn from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FolderIconMode {
    /// A folder with a status badge.
    #[default]
    Status,
    /// The repo's own `.gitstat/icon.svg` in its status colour, where it
    /// has one; the status folder elsewhere.
    RepoSvg,
}

/// What clicking a repo opens.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RepoClick {
    /// Its folder in Explorer.
    #[default]
    Folder,
    /// Its GitHub page in the browser; the folder for a repo not on GitHub.
    Github,
}

/// The order of the repos in the panel (within its unsynced and synced
/// groups) and of the big view's columns. GitHub-only repos follow it too,
/// after the cloned ones.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RepoSort {
    #[default]
    Name,
    /// Worst first: error, diverged, behind, ahead, dirty, no upstream.
    Status,
    /// Newest commit on any branch first.
    LastCommit,
    /// Where HEAD moved last first: the repo you last worked in.
    LastWorked,
    /// Most recently updated pull request first.
    LastPullRequest,
    /// Most pull requests needing you, then most open ones, first.
    OpenPullRequests,
    /// Most hanging branches first.
    HangingBranches,
}

/// What the number on the tray icon and the corner badge counts. Their
/// colour always follows sync: red while any repo is unsynced, else green.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum BadgeNumber {
    /// Repos not in sync: dirty, ahead, behind, no upstream or erroring.
    #[default]
    Unsynced,
    /// Repos with uncommitted changes.
    Dirty,
    /// Repos with commits to push.
    Ahead,
    /// Repos with commits to pull.
    Behind,
    /// Open pull requests, in the cloned repos and the GitHub-only ones.
    PullRequests,
    /// Open pull requests that need something from you: a review asked of
    /// you, failing checks, conflicts or requested changes.
    PullRequestsForYou,
    /// Open pull requests whose review is asked of you.
    ReviewRequests,
    /// The repos in one of the categories, by its place in the list.
    Category(u8),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct OverlayConfig {
    pub enabled: bool,
    pub corner: Corner,
    /// Diameter in logical px.
    pub size: f32,
    /// Distance from the work-area edges in logical px.
    pub margin: f32,
    /// Where the badge was dragged to: logical px from the left or right
    /// edge of the work area that `corner` names. Unset is `margin`; picking
    /// a corner from the menu unsets both.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub offset_x: Option<f32>,
    /// Like `offset_x`, from the top or bottom edge.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub offset_y: Option<f32>,
    pub hide_when_synced: bool,
    pub hide_in_fullscreen: bool,
    /// Its corners' radius in logical px; unset, half its size: a disc.
    /// Grown into the floating view it keeps this radius.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub radius: Option<f32>,
    /// Grown into the floating view (a right click on it), which it comes
    /// back as after a restart.
    pub grown: bool,
}

/// The floating view the badge grows into: a row per repo, its icon and
/// its tree, always on top.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FloatConfig {
    /// The repos pinned to it, by name as gitstat shows them, in the
    /// order they are listed.
    pub pinned: Vec<String>,
    /// Repos taken out of it, by name: each stays out until something
    /// new happens in it after `taken_out` says it went.
    pub hidden: Vec<String>,
    /// When each repo was taken out, Unix seconds, by name. One in
    /// `hidden` without a time (from before) stays out for good.
    pub taken_out: BTreeMap<String, i64>,
    /// The order its rows were put in by hand, by name: the repos named
    /// here come first, in this order, then the rest.
    pub order: Vec<String>,
    /// A repo something new happened in (what the `on_` switches pick)
    /// within this many days is listed after the pinned ones; 0 lists
    /// the pinned ones alone.
    pub recent_days: f64,
    /// What brings a repo in: a commit on any branch or a checkout, a
    /// new branch, a new pull request, files starting to change.
    pub on_commit: bool,
    pub on_branch: bool,
    pub on_pr: bool,
    pub on_changes: bool,
    /// When each of those last happened in a repo, by name, for those
    /// git doesn't keep a time of.
    pub events: BTreeMap<String, FloatEvents>,
    /// Its width in logical px.
    pub width: f32,
    /// How solid its background is, 0.2 to 1.
    pub opacity: f32,
    /// The health bar along its top.
    pub health: bool,
    /// The open pull requests along its bottom.
    pub prs: bool,
    /// A commit's card when the mouse rests on its dot.
    pub cards: bool,
    /// Its own order for its rows, before any put in by hand; `None`
    /// keeps the order they come in (pinned, categories, latest).
    pub sort: Option<RepoSort>,
    /// That order turned round: the latest at the bottom.
    pub reverse: bool,
}

/// When something new last happened in a repo, of the kinds git keeps no
/// time of, Unix seconds; 0 for never.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct FloatEvents {
    pub branch: i64,
    pub pr: i64,
    pub changes: i64,
}

/// A kind of thing that happens in a repo and brings it into the
/// floating view.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FloatEvent {
    Branch,
    Pr,
    Changes,
}

impl FloatConfig {
    /// Notes that `what` happened in the repo listed as `name` at `at`.
    pub fn note(&mut self, name: &str, what: FloatEvent, at: i64) {
        let key = self
            .events
            .keys()
            .find(|k| same_name(k, name))
            .cloned()
            .unwrap_or_else(|| name.to_string());
        let e = self.events.entry(key).or_default();
        let slot = match what {
            FloatEvent::Branch => &mut e.branch,
            FloatEvent::Pr => &mut e.pr,
            FloatEvent::Changes => &mut e.changes,
        };
        *slot = (*slot).max(at);
    }

    /// The last time something that brings it in happened in the repo
    /// listed as `name`, with `worked` its newest commit or checkout.
    pub fn last_event(&self, name: &str, worked: i64) -> i64 {
        let e = self
            .events
            .iter()
            .find(|(k, _)| same_name(k, name))
            .map(|(_, e)| *e)
            .unwrap_or_default();
        [
            (self.on_commit, worked),
            (self.on_branch, e.branch),
            (self.on_pr, e.pr),
            (self.on_changes, e.changes),
        ]
        .into_iter()
        .filter(|(on, _)| *on)
        .map(|(_, t)| t)
        .max()
        .unwrap_or(0)
    }
}

impl Default for FloatConfig {
    fn default() -> Self {
        Self {
            pinned: Vec::new(),
            hidden: Vec::new(),
            taken_out: BTreeMap::new(),
            order: Vec::new(),
            recent_days: 3.0,
            on_commit: true,
            on_branch: true,
            on_pr: true,
            on_changes: true,
            events: BTreeMap::new(),
            width: 220.0,
            opacity: 1.0,
            health: true,
            prs: true,
            cards: true,
            sort: None,
            reverse: false,
        }
    }
}

impl Default for OverlayConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            corner: Corner::default(),
            size: 44.0,
            margin: 16.0,
            offset_x: None,
            offset_y: None,
            hide_when_synced: false,
            hide_in_fullscreen: true,
            radius: None,
            grown: false,
        }
    }
}

/// What becomes of one of the config's folders: see [`Config::folders`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Folder {
    Watched(PathBuf),
    /// A blank entry of `more_paths`.
    Blank,
    /// The same as, inside, or holding this earlier folder, which already
    /// covers it.
    Overlaps(PathBuf),
}

/// The panel's width, logical px, until it is dragged wider or narrower.
pub const PANEL_WIDTH: f32 = 480.0;
/// The panel's label column (icon, name, checkout and status), logical px,
/// until its handle is dragged.
pub const PANEL_LABEL: f32 = 168.0;

/// `PartialEq` lets the app ignore reloads of its own writes.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// The folder to look for repos in.
    pub path: String,
    /// More folders to look for repos in, each down to `depth` like `path`.
    pub more_paths: Vec<String>,
    /// How many folder levels below `path` to look for repos; 1 is its
    /// direct subfolders. See [`Config::depth`].
    pub depth: i64,
    pub interval_minutes: f64,
    /// Event-driven local status; false checks on the interval only.
    pub watch: bool,
    /// Tray left-click opens the flyout panel.
    pub panel: bool,
    /// The normal status window is available.
    pub window: bool,
    pub overlay: OverlayConfig,
    /// The floating view the badge grows into.
    pub float: FloatConfig,
    /// desktop.ini status icons on the repo folders.
    pub folder_icons: bool,
    /// What those icons are drawn from; only matters with `folder_icons`.
    pub folder_icon_mode: FolderIconMode,
    /// Open pull requests from GitHub in the panel, read through the `gh`
    /// CLI every interval.
    pub github_prs: bool,
    /// The signed-in GitHub account's repos (and its organisations') that
    /// aren't cloned under `path`, read through the `gh` CLI every interval.
    pub github_repos: bool,
    /// What clicking a repo opens: its folder or its GitHub page.
    pub repo_click: RepoClick,
    /// What the number on the tray icon and the corner badge counts.
    pub badge_number: BadgeNumber,
    /// The order of the repos in the panel and the big view.
    pub sort: RepoSort,
    /// The big view's columns scroll together, row for row, like the
    /// panel's strips, with thin lines between the rows.
    pub scroll_together: bool,
    /// Opening the window from the panel turns the panel into it: the
    /// words fade, each repo's tree turns from its strip to its column,
    /// and the words come back. Off, the window just opens.
    pub flip_animation: bool,
    /// How long the panel takes to slide in from the taskbar, in ms; 0
    /// shows it at once.
    pub panel_slide_ms: u32,
    /// The panel's width, logical px: dragged wider at its inner edge, for
    /// longer strips and rows opened into their chronology.
    pub panel_width: f32,
    /// The panel's label column's width, logical px: dragged at its edge
    /// beside the trees.
    pub panel_label: f32,
    /// How long the flip between the panel and the window takes, in ms.
    pub flip_ms: u32,
    /// For checking the flip and the panel's slide: each saves every frame
    /// of the screen under it, and a few after, as numbered PNGs, into
    /// [`Config::frames_folder`]. Settings › Diagnostics. Recording slows
    /// the animations it records.
    pub record_frames: bool,
    /// Where `record_frames` saves them; empty is `frames` in gitstat's
    /// data folder.
    pub flip_frames: String,
    /// Which sections of the repo list are folded, in the panel and the
    /// big window alike.
    pub folds: Folds,
    /// The categories the cloned repos are sorted into; empty for the
    /// two there were before them (see [`Config::categories`]).
    pub categories: Vec<Category>,
    /// Repos gitstat leaves out entirely, by name as gitstat shows it
    /// (`dev\gitstat\build\src`, or `owner/name` for one only on GitHub).
    /// `*` matches any run of characters, `/` and `\` are the same, and
    /// case doesn't matter.
    pub ignore: Vec<String>,
    /// Windows notifications, each kind off until turned on.
    pub notify: NotifyConfig,
}

/// Which changes pop up a Windows notification.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct NotifyConfig {
    /// A pull request asks for your review.
    pub review_requested: bool,
    /// An open pull request's checks fail.
    pub checks_failed: bool,
    /// A fetch finds a repo behind its remote.
    pub behind: bool,
    /// A pull request is opened.
    pub new_pr: bool,
    /// A fetch brings in a branch that wasn't there.
    pub new_branch: bool,
    /// A fetch brings in commits on a remote branch.
    pub new_commits: bool,
}

/// The sections the panel lists, and the big window shows as groups of
/// columns (the pull requests as the list under them).
#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Section {
    /// One of the categories the cloned repos are sorted into, by its
    /// place in the list.
    Category(u8),
    PullRequests,
    /// The GitHub repos with no clone here.
    GithubOnly,
}

/// Each section folded (true) or open. The categories keep their own;
/// `needs_you` and `synced` are from before them, and fold the two
/// categories they become until those are changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Folds {
    pub needs_you: bool,
    pub synced: bool,
    pub pull_requests: bool,
    pub github_only: bool,
}

impl Default for Folds {
    fn default() -> Self {
        Self {
            needs_you: false,
            synced: true,
            pull_requests: false,
            github_only: true,
        }
    }
}

/// What a category picks a repo by.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Filter {
    /// Dirty, ahead, behind, no upstream, erroring or mid-operation.
    Unsynced,
    /// All in sync.
    Synced,
    /// Uncommitted changes.
    Dirty,
    /// Commits to push, on its branch or another.
    Ahead,
    /// Commits to pull.
    Behind,
    /// Its branch tracks nothing.
    NoUpstream,
    /// Its status or its fetch failed.
    Erroring,
    /// On another branch than its default one, or on no branch.
    OffTrunk,
    /// Work kept in stashes.
    Stashes,
    /// Open pull requests.
    PullRequests,
    /// Pull requests that need you: a review asked of you, failing
    /// checks, conflicts or requested changes.
    PullRequestsForYou,
    /// A review asked of you.
    ReviewRequests,
    /// Worked on or committed to within the category's `days`.
    Active,
    /// Nothing committed for longer than the category's `days`.
    Quiet,
}

/// Every filter, in the order Settings offers them, with its words.
#[cfg_attr(not(windows), allow(dead_code))]
pub const FILTERS: [(Filter, &str); 14] = [
    (Filter::Unsynced, "Unsynced"),
    (Filter::Synced, "Synced"),
    (Filter::Dirty, "Uncommitted changes"),
    (Filter::Ahead, "To push"),
    (Filter::Behind, "To pull"),
    (Filter::NoUpstream, "No upstream"),
    (Filter::Erroring, "Erroring"),
    (Filter::OffTrunk, "Off the default branch"),
    (Filter::Stashes, "Stashes"),
    (Filter::PullRequests, "Open pull requests"),
    (Filter::PullRequestsForYou, "Pull requests needing you"),
    (Filter::ReviewRequests, "Reviews asked of you"),
    (Filter::Active, "Active lately"),
    (Filter::Quiet, "Quiet for a while"),
];

/// A category's colour: its heading's words, its wash and its spine.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Tone {
    Red,
    Amber,
    Green,
    #[default]
    Blue,
    Purple,
    Grey,
}

/// Every tone, in the order Settings offers them.
#[cfg_attr(not(windows), allow(dead_code))]
pub const TONES: [(Tone, &str); 6] = [
    (Tone::Red, "Red"),
    (Tone::Amber, "Amber"),
    (Tone::Green, "Green"),
    (Tone::Blue, "Blue"),
    (Tone::Purple, "Purple"),
    (Tone::Grey, "Grey"),
];

/// A group of the cloned repos with one collapse bar: those its filters
/// pick. Each repo is in the first category that picks it, top to
/// bottom; one with no filter picks every repo left.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Category {
    pub label: String,
    pub filters: Vec<Filter>,
    /// A repo must pass every filter, rather than any one of them.
    pub all: bool,
    pub tone: Tone,
    /// How many days `active` and `quiet` look back.
    pub days: f64,
    pub folded: bool,
    /// Shown in the panel, and in the big window.
    pub panel: bool,
    pub window: bool,
    /// Its repos are in the floating view, after the pinned ones.
    pub float: bool,
    /// Its own order for its repos; `None` keeps the panel's.
    pub sort: Option<RepoSort>,
    /// That order turned round: the latest at the bottom.
    pub reverse: bool,
}

impl Default for Category {
    fn default() -> Self {
        Self {
            label: "New category".into(),
            filters: Vec::new(),
            all: false,
            tone: Tone::Blue,
            days: 7.0,
            folded: false,
            panel: true,
            window: true,
            float: false,
            sort: None,
            reverse: false,
        }
    }
}

impl Category {
    /// What there was before categories: the repos that need you, then
    /// the synced ones, folded as `folds` says.
    pub fn defaults(folds: &Folds) -> Vec<Category> {
        vec![
            Category {
                label: "need you".into(),
                filters: vec![Filter::Unsynced],
                tone: Tone::Red,
                folded: folds.needs_you,
                ..Default::default()
            },
            Category {
                label: "synced".into(),
                filters: Vec::new(),
                tone: Tone::Green,
                folded: folds.synced,
                ..Default::default()
            },
        ]
    }

    /// The mark before its heading's count.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn glyph(&self) -> &'static str {
        match self.tone {
            Tone::Red => "●",
            Tone::Amber => "▲",
            Tone::Green => "✓",
            Tone::Blue | Tone::Purple => "◆",
            Tone::Grey => "○",
        }
    }
}

impl Config {
    /// The categories the cloned repos are sorted into: the configured
    /// ones, or the two there were before categories.
    pub fn categories(&self) -> Vec<Category> {
        if self.categories.is_empty() {
            Category::defaults(&self.folds)
        } else {
            self.categories.clone()
        }
    }

    /// The categories to change: from here on config.json keeps them.
    pub fn categories_mut(&mut self) -> &mut Vec<Category> {
        if self.categories.is_empty() {
            self.categories = Category::defaults(&self.folds);
        }
        &mut self.categories
    }

    /// Whether `section` is folded, in the panel and the big window alike.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn folded(&self, section: Section) -> bool {
        match section {
            Section::Category(i) => self.categories().get(i as usize).is_some_and(|c| c.folded),
            Section::PullRequests => self.folds.pull_requests,
            Section::GithubOnly => self.folds.github_only,
        }
    }

    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn toggle_fold(&mut self, section: Section) {
        match section {
            Section::Category(i) => {
                if let Some(c) = self.categories_mut().get_mut(i as usize) {
                    c.folded = !c.folded;
                }
            }
            Section::PullRequests => self.folds.pull_requests = !self.folds.pull_requests,
            Section::GithubOnly => self.folds.github_only = !self.folds.github_only,
        }
    }
}

impl Default for Config {
    fn default() -> Self {
        Self {
            path: "~/dev".into(),
            more_paths: Vec::new(),
            depth: DEFAULT_DEPTH as i64,
            interval_minutes: 5.0,
            watch: true,
            panel: true,
            window: true,
            overlay: OverlayConfig::default(),
            float: FloatConfig::default(),
            folder_icons: false,
            folder_icon_mode: FolderIconMode::default(),
            github_prs: true,
            github_repos: true,
            repo_click: RepoClick::default(),
            badge_number: BadgeNumber::default(),
            sort: RepoSort::default(),
            scroll_together: true,
            flip_animation: true,
            panel_slide_ms: 150,
            panel_width: PANEL_WIDTH,
            panel_label: PANEL_LABEL,
            flip_ms: 560,
            record_frames: false,
            flip_frames: String::new(),
            folds: Folds::default(),
            categories: Vec::new(),
            ignore: Vec::new(),
            notify: NotifyConfig::default(),
        }
    }
}

/// What a click on the tray icon or the overlay opens.
#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClickAction {
    Panel,
    Window,
    Menu,
}

impl Config {
    /// Where frame recordings go (`record_frames`).
    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn frames_folder(&self) -> PathBuf {
        match self.flip_frames.trim() {
            "" => data_dir().join("frames"),
            f => PathBuf::from(f),
        }
    }

    /// Whether the repo named `name` is on the `ignore` list.
    pub fn is_ignored(&self, name: &str) -> bool {
        self.ignore.iter().any(|pattern| glob_match(pattern, name))
    }

    /// Reads `file`, or creates it with defaults when it doesn't exist. A new
    /// config watches the folder that holds gitstat's own folder, so dropping
    /// gitstat into `D:\dev\gitstat` watches `D:\dev`.
    pub fn load_or_create(file: &Path) -> Result<Self, String> {
        match std::fs::read_to_string(file) {
            Ok(text) => serde_json::from_str(&text).map_err(|e| format!("{}: {e}", file.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let mut config = Config::default();
                if let Some(grandparent) = file.parent().and_then(Path::parent) {
                    config.path = grandparent.to_string_lossy().replace('\\', "/");
                }
                let text = serde_json::to_string_pretty(&config).unwrap_or_default();
                // Not being able to write it is fine; the defaults still work.
                let _ = std::fs::write(file, text + "\n");
                Ok(config)
            }
            Err(e) => Err(format!("{}: {e}", file.display())),
        }
    }

    /// `path` with `~` and `%VAR%` / `$VAR` expanded.
    pub fn repos_dir(&self) -> PathBuf {
        PathBuf::from(expand(&self.path))
    }

    /// Every folder to look for repos in: `path`, then `more_paths`, each
    /// expanded. Blank entries are dropped, and so is a folder that is the
    /// same as, inside, or around one already listed, so no repo is listed
    /// twice.
    pub fn roots(&self) -> Vec<PathBuf> {
        self.folders()
            .into_iter()
            .filter_map(|f| match f {
                Folder::Watched(dir) => Some(dir),
                _ => None,
            })
            .collect()
    }

    /// `path` then each of `more_paths`, and what becomes of it: watched,
    /// blank, or left out because it is, holds or sits in an earlier one.
    pub fn folders(&self) -> Vec<Folder> {
        let mut out = Vec::new();
        let mut keys: Vec<(String, PathBuf)> = Vec::new();
        let candidates =
            std::iter::once(self.path.as_str()).chain(self.more_paths.iter().map(String::as_str));
        for (i, raw) in candidates.enumerate() {
            // `path` always counts, even blank, as it always has.
            if i > 0 && raw.trim().is_empty() {
                out.push(Folder::Blank);
                continue;
            }
            let dir = if i == 0 {
                self.repos_dir()
            } else {
                PathBuf::from(expand(raw.trim()))
            };
            let key = path_key(&dir);
            let overlap = keys.iter().find(|(k, _)| {
                k == &key || key.starts_with(&format!("{k}/")) || k.starts_with(&format!("{key}/"))
            });
            match overlap {
                Some((_, earlier)) => out.push(Folder::Overlaps(earlier.clone())),
                None => {
                    keys.push((key, dir.clone()));
                    out.push(Folder::Watched(dir));
                }
            }
        }
        out
    }

    /// The folder at `slot` in [`Config::roots`].
    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn root(&self, slot: usize) -> Option<PathBuf> {
        self.roots().into_iter().nth(slot)
    }

    /// What repo names under `root` are relative to: `root` itself when it
    /// is the only folder, else the folder above it, so names start with
    /// their folder (`dev\gitstat`, `work\api`) and can't clash.
    pub fn name_base(&self, root: &Path) -> PathBuf {
        if self.roots().len() > 1
            && let Some(parent) = root.parent()
            && !parent.as_os_str().is_empty()
        {
            return parent.to_path_buf();
        }
        root.to_path_buf()
    }

    /// `depth`, 1 to [`MAX_DEPTH`].
    pub fn depth(&self) -> usize {
        self.depth.clamp(1, MAX_DEPTH as i64) as usize
    }

    /// The fetch sweep period; the Linux binary only runs `--once`.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn interval(&self) -> std::time::Duration {
        std::time::Duration::from_secs_f64(clamp_minutes(self.interval_minutes) * 60.0)
    }
}

/// Settings only the tray app reads; `--once` (the whole Linux binary) never does.
#[cfg_attr(not(windows), allow(dead_code))]
impl Config {
    /// Writes `file` through a temp file and a rename, so a crash never
    /// leaves half a config. Refuses to overwrite a file that doesn't parse:
    /// that is a hand edit in progress.
    pub fn save(&self, file: &Path) -> Result<(), String> {
        match std::fs::read_to_string(file) {
            Ok(text) => {
                if let Err(e) = serde_json::from_str::<Config>(&text) {
                    return Err(format!("{}: {e}; not overwriting it", file.display()));
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            // Locked or unreadable: we can't tell whether it holds an edit, so leave it.
            Err(e) => return Err(format!("{}: {e}", file.display())),
        }
        let text = serde_json::to_string_pretty(&self.finite()).map_err(|e| e.to_string())? + "\n";
        let tmp = file.with_extension("json.tmp");
        std::fs::write(&tmp, text).map_err(|e| format!("{}: {e}", tmp.display()))?;
        std::fs::rename(&tmp, file).map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            format!("{}: {e}", file.display())
        })
    }

    /// A copy whose floats are all finite. A hand-edited `1e39` reads as an
    /// infinite f32, which JSON writes as `null`, a file that won't load.
    fn finite(&self) -> Config {
        let mut c = self.clone();
        let defaults = (Config::default(), OverlayConfig::default());
        if !c.interval_minutes.is_finite() {
            c.interval_minutes = defaults.0.interval_minutes;
        }
        if !c.overlay.size.is_finite() {
            c.overlay.size = defaults.1.size;
        }
        if !c.overlay.margin.is_finite() {
            c.overlay.margin = defaults.1.margin;
        }
        c.overlay.offset_x = c.overlay.offset_x.filter(|v| v.is_finite());
        c.overlay.offset_y = c.overlay.offset_y.filter(|v| v.is_finite());
        c
    }

    /// Writes `file` like [`save`](Self::save), but only while `file` still
    /// holds `base` (what the app last read or wrote): a hand edit the app
    /// hasn't reloaded yet is never overwritten. The reload that follows
    /// brings the edit in.
    pub fn save_over(&self, file: &Path, base: &Config) -> Result<(), String> {
        if let Ok(text) = std::fs::read_to_string(file)
            && let Ok(on_disk) = serde_json::from_str::<Config>(&text)
            && on_disk != *base
            && on_disk != *self
        {
            return Err(format!(
                "{} was changed outside gitstat; not overwriting it",
                file.display()
            ));
        }
        self.save(file)?;
        self.remember_good(file);
        Ok(())
    }

    /// Keeps a copy of a config that loaded or saved cleanly beside `file`,
    /// so a start with a broken `file` runs on it instead of the defaults.
    /// Best effort.
    pub fn remember_good(&self, file: &Path) {
        let Ok(text) = serde_json::to_string_pretty(self) else {
            return;
        };
        let text = text + "\n";
        let good = last_good_file(file);
        if std::fs::read_to_string(&good).is_ok_and(|old| old == text) {
            return;
        }
        let tmp = good.with_extension("tmp");
        if std::fs::write(&tmp, text).is_ok() && std::fs::rename(&tmp, &good).is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
    }

    /// The copy [`remember_good`](Self::remember_good) kept for `file`.
    pub fn last_good(file: &Path) -> Option<Config> {
        let text = std::fs::read_to_string(last_good_file(file)).ok()?;
        serde_json::from_str(&text).ok()
    }

    /// The panel, else the window, else the menu, so a click always does something.
    pub fn left_click(&self) -> ClickAction {
        if self.panel {
            ClickAction::Panel
        } else if self.window {
            ClickAction::Window
        } else {
            ClickAction::Menu
        }
    }

    /// Like `left_click`, but the overlay has no menu to fall back to.
    pub fn overlay_click(&self) -> Option<ClickAction> {
        match self.left_click() {
            ClickAction::Menu => None,
            action => Some(action),
        }
    }

    pub fn overlay_size(&self) -> f32 {
        clamp_f32(
            self.overlay.size,
            24.0,
            128.0,
            OverlayConfig::default().size,
        )
    }

    /// The badge's corners' radius, logical px: at most half its size,
    /// which makes it a disc.
    pub fn overlay_radius(&self) -> f32 {
        let half = self.overlay_size() / 2.0;
        match self.overlay.radius {
            Some(r) if r.is_finite() => r.clamp(0.0, half),
            _ => half,
        }
    }

    /// The floating view's width, logical px, never narrower than the
    /// badge it grows from.
    pub fn float_width(&self) -> f32 {
        clamp_f32(
            self.float.width,
            FLOAT_MIN_WIDTH,
            FLOAT_MAX_WIDTH,
            FloatConfig::default().width,
        )
        .max(self.overlay_size())
    }

    pub fn float_opacity(&self) -> f32 {
        clamp_f32(self.float.opacity, 0.2, 1.0, 1.0)
    }

    /// How long ago a repo may have been worked on to be listed in the
    /// floating view unpinned, in seconds; none when that is off.
    pub fn float_recent_secs(&self) -> Option<i64> {
        let days = self.float.recent_days;
        (days.is_finite() && days > 0.0).then(|| (days.min(3650.0) * 86_400.0) as i64)
    }

    pub fn overlay_margin(&self) -> f32 {
        clamp_f32(
            self.overlay.margin,
            0.0,
            200.0,
            OverlayConfig::default().margin,
        )
    }

    /// The badge's distance (x, y) in logical px from its corner's two
    /// edges: where it was dragged, else the margin. Negative is 0; layout
    /// keeps a too-large offset on the work area.
    pub fn overlay_offset(&self) -> (f32, f32) {
        let margin = self.overlay_margin();
        let offset = |v: Option<f32>| v.map_or(margin, |v| clamp_f32(v, 0.0, 100_000.0, margin));
        (offset(self.overlay.offset_x), offset(self.overlay.offset_y))
    }
}

/// Whether two repo names are the same repo's: case and the slash's
/// direction don't matter.
pub fn same_name(a: &str, b: &str) -> bool {
    let fold = |c: char| {
        if c == '\\' {
            '/'
        } else {
            c.to_ascii_lowercase()
        }
    };
    a.chars().map(fold).eq(b.chars().map(fold))
}

fn clamp_f32(value: f32, min: f32, max: f32, default: f32) -> f32 {
    if value.is_nan() {
        default
    } else {
        value.clamp(min, max)
    }
}

/// 1 minute to 1 day; NaN and junk fall back to the default.
#[cfg_attr(not(windows), allow(dead_code))]
fn clamp_minutes(minutes: f64) -> f64 {
    if minutes.is_finite() {
        minutes.clamp(1.0, 1440.0)
    } else {
        Config::default().interval_minutes
    }
}

/// `config.json` -> `config.last-good.json`, beside it.
#[cfg_attr(not(windows), allow(dead_code))]
fn last_good_file(file: &Path) -> PathBuf {
    file.with_extension("last-good.json")
}

/// Default location: `config.json` beside the executable.
pub fn default_file() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|dir| dir.join(FILE_NAME)))
        .unwrap_or_else(|| PathBuf::from(FILE_NAME))
}

/// Where generated icons and the folder-icon ledger live: `%LOCALAPPDATA%\gitstat`.
/// Never the exe dir, which usually sits inside the watched root.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn data_dir() -> PathBuf {
    data_dir_in(std::env::var_os("LOCALAPPDATA"))
}

fn data_dir_in(local_app_data: Option<std::ffi::OsString>) -> PathBuf {
    local_app_data
        .filter(|dir| !dir.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("gitstat")
}

fn home() -> Option<String> {
    std::env::var("USERPROFILE")
        .or_else(|_| std::env::var("HOME"))
        .ok()
}

/// A folder's spelling for comparing: forward slashes, no trailing slash,
/// and case-folded on Windows, where paths ignore case.
fn path_key(dir: &Path) -> String {
    let key = dir.to_string_lossy().replace('\\', "/");
    let key = key.trim_end_matches('/').to_string();
    if cfg!(windows) {
        key.to_lowercase()
    } else {
        key
    }
}

fn expand(path: &str) -> String {
    let mut out = String::new();
    let mut rest = path;
    if (rest == "~" || rest.starts_with("~/") || rest.starts_with("~\\"))
        && let Some(home) = home()
    {
        out.push_str(&home);
        rest = &rest[1..];
    }
    while let Some(start) = rest.find(['%', '$']) {
        out.push_str(&rest[..start]);
        let sigil = rest.as_bytes()[start];
        let after = &rest[start + 1..];
        let (name, tail) = if sigil == b'%' {
            match after.find('%') {
                Some(end) => (&after[..end], &after[end + 1..]),
                None => ("", after),
            }
        } else {
            let end = after
                .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                .unwrap_or(after.len());
            (&after[..end], &after[end..])
        };
        match std::env::var(name) {
            Ok(value) if !name.is_empty() => out.push_str(&value),
            _ => out.push_str(&rest[start..rest.len() - tail.len()]),
        }
        rest = tail;
    }
    out.push_str(rest);
    out
}

/// `name` against `pattern`, where `*` is any run of characters, `?` one
/// character, `/` and `\` match each other, and case is ignored.
pub fn glob_match(pattern: &str, name: &str) -> bool {
    let norm = |s: &str| -> Vec<char> {
        s.trim()
            .chars()
            .map(|c| if c == '\\' { '/' } else { c })
            .flat_map(char::to_lowercase)
            .collect()
    };
    let (p, n) = (norm(pattern), norm(name));
    let p: &[char] = p.strip_suffix(&['/']).unwrap_or(&p);
    if p.is_empty() {
        return false;
    }
    // Greedy with backtracking to the last star.
    let (mut pi, mut ni) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while ni < n.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == n[ni]) {
            pi += 1;
            ni += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some((pi, ni));
            pi += 1;
        } else if let Some((sp, sn)) = star {
            pi = sp + 1;
            ni = sn + 1;
            star = Some((sp, sn + 1));
        } else {
            return false;
        }
    }
    p[pi..].iter().all(|&c| c == '*')
}

#[cfg(test)]
mod tests {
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
}
