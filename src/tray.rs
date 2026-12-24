//! The notification-area icon and its right-click menu. The menu holds only
//! what's used day to day; every option lives in the settings window
//! (settings.rs).

use crate::config::{
    BadgeNumber, ClickAction, Config, Corner, FolderIconMode, RepoClick, RepoSort,
};
use crate::git::RepoStatus;
use crate::icon::{self, Badge};
use crate::layout;
use crate::settings::Setting;
use crate::state::Input;
use crate::win;
use futures::channel::mpsc::UnboundedSender;
use std::cell::Cell;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

/// Routes tray clicks and menu picks into the UI loop's channel. Call it once,
/// before `Tray::new`: the handlers live in a `OnceCell`, and events sent
/// before it is set go to tray-icon's own channel instead.
///
/// The handlers run inside the tray window's WndProc, where a panic would
/// unwind into Windows, so their bodies are caught.
pub fn install_handlers(tx: UnboundedSender<Input>) {
    let tray_tx = tx.clone();
    TrayIconEvent::set_event_handler(Some(move |event: TrayIconEvent| {
        // Hover events would wake the UI loop for nothing.
        if matches!(
            event,
            TrayIconEvent::Click { .. } | TrayIconEvent::DoubleClick { .. }
        ) {
            let _ = catch_unwind(AssertUnwindSafe(|| {
                let _ = tray_tx.unbounded_send(Input::Tray(event));
            }));
        }
    }));
    MenuEvent::set_event_handler(Some(move |event: MenuEvent| {
        let _ = catch_unwind(AssertUnwindSafe(|| {
            let _ = tx.unbounded_send(Input::Menu(event));
        }));
    }));
}

/// Something the user did in the tray, the panel or the settings window.
#[derive(Clone, Debug, PartialEq)]
pub enum TrayAction {
    /// A left click, with the icon's rect in physical px.
    LeftClick(Option<layout::Rect>),
    DoubleClick,
    OpenPanel,
    ShowWindow,
    Refresh,
    OpenRepo(PathBuf),
    EditConfig,
    Toggle(Setting),
    SetCorner(Corner),
    SetFolderIconMode(FolderIconMode),
    SetRepoClick(RepoClick),
    SetBadgeNumber(BadgeNumber),
    SetSort(RepoSort),
    /// How long the panel slides in for, in ms; 0 for no slide.
    SetPanelSlide(u32),
    SetFlipSpeed(u32),
    /// The badge's corners' radius, logical px; half its side or more
    /// makes it a disc.
    SetOverlayRadius(f32),
    /// How solid the floating view's background is, 0.2 to 1.
    SetFloatOpacity(f32),
    /// Repos worked on in this many days are in the floating view; 0 for
    /// the pinned ones alone.
    SetFloatRecent(f64),
    /// The floating view's own order, and whether it is turned round.
    SetFloatSort(Option<RepoSort>, bool),
    /// The panel was dragged to this width, logical px.
    SetPanelWidth(f32),
    /// The panel's label column was dragged to this width, logical px.
    SetPanelLabel(f32),

    /// Folds or opens a section of the repo list, in the panel and big
    /// mode both.
    Fold(crate::config::Section),
    /// The categories, as Settings changed them, and which of the ones
    /// before each was (`None` for a new one).
    SetCategories(Vec<crate::config::Category>, Vec<Option<usize>>),
    SetAutostart(bool),
    /// How often to fetch, in minutes.
    SetInterval(f64),
    /// How many folder levels to look for repos in.
    SetDepth(i64),
    /// The folders to look for repos in: `path`, then `more_paths`.
    SetFolders(String, Vec<String>),
    OpenSettings,
    /// A pick from a repo's right-click menu.
    RepoMenu(crate::repo_menu::RepoAction, crate::repo_menu::Target),
    /// A pick from another right-click menu: a row's in flight, or the day's.
    Pick(crate::repo_menu::Pick),
    Quit,
}

/// The menu is built once and changed in place. Replacing it with
/// `set_menu` while it's open would destroy the menu the user is looking at.
pub struct Tray {
    icon: TrayIcon,
    badge: Badge,
    /// The pixel size `badge` was drawn at: the tray's small-icon size.
    icon_size: u32,
    tooltip: String,
    menu: Menu,
    summary: MenuItem,
    /// One item per repo, inserted after `summary` and its separator.
    repos: Vec<(MenuItem, PathBuf, String)>,
    no_repos: MenuItem,
    open_panel: MenuItem,
    open_window: MenuItem,
    /// Whether `open_panel` and `open_window` are in the menu right now.
    panel_shown: Cell<bool>,
    window_shown: Cell<bool>,
    /// A double click was just mapped: the button's release that follows
    /// it is part of it, not a click of its own.
    after_double: Cell<bool>,
    refresh: MenuItem,
    settings: MenuItem,
    quit: MenuItem,
}

