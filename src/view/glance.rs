//! One look at gitstat: from when the panel or the big window opens with
//! none open before, until the last of them closes. What it shows as new,
//! and whether that shows at all, is settled as it starts, the same in both
//! views and through a flip from one to the other.

use super::{Mode, StatusView, Ui, gliding};
use crate::config::Section;
use crate::motion::{self, STRENGTH_EPS, SWITCH, Spring};
use crate::state::{AppState, Input, unix_now};
use gpui::{App, Context, Entity, Window};
use std::cell::RefCell;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// How often what counts minutes (an age in flight) is drawn anew.
const TICK: Duration = Duration::from_secs(60);

/// A part of a view that may come in while the view is open: its room
/// opens, and then it shows.
#[derive(Clone, Copy)]
struct Coming {
    room: Spring,
    shown: Spring,
}

impl Coming {
    /// There from the start, or not.
    fn new(on: bool) -> Self {
        let at = Spring::at_rest(if on { 1.0 } else { 0.0 });
        Self {
            room: at,
            shown: at,
        }
    }

    fn come(&mut self, now: Instant) {
        self.room.go(1.0, SWITCH, STRENGTH_EPS, now);
    }

    /// How far its room is open and how strongly it shows, 0 to 1 each, and
    /// whether that changes; none while it isn't there.
    fn at(&self, now: Instant) -> Option<(f32, f32, bool)> {
        let (room, opens) = self.room.shown(now, STRENGTH_EPS);
        let (shown, fades) = self.shown.shown(now, STRENGTH_EPS);
        (room > 0.0 || opens).then_some((room, shown, opens || shown < 1.0 || fades))
    }

    /// Shows it once its room is open.
    fn step(&mut self, now: Instant) {
        if self.room.shown(now, STRENGTH_EPS) == (1.0, false) {
            self.shown.go(1.0, motion::HOVER_OUT, STRENGTH_EPS, now);
        }
    }
}

/// What a click asked a view to bring into sight.
#[derive(Clone, PartialEq)]
pub(super) enum Reveal {
    Repo(PathBuf),
    /// The list of what is in flight.
    Flight,
}

struct Look {
    /// The views that are open: both, while one hands over to the other.
    views: usize,
    /// Which look this is; none while no view is open.
    now: Option<u64>,
    count: u64,
    /// When it started, Unix seconds.
    opened: i64,
    /// How far the line of what came in is out from under the top bar.
    digest: Spring,
    /// It started before the first news was in: the line may still come.
    waits: bool,
    /// The day's strip.
    day: Coming,
    /// How far that line is open into its repos.
    open: Spring,
    unfolded: bool,
    /// How many repos it opened into: news of another adds no row under
    /// the mouse.
    rows: usize,
    /// The older rows in flight are shown too.
    older: bool,
    /// Folded sections opened for what a click asked for, until this look
    /// is over.
    sections: HashSet<Section>,
    /// What a view is to bring into sight, and which.
    reveal: Option<(Mode, Reveal)>,
}

impl Look {
    fn new(count: u64) -> Self {
        Self {
            views: 0,
            now: None,
            count,
            opened: 0,
            digest: Spring::at_rest(0.0),
            waits: false,
            day: Coming::new(false),
            open: Spring::at_rest(0.0),
            unfolded: false,
            rows: 0,
            older: false,
            sections: HashSet::new(),
            reveal: None,
        }
    }
}

thread_local! {
    static LOOK: RefCell<Look> = RefCell::new(Look::new(0));
}

fn with<T>(f: impl FnOnce(&mut Look) -> T) -> T {
    LOOK.with(|look| f(&mut look.borrow_mut()))
}

fn tell(looking: bool, cx: &App) {
    if let Some(ui) = cx.try_global::<Ui>() {
        let _ = ui.input.unbounded_send(Input::Looking(looking));
    }
}

