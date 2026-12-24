//! One look at gitstat: from when the panel or the big window opens with
//! none open before, until the last of them closes. What it shows as new,
//! and whether that shows at all, is settled as it starts, the same in both
//! views and through a flip from one to the other.

use super::{StatusView, Ui};
use crate::motion::{self, STRENGTH_EPS, SWITCH, Spring};
use crate::state::{AppState, Input, unix_now};
use gpui::{App, Context, Entity, Window};
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// How often what counts minutes (an age in flight) is drawn anew.
const TICK: Duration = Duration::from_secs(60);

struct Look {
    /// The views that are open: both, while one hands over to the other.
    views: usize,
    /// Which look this is; none while no view is open.
    now: Option<u64>,
    count: u64,
    /// When it started, Unix seconds.
    opened: i64,
    /// The line of what came in shows.
    digest: bool,
    /// The day's strip shows.
    day: bool,
    /// How far that line is open into its repos.
    open: Spring,
    unfolded: bool,
    /// How many repos it opened into: news of another adds no row under
    /// the mouse.
    rows: usize,
    /// The older rows in flight are shown too.
    older: bool,
    /// The repo a view is to bring into sight.
    reveal: Option<PathBuf>,
}

thread_local! {
    static LOOK: RefCell<Look> = RefCell::new(Look {
        views: 0,
        now: None,
        count: 0,
        opened: 0,
        digest: false,
        day: false,
        open: Spring::at_rest(0.0),
        unfolded: false,
        rows: 0,
        older: false,
        reveal: None,
    });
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
    let fleet = state.read(cx).fleet.clone();
    let started = with(|look| {
        look.views += 1;
        if look.now.is_some() {
            return None;
        }
        look.count += 1;
        let opened = unix_now();
        *look = Look {
            now: Some(look.count),
            opened,
            digest: fleet.digest(opened).worth_showing(opened),
            day: false,
            open: Spring::at_rest(0.0),
            unfolded: false,
            rows: 0,
            older: false,
            reveal: None,
            ..*look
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

/// Whether the day's strip shows: from when there first is anything in it.
/// It doesn't go again while a view is open.
pub(super) fn day_shows(state: &AppState) -> bool {
    with(|look| {
        look.day |= !state.fleet.day.bars.is_empty();
        look.day
    })
}

/// How far the line of what came in is open now, 0 to 1; none when it
/// doesn't show. The view drawing it draws on while it moves.
pub(super) fn digest_open(window: &Window) -> Option<f32> {
    let (shows, (open, moving)) =
        with(|look| (look.digest, look.open.shown(motion::now(), STRENGTH_EPS)));
    if shows && moving {
        window.request_animation_frame();
    }
    shows.then_some(open)
}

/// Opens that line into `rows` rows, or folds it with none; true when that
/// changes anything.
pub(super) fn unfold_digest(rows: Option<usize>) -> bool {
    let unfold = rows.is_some();
    with(|look| {
        if !look.digest || look.unfolded == unfold {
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
}

/// Brings `path`'s row or column into sight, gliding, and its tree to the
/// commit `id`.
pub(super) fn show_commit(path: &Path, id: Option<&str>, window: &mut Window, cx: &mut App) {
    if crate::flip::running(cx) {
        return;
    }
    with(|look| look.reveal = Some(path.to_path_buf()));
    window.refresh();
    let timelines = cx.try_global::<Ui>().map(|ui| ui.timelines.clone());
    if let (Some(t), Some(id)) = (timelines, id) {
        t.update(cx, |t, cx| t.glide_to_commit(path, id, cx));
    }
}

/// The repo to bring into sight, once.
pub(super) fn take_reveal() -> Option<PathBuf> {
    with(|look| look.reveal.take())
}

/// Where a scroll at `at` goes for what lies from `start` to `end` (as it
/// shows now, in a view `room` long) to be all in sight; none when it is.
pub(super) fn into_sight(at: i32, (start, end): (i32, i32), room: i32) -> Option<i32> {
    let past = (end - room).max(0);
    let by = if start < 0 { start } else { past.min(start) };
    (by != 0).then_some(at + by)
}