/// What the tray needs to know to redraw itself.
pub struct TraySnapshot<'a> {
    pub statuses: &'a [RepoStatus],
    pub checking: bool,
    pub has_result: bool,
    pub problem: Option<&'a str>,
    /// A discovery cap cut the repo list short.
    pub incomplete: bool,
}

/// Menu positions: summary, separator, then the repo items.
const FIRST_REPO: usize = 2;

impl Tray {
    /// Starts with the default config's check marks; `sync_settings` puts in
    /// the real ones.
    pub fn new() -> Result<Self, String> {
        let defaults = Config::default();
        let menu = Menu::new();
        let summary = MenuItem::new("gitstat: checking…", false, None);
        let no_repos = MenuItem::new("Checking repos…", false, None);
        let open_panel = MenuItem::new("Open status panel", true, None);
        let open_window = MenuItem::new("Open status window", true, None);
        let refresh = MenuItem::new("Checking…", false, None);
        let settings = MenuItem::new("Settings…", true, None);
        let quit = MenuItem::new("Quit", true, None);
        menu.append_items(&[
            &summary,
            &PredefinedMenuItem::separator(),
            &no_repos,
            &PredefinedMenuItem::separator(),
            &open_panel,
            &open_window,
            &refresh,
            &PredefinedMenuItem::separator(),
            &settings,
            &quit,
        ])
        .map_err(|e| e.to_string())?;

        let icon_size = win::tray_icon_size();
        let icon = TrayIconBuilder::new()
            .with_tooltip("gitstat: checking…")
            .with_icon(make_icon(Badge::Checking, icon_size)?)
            .with_menu(Box::new(menu.clone()))
            .with_menu_on_left_click(false)
            .build()
            .map_err(|e| e.to_string())?;
        let tray = Self {
            icon,
            badge: Badge::Checking,
            icon_size,
            tooltip: String::new(),
            menu,
            summary,
            repos: Vec::new(),
            no_repos,
            open_panel,
            open_window,
            panel_shown: Cell::new(true),
            window_shown: Cell::new(true),
            after_double: Cell::new(false),
            refresh,
            settings,
            quit,
        };
        tray.sync_settings(&defaults);
        Ok(tray)
    }

    /// `badge` is what the icon shows, `note` what its number counts when
    /// that isn't unsynced repos.
    pub fn update(&mut self, snap: &TraySnapshot, badge: Badge, note: Option<&str>) {
        let unsynced = snap.statuses.iter().filter(|s| !s.is_synced()).count();
        self.set_badge(badge, win::tray_icon_size());

        let summary = summary(snap, unsynced);
        let tooltip = match note {
            Some(note) => format!("gitstat: {summary} · {note}"),
            None => format!("gitstat: {summary}"),
        };
        // Windows caps tooltips at 127 characters.
        let tooltip: String = tooltip.chars().take(127).collect();
        if tooltip != self.tooltip {
            let _ = self.icon.set_tooltip(Some(&tooltip));
            self.tooltip = tooltip;
        }
        set_text(&self.summary, &summary.replace('&', "&&"));
        set_text(
            &self.refresh,
            if snap.checking {
                "Checking…"
            } else {
                "Refresh now"
            },
        );
        self.refresh.set_enabled(!snap.checking);

        // Repo items: keep the ones whose path is unchanged, so an open menu
        // only sees its labels change.
        let same_repos = self.repos.len() == snap.statuses.len()
            && self
                .repos
                .iter()
                .zip(snap.statuses)
                .all(|((_, path, _), s)| *path == s.path);
        if snap.has_result && snap.statuses.is_empty() {
            set_text(&self.no_repos, "No repos found");
        }
        // Before the first check, the ones known from the last run.
        if !same_repos && (snap.has_result || !snap.statuses.is_empty()) {
            for (item, _, _) in self.repos.drain(..) {
                let _ = self.menu.remove(&item);
            }
            let _ = self.menu.remove(&self.no_repos);
            for (i, status) in snap.statuses.iter().enumerate() {
                let item = MenuItem::new(repo_text(status), true, None);
                let _ = self.menu.insert(&item, FIRST_REPO + i);
                self.repos
                    .push((item, status.path.clone(), repo_text(status)));
            }
            if snap.statuses.is_empty() {
                let _ = self.menu.insert(&self.no_repos, FIRST_REPO);
            }
        } else {
            for ((item, _, text), status) in self.repos.iter_mut().zip(snap.statuses) {
                let new_text = repo_text(status);
                if *text != new_text {
                    item.set_text(&new_text);
                    *text = new_text;
                }
            }
        }
    }