/// A view opened: before its first frame.
pub(super) fn opened(state: &Entity<AppState>, cx: &mut Context<StatusView>) {
    cx.on_release(|_, cx| closed(cx)).detach();
    let s = state.read(cx);
    let started = with(|look| {
        look.views += 1;
        if look.now.is_some() {
            return None;
        }
        let opened = unix_now();
        let digest = s.fleet.digest(opened).worth_showing(opened);
        *look = Look {
            views: look.views,
            now: Some(look.count + 1),
            opened,
            digest: Spring::at_rest(if digest { 1.0 } else { 0.0 }),
            waits: !digest && !s.fleet.news_in,
            day: Coming::new(!s.fleet.day.bars.is_empty()),
            ..Look::new(look.count + 1)
        };
        look.now
    });
    let Some(this) = started else { return };
    tell(true, cx);
    cx.spawn(async move |_, cx| {
        loop {
            cx.background_executor().timer(TICK).await;
            let on = cx.update(|cx| {
                let on = with(|look| look.now) == Some(this);
                if on && !crate::flip::running(cx) {
                    cx.refresh_windows();
                }
                on
            });
            if !on.unwrap_or(false) {
                break;
            }
        }
    })
    .detach();
}

/// A view is gone. When it was the last, and no flip is about to open the
/// other, the look is over.
fn closed(cx: &mut App) {
    if with(|look| {
        look.views = look.views.saturating_sub(1);
        look.views > 0
    }) {
        return;
    }
    crate::flip::when_still(cx, |cx| {
        let over = with(|look| look.views == 0 && look.now.take().is_some());
        if over {
            tell(false, cx);
        }
    });
}

/// When this look started, Unix seconds: what is new is told against it.
pub(super) fn since() -> i64 {
    with(|look| look.opened)
}

/// As a view starts to draw: what came in since it opened gets its place,
/// by a glide. Nothing new does once a flip is asked for, which waits for
/// what is under way.
pub(super) fn step(state: &AppState, cx: &App) {
    let now = motion::now();
    if crate::flip::pose(cx).is_none() {
        with(|look| look.day.step(now));
    }
    if crate::flip::running(cx) {
        return;
    }
    with(|look| {
        if !state.fleet.day.bars.is_empty() {
            look.day.come(now);
        }
        if !look.waits {
            return;
        }
        // What comes once the first news is in came in as you looked.
        look.waits = !state.fleet.news_in;
        if state.fleet.digest(look.opened).worth_showing(look.opened) {
            look.waits = false;
            look.digest.go(1.0, SWITCH, STRENGTH_EPS, now);
        }
    });
}

/// Whether anything here is on its way that a flip waits for.
pub(super) fn moving() -> bool {
    let now = motion::now();
    with(|look| {
        let comes = |c: &Coming| c.at(now).is_some_and(|(.., moving)| moving);
        look.open.shown(now, STRENGTH_EPS).1
            || look.digest.shown(now, STRENGTH_EPS).1
            || comes(&look.day)
    })
}

/// How far the room of the day's strip is open, and how strongly the strip
/// shows, 0 to 1 each; none when it doesn't. It comes once there is anything
/// in it, and doesn't go again while a view is open.
pub(super) fn day_shows(window: &Window) -> Option<(f32, f32)> {
    let (room, shown, moving) = with(|look| look.day.at(motion::now()))?;
    if moving {
        window.request_animation_frame();
    }
    Some((room, shown))
}

/// How far the line of what came in is out, and how far it is open, 0 to 1
/// each; none when it doesn't show. The view drawing it draws on while it
/// moves.
pub(super) fn digest_open(window: &Window) -> Option<(f32, f32)> {
    let now = motion::now();
    let [(out, comes), (open, opens)] =
        with(|look| [look.digest, look.open].map(|s| s.shown(now, STRENGTH_EPS)));
    if comes || opens {
        window.request_animation_frame();
    }
    (out > 0.0).then_some((out, open))
}