    /// Redraws the icon at `size` px when it or the badge changed. Drawing
    /// at the tray's own size keeps Windows from scaling it, which blurs it
    /// and makes the edges jagged.
    fn set_badge(&mut self, badge: Badge, size: u32) {
        if (badge, size) != (self.badge, self.icon_size)
            && let Ok(icon) = make_icon(badge, size)
        {
            let _ = self.icon.set_icon(Some(icon));
            self.badge = badge;
            self.icon_size = size;
        }
    }

    /// Follows a DPI change of the primary monitor, which changes the
    /// tray's icon size. Two Win32 queries; cheap enough for every input.
    pub fn check_icon_size(&mut self) {
        self.set_badge(self.badge, win::tray_icon_size());
    }

    /// Turns a tray click or menu pick into what the app should do. Anything
    /// else, including clicks that aren't left clicks, gives `None`.
    pub fn map(&self, input: &Input) -> Option<TrayAction> {
        match input {
            // A click of its own starts with a press, which the end of a
            // double click hasn't: one whose release never came is over.
            Input::Tray(TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Down,
                ..
            }) => {
                self.after_double.set(false);
                None
            }
            Input::Tray(TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                rect,
                position,
                ..
            }) => {
                // Windows sends a double click as down, up, double click,
                // up: the second up would toggle the panel the double
                // click is turning into the window away again.
                if self.after_double.replace(false) {
                    return None;
                }
                Some(TrayAction::LeftClick(self.anchor(rect, position)))
            }
            Input::Tray(TrayIconEvent::DoubleClick {
                button: MouseButton::Left,
                ..
            }) => {
                self.after_double.set(true);
                Some(TrayAction::DoubleClick)
            }
            Input::Menu(event) => self.map_menu(event),
            _ => None,
        }
    }

    fn map_menu(&self, event: &MenuEvent) -> Option<TrayAction> {
        let id = &event.id;
        if id == self.open_panel.id() {
            Some(TrayAction::OpenPanel)
        } else if id == self.open_window.id() {
            Some(TrayAction::ShowWindow)
        } else if id == self.refresh.id() {
            Some(TrayAction::Refresh)
        } else if id == self.settings.id() {
            Some(TrayAction::OpenSettings)
        } else if id == self.quit.id() {
            Some(TrayAction::Quit)
        } else {
            self.repos
                .iter()
                .find(|(item, _, _)| item.id() == id)
                .map(|(_, path, _)| TrayAction::OpenRepo(path.clone()))
        }
    }

    /// The tray icon's own window, which its notifications come from.
    pub fn hwnd(&self) -> isize {
        self.icon.window_handle() as isize
    }

    /// The icon's rect in physical px, for anchoring the panel when it is
    /// opened from the menu.
    pub fn icon_rect(&self) -> Option<layout::Rect> {
        self.icon.rect().as_ref().and_then(to_layout_rect)
    }

    /// The icon's rect in physical px. tray-icon fills it in on every click
    /// it delivers, but fall back to asking again, then to the cursor.
    fn anchor(
        &self,
        rect: &tray_icon::Rect,
        position: &tray_icon::dpi::PhysicalPosition<f64>,
    ) -> Option<layout::Rect> {
        to_layout_rect(rect)
            .or_else(|| self.icon_rect())
            .or_else(|| point_rect(position.x, position.y))
    }

    /// Makes the menu match `cfg`: the open items for the panel and window
    /// that are on, and what a left click does. Cheap enough to call after
    /// every change: it only touches what differs.
    pub fn sync_settings(&self, cfg: &Config) {
        // Window first: the panel item sits just above it.
        self.show_item(&self.open_window, &self.window_shown, cfg.window, 0);
        let above = usize::from(self.window_shown.get());
        self.show_item(&self.open_panel, &self.panel_shown, cfg.panel, above);

        self.icon
            .set_show_menu_on_left_click(cfg.left_click() == ClickAction::Menu);
    }

    /// Adds or removes `item` so that it sits `above` items before Refresh.
    fn show_item(&self, item: &MenuItem, shown: &Cell<bool>, want: bool, above: usize) {
        if shown.get() == want {
            return;
        }
        let ok = if want {
            let refresh = self
                .menu
                .items()
                .iter()
                .position(|k| k.id() == self.refresh.id());
            match refresh {
                Some(i) => self.menu.insert(item, i.saturating_sub(above)).is_ok(),
                None => false,
            }
        } else {
            self.menu.remove(item).is_ok()
        };
        if ok {
            shown.set(want);
        }
    }

    /// Removes the icon from the notification area right away. Otherwise it
    /// lingers until the mouse passes over it.
    pub fn hide(&self) {
        let _ = self.icon.set_visible(false);
    }
}