/// Opens that line into `rows` rows, or folds it with none; true when that
/// changes anything. Not during a flip, which turns it as it is.
pub(super) fn unfold_digest(rows: Option<usize>, cx: &App) -> bool {
    let unfold = rows.is_some();
    if crate::flip::running(cx) {
        return false;
    }
    with(|look| {
        if look.digest.shown(motion::now(), STRENGTH_EPS).0 <= 0.0 || look.unfolded == unfold {
            return false;
        }
        look.unfolded = unfold;
        look.rows = rows.unwrap_or(look.rows);
        let to = if unfold { 1.0 } else { 0.0 };
        look.open.go(to, SWITCH, STRENGTH_EPS, motion::now());
        true
    })
}

/// Whether it is open, or opening, and into how many rows.
pub(super) fn digest_rows() -> (bool, usize) {
    with(|look| (look.unfolded, look.rows))
}

pub(super) fn older_open() -> bool {
    with(|look| look.older)
}

pub(super) fn toggle_older() {
    with(|look| look.older = !look.older);
    gliding::let_go();
}

/// Whether `section`, folded in config, is open for this look.
pub(super) fn opened_section(section: Section) -> bool {
    with(|look| look.sections.contains(&section))
}

/// Folds a section that was opened for this look alone; true when it was.
pub(super) fn fold_section(section: Section) -> bool {
    with(|look| look.sections.remove(&section))
}

fn open_section(section: Section, state: &AppState) {
    if super::folded(state, section) {
        with(|look| look.sections.insert(section));
    }
}

/// Brings `path`'s row or column into sight, gliding, and its tree to the
/// commit `id`, made at `since` or later. A folded section opens for it, and
/// a filter that leaves it out goes; a repo this view never shows opens as a
/// click on it does.
pub(super) fn show_commit(
    path: &Path,
    (id, since): (Option<&str>, i64),
    window: &mut Window,
    cx: &mut App,
) {
    let Some((state, timelines)) = asked(cx) else {
        return;
    };
    let mode = mode_of(window, cx);
    let Some(section) = super::section_of(state.read(cx), path, mode) else {
        super::open_repo(path, cx);
        if mode == Mode::Panel {
            crate::panel::dismiss(window, cx);
        }
        return;
    };
    state.update(cx, |s, cx| {
        let left_out = |r: &crate::git::RepoStatus| r.path == path && !s.matches(r);
        if s.statuses.iter().chain(&s.remote_statuses).any(left_out) {
            s.filter.clear();
            cx.notify();
        }
    });
    open_section(section, state.read(cx));
    with(|look| look.reveal = Some((mode, Reveal::Repo(path.to_path_buf()))));
    window.refresh();
    if let Some(id) = id {
        timelines.update(cx, |t, cx| t.glide_to_commit(path, id, since, cx));
    }
}

/// Brings what is in flight into sight, gliding.
pub(super) fn show_flight(window: &mut Window, cx: &App) {
    let Some((state, _)) = asked(cx) else {
        return;
    };
    open_section(Section::PullRequests, state.read(cx));
    let mode = mode_of(window, cx);
    with(|look| look.reveal = Some((mode, Reveal::Flight)));
    window.refresh();
}

/// What a click works with; none during a flip, which nothing may change.
fn asked(cx: &App) -> Option<(Entity<AppState>, Entity<crate::timeline::Timelines>)> {
    let ui = cx.try_global::<Ui>()?;
    (!crate::flip::running(cx)).then(|| (ui.state.clone(), ui.timelines.clone()))
}

fn mode_of(window: &Window, cx: &App) -> Mode {
    match super::is_window(window.window_handle(), cx) {
        true => Mode::Window,
        false => Mode::Panel,
    }
}

/// What `mode`'s view is to bring into sight, once.
pub(super) fn take_reveal(mode: Mode) -> Option<Reveal> {
    with(|look| look.reveal.take_if(|(m, _)| *m == mode)).map(|(_, what)| what)
}

/// Where a scroll at `at` goes for what lies from `start` to `end` (as it
/// shows now, in a view `room` long) to be all in sight; none when it is.
pub(super) fn into_sight(at: i32, (start, end): (i32, i32), room: i32) -> Option<i32> {
    let past = (end - room).max(0);
    let by = if start < 0 { start } else { past.min(start) };
    (by != 0).then_some(at + by)
}