/// Whether how the repos stand is known: not "all current" by the last run
/// or by what is on disk alone, until each was fetched once.
pub fn known(state: &crate::state::AppState) -> bool {
    state.has_result && (!state.provisional || state.unsynced() > 0)
}

pub fn summary(snap: &TraySnapshot, unsynced: usize) -> String {
    if let Some(problem) = snap.problem {
        return problem.to_string();
    }
    if !snap.has_result {
        return "checking…".to_string();
    }
    // "500+": the walk stopped early, so there may be more.
    let more = if snap.incomplete { "+" } else { "" };
    match (snap.statuses.len(), unsynced) {
        (0, _) if snap.incomplete => "no repos found (search stopped early)".to_string(),
        (0, _) => "no repos found".to_string(),
        (1, 0) if !snap.incomplete => "the repo is current".to_string(),
        (total, 0) => format!("all {total}{more} repos current"),
        (total, n) => format!("{n} of {total}{more} repos unsynced"),
    }
}

/// `None` for the empty rect tray-icon reports when it has none.
fn to_layout_rect(r: &tray_icon::Rect) -> Option<layout::Rect> {
    let (x, y) = (r.position.x, r.position.y);
    if r.size.width == 0 || r.size.height == 0 || !x.is_finite() || !y.is_finite() {
        return None;
    }
    let (left, top) = (x.round() as i32, y.round() as i32);
    Some(layout::Rect::new(
        left,
        top,
        left.saturating_add_unsigned(r.size.width),
        top.saturating_add_unsigned(r.size.height),
    ))
}

fn point_rect(x: f64, y: f64) -> Option<layout::Rect> {
    if !x.is_finite() || !y.is_finite() {
        return None;
    }
    let (x, y) = (x.round() as i32, y.round() as i32);
    Some(layout::Rect::new(
        x,
        y,
        x.saturating_add(1),
        y.saturating_add(1),
    ))
}

fn repo_text(status: &RepoStatus) -> String {
    // A tab right-aligns the status in Windows menus; `&` would mark a mnemonic.
    format!("{}\t{}", status.name, status.label()).replace('&', "&&")
}

fn set_text(item: &MenuItem, text: &str) {
    if item.text() != text {
        item.set_text(text);
    }
}

/// Straight RGBA, which is what `CreateIcon` (tray-icon's `from_rgba`) takes.
fn make_icon(badge: Badge, size: u32) -> Result<Icon, String> {
    Icon::from_rgba(icon::render(badge, size), size, size).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tray_icon::dpi::{PhysicalPosition, PhysicalSize};

    #[test]
    fn click_rect_converts_and_empty_is_none() {
        let r = tray_icon::Rect {
            size: PhysicalSize::new(24, 40),
            position: PhysicalPosition::new(-100.4, 1040.6),
        };
        assert_eq!(
            to_layout_rect(&r),
            Some(layout::Rect::new(-100, 1041, -76, 1081))
        );
        assert_eq!(to_layout_rect(&tray_icon::Rect::default()), None);
        assert_eq!(point_rect(f64::NAN, 0.0), None);
        assert_eq!(point_rect(5.0, 6.0), Some(layout::Rect::new(5, 6, 6, 7)));
    }

    #[test]
    fn summary_marks_a_capped_list() {
        let repo = |dirty| RepoStatus {
            has_upstream: true,
            dirty,
            ..Default::default()
        };
        let statuses = [repo(true), repo(false)];
        let snap = |statuses, incomplete| TraySnapshot {
            statuses,
            checking: false,
            has_result: true,
            problem: None,
            incomplete,
        };
        assert_eq!(summary(&snap(&statuses, true), 1), "1 of 2+ repos unsynced");
        assert_eq!(summary(&snap(&statuses, false), 1), "1 of 2 repos unsynced");
        assert_eq!(
            summary(&snap(&[], true), 0),
            "no repos found (search stopped early)"
        );
        assert_eq!(summary(&snap(&[], false), 0), "no repos found");
    }
}
