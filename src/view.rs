//! The status list, shared by the flyout panel and the normal window, plus
//! the normal window itself (`show_window`, `close_window`).

use crate::config::{Category, Section};
use crate::git::RepoStatus;
use crate::github::{Checks, Mergeable, Pr, PrState, Review};
use crate::monitor::WatchMode;
use crate::motion::{self, Rolling};
use crate::panel;
use crate::scene::lists::ListMotion;
use crate::scene::text::text;
use crate::state::{AppState, Input};
use crate::timeline::Timelines;
use crate::tray::TraySnapshot;
use crate::win;
use futures::channel::mpsc::UnboundedSender;
use gpui::{
    AnyElement, App, AppContext, Bounds, Context, ElementId, Entity, FocusHandle, Global, Hsla,
    IntoElement, ParentElement, Render, ScrollHandle, SharedString, Styled, Window,
    WindowAppearance, WindowBounds, WindowHandle, WindowKind, WindowOptions, canvas, div, point,
    prelude::*, px, rgb, size,
};
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

mod day;
mod digest;
mod flight;
mod glance;
mod gliding;
mod panel_scene;
pub(crate) use panel_scene::put;
mod prs;
pub(crate) use prs::pr_tone;
use prs::remote_problem_row;
mod stage;
mod window_scene;
pub(crate) use window_scene::caption_font;

/// The window's smallest opening size; big mode grows it to fit columns.
const WINDOW_SIZE: (f32, f32) = (420.0, 520.0);
/// Logical px between the window and the work area's bottom-right corner.
const WINDOW_MARGIN: f32 = 16.0;

/// What the panel, the window and the overlay need from app.rs, which sets
/// it once with `cx.set_global` before opening any of them.
pub struct Ui {
    pub state: Entity<AppState>,
    /// Every repo's loaded history, for the timeline strips.
    pub timelines: Entity<Timelines>,
    /// Every repo's own icon, drawn for the windows.
    pub marks: Entity<crate::repo_marks::RepoMarks>,
    /// The app's one input channel; the overlay posts its clicks here.
    pub input: UnboundedSender<Input>,
    /// Starts a fetch sweep now (the refresh buttons).
    pub refresh: Rc<dyn Fn(&mut App)>,
    /// The never-shown keepalive window, hidden again by
    /// `hide_keepalive_if_shown` if GPUI's display-change handling shows it.
    pub keepalive: Option<isize>,
}

impl Global for Ui {}

/// GPUI shows every window whose display went away, the never-shown
/// keepalive included. It is parked off-screen, so this only tidies up.
/// Win32 queries only; cheap enough for every input batch.
pub fn hide_keepalive_if_shown(cx: &mut App) {
    if let Some(k) = cx.try_global::<Ui>().and_then(|ui| ui.keepalive)
        && win::is_visible(k)
    {
        cx.spawn(async move |_| unsafe { win::hide(k) }).detach();
    }
}

#[derive(Default)]
struct WindowSlot {
    handle: Option<WindowHandle<StatusView>>,
}

impl Global for WindowSlot {}

/// The big window's HWND while it is open.
pub fn window_hwnd(cx: &mut App) -> Option<isize> {
    let handle = cx.try_global::<WindowSlot>().and_then(|s| s.handle)?;
    handle
        .update(cx, |_, window, _| crate::win::hwnd(window))
        .ok()
        .flatten()
}

/// Whether `window` is the big window.
pub fn is_window(window: gpui::AnyWindowHandle, cx: &App) -> bool {
    cx.try_global::<WindowSlot>()
        .and_then(|s| s.handle)
        .is_some_and(|h| gpui::AnyWindowHandle::from(h) == window)
}

/// The big window, while it is open.
pub fn window_handle(cx: &App) -> Option<WindowHandle<StatusView>> {
    let handle = cx.try_global::<WindowSlot>().and_then(|s| s.handle)?;
    is_live(handle.into(), cx).then_some(handle)
}

/// Brings the normal window to the front, opening it at the bottom-right of
/// the primary work area if it isn't open.
pub fn show_window(cx: &mut App) {
    show_window_as(false, cx);
}

/// Opens the big window cloaked, for the flip to reveal: cloaked as it is
/// made, before Windows first shows it, so neither it nor its shadow ever
/// shows under the flip.
pub fn show_window_cloaked(cx: &mut App) {
    show_window_as(true, cx);
}

fn show_window_as(cloaked: bool, cx: &mut App) {
    if let Some(handle) = cx.try_global::<WindowSlot>().and_then(|s| s.handle)
        && handle
            .update(cx, |_, window, _| window.activate_window())
            .is_ok()
    {
        return;
    }
    let Some(state) = cx.try_global::<Ui>().map(|ui| ui.state.clone()) else {
        return;
    };
    if let Some(t) = cx.try_global::<Ui>().map(|ui| ui.timelines.clone()) {
        t.update(cx, |t, cx| {
            t.show_newest(cx);
            // Opened without a flip, the table the flip left in rows is
            // in time again at once; a flip turns it as it lands.
            if !cloaked {
                t.resume_table(false, cx);
            }
        });
    }
    let remembered = last_place(cx).is_some();
    let (table, known) = {
        let s = state.read(cx);
        (table_width(s), s.has_result)
    };
    let place = window_place(table, cx);
    let restore = place.exact;
    crate::flip::note("big window: asking for it");
    let handle = cx
        .open_window(
            WindowOptions {
                window_bounds: Some(place.bounds),
                display_id: display_of(&place.monitor, cx),
                kind: WindowKind::Normal,
                // gitstat draws the title bar itself (`window_scene`).
                titlebar: Some(gpui::TitlebarOptions {
                    title: Some("gitstat".into()),
                    appears_transparent: true,
                    ..Default::default()
                }),
                window_min_size: Some(size(px(300.), px(200.))),
                // Cloaked, it is placed and shown as it activates, after
                // the cloak below.
                show: !cloaked,
                ..Default::default()
            },
            |window, cx| {
                crate::flip::note("big window: made, building its view");
                if cloaked && let Some(h) = win::hwnd(window) {
                    win::cloak(h);
                }
                // Shown, there is no parked placement; cloaked, activating
                // places and shows it, cloaked.
                window.activate_window();
                crate::flip::note("big window: activated");
                if let Some(h) = win::hwnd(window) {
                    win::keep_refresh(h);
                    let dark = matches!(
                        window.appearance(),
                        WindowAppearance::Dark | WindowAppearance::VibrantDark
                    );
                    cx.spawn(async move |_| {
                        // Minimising goes the way closing does.
                        unsafe { win::minimize_closes(h) };
                        // After GPUI's own placement, queued first.
                        if let Some((r, maximized)) = restore {
                            unsafe { win::restore_place(h, r, maximized) };
                        }
                        // Its rim and title bar in colours the flip draws,
                        // as thick as Windows draws it.
                        seen_rim(h);
                        unsafe { win::set_frame_colors(h, rim_rgb(dark), title_bar_rgb(dark)) };
                    })
                    .detach();
                }
                cx.new(|cx| {
                    let mut view = StatusView::new(state, Mode::Window, window, cx);
                    // Opened before the first check found the repos: fit
                    // the columns once it has, unless it opens where it
                    // was left.
                    if !known && !remembered {
                        view.fit = Some(window.bounds());
                    }
                    crate::flip::note("big window: view built");
                    view
                })
            },
        )
        .ok();
    crate::flip::note("big window: open_window returned");
    cx.default_global::<WindowSlot>().handle = handle;
}

/// Scrolls the panel's list to its top, or the big window's table to its
/// left edge (and its pull requests to their top), over `over`, eased:
/// true when it wasn't there already.
pub fn glide_to_start(panel: bool, over: std::time::Duration, cx: &mut App) -> bool {
    let also = (!panel).then(|| PRS_SCROLL.with(Clone::clone));
    // From where the wheel has them now, if it still has.
    let rolling = SCROLLS
        .with(|s| s.borrow().get(panel))
        .into_iter()
        .chain(also.clone())
        // Every one stops, not only the first.
        .filter(Rolling::stop)
        .count()
        > 0;
    let also = also.map(|r| r.scroll);
    glide_scroll(panel, point(px(0.), px(0.)), (also, rolling), over, cx)
}

thread_local! {
    /// The big window's pull requests' own scroll, up and down.
    static PRS_SCROLL: Rolling = Rolling::new(gpui::Axis::Vertical);
    /// Each view's latest glide (the list's, the table's), by number: a
    /// new one takes over from one under way.
    static GLIDES: std::cell::Cell<[u64; 2]> = const { std::cell::Cell::new([0; 2]) };
    /// Until when each view's glide runs, while it does.
    static GLIDING: std::cell::Cell<[Option<std::time::Instant>; 2]> =
        const { std::cell::Cell::new([None; 2]) };
    /// When a glide last took its last step.
    static GLIDE_END: std::cell::Cell<Option<std::time::Instant>> =
        const { std::cell::Cell::new(None) };
}

/// Whether a list or table glide is under way, or a view settles.
pub fn gliding() -> bool {
    let now = std::time::Instant::now();
    settling() || GLIDING.get().iter().flatten().any(|&until| now < until)
}

/// A view that says it settles is believed for this long: it says so again
/// with every frame it draws.
const SETTLES: std::time::Duration = std::time::Duration::from_millis(100);

thread_local! {
    /// Until when each view's parts are on their way to their places.
    static SETTLING: std::cell::Cell<[Option<std::time::Instant>; 2]> =
        const { std::cell::Cell::new([None; 2]) };
}

/// Whether a view's rows, or its health bar, are still on their way to
/// their places.
pub fn settling() -> bool {
    let now = std::time::Instant::now();
    SETTLING.get().iter().flatten().any(|&until| now < until)
}

/// `mode`'s view has parts on their way in the frame it draws, or has all
/// of them in their places.
pub fn note_settling(mode: Mode, on: bool) {
    let mut settling = SETTLING.get();
    settling[mode as usize] = on.then(|| std::time::Instant::now() + SETTLES);
    SETTLING.set(settling);
}

/// `mode`'s view has something on its way in the frame it paints that it
/// didn't know of as it laid itself out.
fn settles(mode: Mode) {
    note_settling(mode, true);
}

/// A check of `repo` started: the panel marks it, if it takes a while.
/// Until then nothing is drawn for it.
pub fn check_started(repo: PathBuf, cx: &mut App) {
    let timer = cx
        .background_executor()
        .timer(crate::scene::lists::CHECK_SHOWS);
    cx.spawn(async move |cx| {
        timer.await;
        cx.update(|cx| {
            let still = cx.try_global::<Ui>().is_some_and(|ui| {
                let since = ui.state.read(cx).in_flight.get(&repo);
                since.is_some_and(|s| s.elapsed() >= crate::scene::lists::CHECK_SHOWS)
            });
            let panel = cx.try_global::<panel::PanelSlot>().and_then(|s| s.handle());
            if still && let Some(panel) = panel {
                panel.update(cx, |_, window, _| window.refresh()).ok();
            }
        })
        .ok();
    })
    .detach();
}

/// When a glide last took its last step.
pub fn last_glide_end() -> Option<std::time::Instant> {
    GLIDE_END.get()
}

/// One glide: the handle it moves, from where to where, and over how long.
#[derive(Clone)]
struct Glide {
    slot: usize,
    id: u64,
    scroll: ScrollHandle,
    from: gpui::Point<gpui::Pixels>,
    to: gpui::Point<gpui::Pixels>,
    /// Another handle glided with it to the top: the pull requests'.
    also: Option<(ScrollHandle, gpui::Point<gpui::Pixels>)>,
    start: std::time::Instant,
    over: std::time::Duration,
}

/// Takes the glide's next step as each frame starts, until it ends or a
/// newer one takes over.
fn glide_step(window: &mut Window, g: Glide) {
    window.on_next_frame(move |window, _| {
        if GLIDES.get()[g.slot] != g.id {
            return;
        }
        let t = (g.start.elapsed().as_secs_f32() / g.over.as_secs_f32().max(0.001)).min(1.0);
        let k = crate::flip::ease(t);
        let at = |from: gpui::Point<gpui::Pixels>, to: gpui::Point<gpui::Pixels>| {
            point(from.x + (to.x - from.x) * k, from.y + (to.y - from.y) * k)
        };
        g.scroll.set_offset(at(g.from, g.to));
        if let Some((also, from)) = &g.also {
            also.set_offset(at(*from, point(px(0.), px(0.))));
        }
        window.refresh();
        if t >= 1.0 {
            let mut gliding = GLIDING.get();
            gliding[g.slot] = None;
            GLIDING.set(gliding);
            GLIDE_END.set(Some(std::time::Instant::now()));
        } else {
            glide_step(window, g);
        }
    });
}

/// Moves the panel's list or the window's table to offset `to`, eased,
/// a step each frame, taking over from a glide of it under way: true
/// when it wasn't there already, or was still `rolling`. `also` goes to its
/// top with it.
fn glide_scroll(
    panel: bool,
    to: gpui::Point<gpui::Pixels>,
    (also, rolling): (Option<ScrollHandle>, bool),
    over: std::time::Duration,
    cx: &mut App,
) -> bool {
    // Through the scroll handles themselves: this runs from inside the
    // view's own window handlers, where that window can't be read.
    let handle = if panel {
        cx.try_global::<panel::PanelSlot>().and_then(|s| s.handle())
    } else {
        cx.try_global::<WindowSlot>().and_then(|s| s.handle)
    };
    let (Some(handle), Some(scroll)) = (handle, SCROLLS.with(|s| s.borrow().get(panel))) else {
        return false;
    };
    let scroll = scroll.scroll;
    let from = scroll.offset();
    let also = also
        .map(|h| (h.clone(), h.offset()))
        .filter(|(_, o)| f32::from(o.y).abs() >= 0.5);
    let near = |a: gpui::Pixels, b: gpui::Pixels| f32::from(a - b).abs() < 0.5;
    if near(from.x, to.x) && near(from.y, to.y) && also.is_none() && !rolling {
        return false;
    }
    let slot = usize::from(!panel);
    let mut ids = GLIDES.get();
    ids[slot] += 1;
    GLIDES.set(ids);
    let start = std::time::Instant::now();
    let mut gliding = GLIDING.get();
    // Never longer than this, should its window close under it.
    gliding[slot] = Some(start + over + std::time::Duration::from_millis(100));
    GLIDING.set(gliding);
    let g = Glide {
        slot,
        id: ids[slot],
        scroll,
        from,
        to,
        also,
        start,
        over,
    };
    // Outside the update this may be called from.
    cx.spawn(async move |cx| {
        let started = handle
            .update(cx, |_, window, _| glide_step(window, g))
            .is_ok();
        if !started {
            let mut gliding = GLIDING.get();
            gliding[slot] = None;
            GLIDING.set(gliding);
        }
    })
    .detach();
    true
}

/// The open panel's list's and big window's table's scrolls, kept apart
/// from their views so they can be read and moved from anywhere.
#[derive(Default)]
struct Scrolls {
    list: Option<Rolling>,
    table: Option<Rolling>,
}

impl Scrolls {
    fn get(&self, panel: bool) -> Option<Rolling> {
        if panel {
            self.list.clone()
        } else {
            self.table.clone()
        }
    }
}

thread_local! {
    static SCROLLS: std::cell::RefCell<Scrolls> = std::cell::RefCell::new(Scrolls::default());
}

/// Whether the big window is open.
pub fn window_open(cx: &App) -> bool {
    cx.try_global::<WindowSlot>()
        .and_then(|s| s.handle)
        .is_some_and(|h| is_live(h.into(), cx))
}

/// Where the big window was left: its restored bounds in logical px, and
/// whether it was maximised.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
struct Place {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    maximized: bool,
    /// The scale of the monitor it was on, which the logical px are in;
    /// none in a file from before it was kept.
    #[serde(default)]
    scale: Option<f32>,
    /// The same place as Windows keeps it, physical px: left, top, right,
    /// bottom.
    #[serde(default)]
    normal: Option<[i32; 4]>,
}

impl Place {
    /// Its centre on the screen, physical px; `primary` is the primary
    /// monitor's scale.
    fn centre(&self, primary: f32) -> (i32, i32) {
        let scale = self.scale.map_or(primary, sane_scale);
        let at = |v: f32| (v * scale).round() as i32;
        (at(self.x + self.w / 2.0), at(self.y + self.h / 2.0))
    }
}

/// The last place, kept for this run and in window.json beside config.json.
#[derive(Default)]
struct LastPlace(Option<Option<Place>>);

impl Global for LastPlace {}

fn place_file(cx: &App) -> Option<PathBuf> {
    let ui = cx.try_global::<Ui>()?;
    Some(ui.state.read(cx).config_file.parent()?.join("window.json"))
}

fn last_place(cx: &App) -> Option<Place> {
    if let Some(known) = cx.try_global::<LastPlace>().and_then(|l| l.0) {
        return known;
    }
    // Not closed yet this run: as the last run left it.
    place_file(cx)
        .and_then(|f| std::fs::read_to_string(f).ok())
        .and_then(|text| serde_json::from_str::<Place>(&text).ok())
        .filter(|p| p.w >= 100.0 && p.h >= 100.0 && p.x.is_finite() && p.y.is_finite())
}

/// Notes where the big window is, as it closes, so it opens there again.
pub(crate) fn remember_place(window: &Window, cx: &mut App) {
    let (b, zoomed) = match window.window_bounds() {
        WindowBounds::Maximized(b) => (b, true),
        WindowBounds::Windowed(b) | WindowBounds::Fullscreen(b) => (b, false),
    };
    // Minimised (Win+D), GPUI no longer says it was maximised; Windows does.
    let known = win::hwnd(window).and_then(win::normal_place);
    let maximized = known.map_or(zoomed, |(_, maximized)| maximized);
    let place = Place {
        x: f32::from(b.origin.x),
        y: f32::from(b.origin.y),
        w: f32::from(b.size.width),
        h: f32::from(b.size.height),
        maximized,
        scale: Some(window.scale_factor()),
        normal: known.map(|(r, _)| [r.left, r.top, r.right, r.bottom]),
    };
    cx.default_global::<LastPlace>().0 = Some(Some(place));
    if let (Some(file), Ok(text)) = (place_file(cx), serde_json::to_string(&place)) {
        // The flip back to the panel starts next: not on its time.
        on_disk(move || {
            std::fs::write(file, text).ok();
        });
    }
}

/// Work with files left for the thread that does it, in order.
type DiskWork = Box<dyn FnOnce() + Send>;

/// Does `work` in its turn, off the UI thread.
pub(crate) fn on_disk(work: impl FnOnce() + Send + 'static) {
    static WORK: std::sync::OnceLock<std::sync::mpsc::Sender<DiskWork>> =
        std::sync::OnceLock::new();
    let queue = WORK.get_or_init(|| {
        let (queue, work) = std::sync::mpsc::channel::<DiskWork>();
        std::thread::spawn(move || work.into_iter().for_each(|work| work()));
        queue
    });
    queue.send(Box::new(work)).ok();
}

/// Waits until the files asked for so far are written, as gitstat quits:
/// not for ever, should the disk hang.
pub fn flush_disk() {
    /// The longest gitstat's quitting waits for the disk.
    const LONGEST: std::time::Duration = std::time::Duration::from_secs(3);
    let (done, wait) = std::sync::mpsc::channel();
    on_disk(move || {
        done.send(()).ok();
    });
    wait.recv_timeout(LONGEST).ok();
}

/// Notes where the big window is, if it is open, as gitstat quits.
pub fn remember_open_place(cx: &mut App) {
    if let Some(handle) = window_handle(cx) {
        handle
            .update(cx, |_, window, cx| remember_place(window, cx))
            .ok();
    }
}

/// Whether the big window opens maximised: as it was left.
pub(crate) fn opens_maximized(cx: &App) -> bool {
    let table = cx
        .try_global::<Ui>()
        .map_or(0.0, |ui| table_width(ui.state.read(cx)));
    matches!(window_place(table, cx).bounds, WindowBounds::Maximized(_))
}

/// Where the big window opens.
pub(crate) struct Opening {
    /// In the logical px of `monitor`.
    pub(crate) bounds: WindowBounds,
    pub(crate) monitor: win::MonitorInfo,
    /// On a monitor of another scale than the primary's, where GPUI puts a
    /// new window in the primary's px: the place as Windows keeps it, and
    /// whether it is maximised, to put it right with.
    exact: Option<(crate::layout::Rect, bool)>,
}

/// Where the big window opens: where it was left (maximised again if it
/// was), else wide enough for a `table` this wide (logical px) at the
/// primary monitor's corner.
pub(crate) fn window_place(table: f32, cx: &App) -> Opening {
    let mon = win::primary_monitor();
    let primary = sane_scale(mon.scale);
    if let Some(p) = last_place(cx) {
        let b = Bounds::new(point(px(p.x), px(p.y)), size(px(p.w), px(p.h)));
        // Still on a monitor: its centre is inside one's area.
        let (x, y) = p.centre(primary);
        let monitor = win::monitor_at(x, y);
        let on = monitor.rect;
        if (on.left..on.right).contains(&x) && (on.top..on.bottom).contains(&y) {
            let elsewhere = (sane_scale(monitor.scale) - primary).abs() > 0.01;
            return Opening {
                bounds: if p.maximized {
                    WindowBounds::Maximized(b)
                } else {
                    WindowBounds::Windowed(b)
                },
                monitor,
                exact: p
                    .normal
                    .filter(|_| elsewhere)
                    .map(|[l, t, r, b]| (crate::layout::Rect::new(l, t, r, b), p.maximized)),
            };
        }
    }
    // GPUI places a window in workspace coordinates, which start at the
    // primary work area's corner, not the screen's.
    let (mut b, s) = default_place(table);
    b.origin.x -= px((mon.work.left - mon.rect.left) as f32 / s);
    b.origin.y -= px((mon.work.top - mon.rect.top) as f32 / s);
    Opening {
        bounds: WindowBounds::Windowed(b),
        monitor: mon,
        exact: None,
    }
}

/// GPUI's name for `monitor`: without it, GPUI takes a place on another
/// monitor than the primary for a mistake, and opens the window elsewhere.
fn display_of(monitor: &win::MonitorInfo, cx: &App) -> Option<gpui::DisplayId> {
    let scale = sane_scale(monitor.scale);
    let near = |v: gpui::Pixels, to: i32| (f32::from(v) * scale - to as f32).abs() < 1.0;
    cx.displays()
        .into_iter()
        .find(|d| {
            let corner = d.bounds().origin;
            near(corner.x, monitor.rect.left) && near(corner.y, monitor.rect.top)
        })
        .map(|d| d.id())
}

/// About where the big window's inside will be on the screen, physical px,
/// before it is open, and whether it opens maximised.
pub(crate) fn expected_place(cx: &App) -> (crate::layout::Rect, bool) {
    let table = cx
        .try_global::<Ui>()
        .map_or(0.0, |ui| table_width(ui.state.read(cx)));
    let Opening {
        bounds, monitor, ..
    } = window_place(table, cx);
    let work = monitor.work;
    let b = match bounds {
        WindowBounds::Maximized(_) => return (work, true),
        WindowBounds::Windowed(b) | WindowBounds::Fullscreen(b) => b,
    };
    let scale = sane_scale(monitor.scale);
    let at = |v: gpui::Pixels| (f32::from(v) * scale).round() as i32;
    // From workspace coordinates, which start at the work area's corner.
    let left = at(b.origin.x) + work.left - monitor.rect.left;
    let top = at(b.origin.y) + work.top - monitor.rect.top;
    let rect =
        crate::layout::Rect::new(left, top, left + at(b.size.width), top + at(b.size.height));
    (rect, false)
}

/// The table's whole width, logical px: its columns and spines, as the
/// window lays them out.
pub(crate) fn table_width(state: &AppState) -> f32 {
    table_cells(state).iter().map(Cell::width).sum()
}

/// Where the window goes for a table `table` logical px wide, in logical
/// px, at the bottom-right of the primary work area, and that monitor's
/// scale.
fn default_place(table: f32) -> (Bounds<gpui::Pixels>, f32) {
    let mon = win::primary_monitor();
    let scale = sane_scale(mon.scale);
    let (left, top) = (mon.work.left as f32 / scale, mon.work.top as f32 / scale);
    let (work_w, work_h) = (
        mon.work.width() as f32 / scale,
        mon.work.height() as f32 / scale,
    );
    // Big mode: wide enough for every column, up to most of the screen.
    let width = (table.max(crate::timeline::COLUMN_WIDTH) + 2.0)
        .min(work_w * 0.9)
        .max(WINDOW_SIZE.0);
    let height = (work_h * 0.8).max(WINDOW_SIZE.1).min(work_h);
    let x = (mon.work.right as f32 / scale - width - WINDOW_MARGIN).max(left);
    let y = (mon.work.bottom as f32 / scale - height - WINDOW_MARGIN).max(top);
    (
        Bounds::new(point(px(x), px(y)), size(px(width), px(height))),
        scale,
    )
}

/// Closes the normal window, if it is open (`window` turned off).
pub fn close_window(cx: &mut App) {
    if let Some(handle) = cx.default_global::<WindowSlot>().handle.take() {
        remove(handle.into(), cx);
    }
}

/// Removes a window now, or once the current update has returned it to the
/// app when this is called from inside that window's own handler.
pub(crate) fn remove(handle: gpui::AnyWindowHandle, cx: &mut App) {
    if handle
        .update(cx, |_, window, _| window.remove_window())
        .is_err()
    {
        cx.defer(move |cx| {
            handle
                .update(cx, |_, window, _| window.remove_window())
                .ok();
        });
    }
}

/// Whether `handle` still names an open window. A window closed by the
/// system (Alt+F4) leaves its handle behind in a slot.
pub(crate) fn is_live(handle: gpui::AnyWindowHandle, cx: &App) -> bool {
    cx.windows().contains(&handle)
}

/// GPUI's logical px are physical px over this; never divide by zero.
pub(crate) fn sane_scale(scale: f32) -> f32 {
    if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Panel,
    Window,
}

pub struct StatusView {
    state: Entity<AppState>,
    timelines: Option<Entity<Timelines>>,
    mode: Mode,
    /// Big mode's table of columns, scrolled sideways.
    table: Rolling,
    /// The panel's list, scrolled up and down.
    list: Rolling,
    /// What moves by itself in the panel's list, its ↻ while a sweep runs,
    /// and the health bar on its way to other counts.
    lists: Rc<RefCell<ListMotion>>,
    turn: motion::Turn,
    shares: motion::Shares,
    /// How lit the big window's title bar buttons are.
    caption: [Rc<RefCell<motion::Glow>>; 3],
    focus: FocusHandle,
    /// The panel has been active once, so a deactivation now means the user
    /// clicked elsewhere rather than the foreground lock refusing us.
    seen_active: bool,
    /// The window opened before the first check, at these bounds: once the
    /// check is done it grows to fit the columns, unless the user has moved
    /// or resized it meanwhile.
    fit: Option<Bounds<gpui::Pixels>>,
}

impl StatusView {
    pub fn new(
        state: Entity<AppState>,
        mode: Mode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(&state, |_, _, cx| cx.notify()).detach();
        // A new panel or window starts unfiltered.
        state.update(cx, |s, _| s.filter.clear());
        glance::opened(&state, cx);
        gliding::opened(mode, cx);
        if mode == Mode::Window {
            cx.observe_in(&state, window, |this: &mut Self, state, window, cx| {
                this.fit_to_repos(&state, window, cx)
            })
            .detach();
        }
        let timelines = cx.try_global::<Ui>().map(|ui| ui.timelines.clone());
        // With neither view open before, what came since the last look is
        // new.
        let other = match mode {
            Mode::Panel => window_open(cx),
            Mode::Window => panel::is_open(cx),
        };
        if let Some(t) = timelines.as_ref().filter(|_| !other) {
            t.update(cx, |t, cx| t.looked_from(glance::since(), cx));
        }
        if let Some(t) = &timelines {
            cx.observe(t, |_, _, cx| cx.notify()).detach();
        }
        // Repo icons land as they are drawn.
        if let Some(marks) = cx.try_global::<Ui>().map(|ui| ui.marks.clone()) {
            cx.observe(&marks, |_, _, cx| cx.notify()).detach();
        }
        cx.observe_window_appearance(window, move |_, window, cx| {
            // The rim and title bar follow the theme, in the colours the
            // flip draws.
            if let Some(h) = win::hwnd(window) {
                let dark = matches!(
                    window.appearance(),
                    WindowAppearance::Dark | WindowAppearance::VibrantDark
                );
                // The panel draws its own rim.
                if mode == Mode::Window {
                    cx.spawn(async move |_, _| unsafe {
                        win::set_frame_colors(h, rim_rgb(dark), title_bar_rgb(dark))
                    })
                    .detach();
                }
            }
            cx.notify()
        })
        .detach();
        if mode == Mode::Window {
            // Closing flips it back into the panel when it can.
            window.on_window_should_close(cx, |window, cx| !crate::flip::flip_back(window, cx));
        }
        if mode == Mode::Panel {
            cx.observe_window_activation(window, |this: &mut Self, window, cx| {
                if window.is_window_active() {
                    this.seen_active = true;
                } else if this.seen_active && !crate::repo_menu::is_open() {
                    panel::dismiss(window, cx);
                }
            })
            .detach();
        }
        // The root tracks this handle, so Esc reaches it without a click first.
        let focus = cx.focus_handle();
        focus.focus(window);
        let table = Rolling::new(gpui::Axis::Horizontal);
        let list = Rolling::new(gpui::Axis::Vertical);
        SCROLLS.with(|s| {
            let mut s = s.borrow_mut();
            match mode {
                Mode::Panel => s.list = Some(list.clone()),
                Mode::Window => s.table = Some(table.clone()),
            }
        });
        Self {
            state,
            timelines,
            mode,
            table,
            list,
            lists: Default::default(),
            turn: Default::default(),
            shares: Default::default(),
            caption: Default::default(),
            focus,
            seen_active: false,
            fit: None,
        }
    }

    /// Fits the window to the repos' columns once the first check has
    /// found them, if it opened before that.
    fn fit_to_repos(
        &mut self,
        state: &Entity<AppState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(opened) = self.fit else {
            return;
        };
        let s = state.read(cx);
        if !s.has_result {
            return;
        }
        self.fit = None;
        let near = |a: gpui::Pixels, b: gpui::Pixels| (f32::from(a) - f32::from(b)).abs() < 2.0;
        let now = window.bounds();
        let untouched = near(now.origin.x, opened.origin.x)
            && near(now.origin.y, opened.origin.y)
            && near(now.size.width, opened.size.width)
            && near(now.size.height, opened.size.height);
        let (want, scale) = default_place(table_width(s));
        if !untouched || near(want.size.width, opened.size.width) {
            return;
        }
        let Some(h) = win::hwnd(window) else {
            return;
        };
        let at = |v: gpui::Pixels| (f32::from(v) * scale).round() as i32;
        let r = crate::layout::Rect::new(
            at(want.origin.x),
            at(want.origin.y),
            at(want.origin.x + want.size.width),
            at(want.origin.y + want.size.height),
        );
        cx.spawn(async move |_, _| unsafe { win::place_window(h, r) })
            .detach();
    }
}

/// How many rows the panel opens with, for its first size before it is
/// measured: the unsynced repos, the collapsed "N synced" row, or the one
/// empty-state line; then what is in flight unless folded.
pub fn panel_rows(state: &AppState) -> usize {
    use crate::config::Section;
    // A section's heading, and its rows unless folded.
    let section = |n: usize, s: Section| match n {
        0 => 0,
        _ if folded(state, s) => 1,
        n => n + 1,
    };
    let categories = state.config.categories();
    let grouped = state.categorized(state.statuses.iter().collect(), crate::state::unix_now());
    let repos = grouped
        .iter()
        .enumerate()
        .filter(|(i, _)| categories[*i].panel)
        .map(|(i, repos)| section(repos.len(), Section::Category(i as u8)))
        .sum::<usize>()
        .max(1);
    repos + flight::count(state) + section(state.remote_statuses.len(), Section::GithubOnly)
}

/// Whether `section` is folded in the views: as config says, unless it was
/// opened to show something in it, until they close.
fn folded(state: &AppState, section: Section) -> bool {
    state.folded(section) && !glance::opened_section(section)
}

/// The section `mode`'s view has the repo at `path` in, whatever the filter
/// says; none when it doesn't show it.
fn section_of(state: &AppState, path: &std::path::Path, mode: Mode) -> Option<Section> {
    let at = |s: &&RepoStatus| s.path == path;
    if state.remote_statuses.iter().any(|s| at(&s)) {
        return Some(Section::GithubOnly);
    }
    let repo = state.statuses.iter().find(at)?;
    let grouped = state.categorized(vec![repo], crate::state::unix_now());
    let i = grouped.iter().position(|repos| !repos.is_empty())?;
    let category = &state.config.categories()[i];
    let shown = match mode {
        Mode::Panel => category.panel,
        Mode::Window => category.window,
    };
    shown.then_some(Section::Category(i as u8))
}

/// Folds or opens `section` everywhere, saved in config.json; one opened
/// for this look alone folds again. Not while filtering, which shows every
/// section open: nothing would change until the filter goes.
fn fold(section: crate::config::Section) -> OnClick {
    Box::new(move |_, window, cx| {
        if let Some(ui) = cx.try_global::<Ui>()
            && !ui.state.read(cx).filtering()
        {
            if glance::fold_section(section) && ui.state.read(cx).config.folded(section) {
                window.refresh();
                return;
            }
            let _ = ui
                .input
                .unbounded_send(Input::Action(crate::tray::TrayAction::Fold(section)));
        }
    })
}

/// The spine's heading text height, logical px.
pub(crate) const SPINE_TEXT: f32 = 12.0;
/// A folded or open section's narrow column in big mode, its name
/// running up it.
pub(crate) const SPINE_WIDTH: f32 = 30.0;

/// One cell of big mode's table, left to right.
#[derive(Clone, Copy)]
pub(crate) enum Cell<'a> {
    /// A section's spine, with how many repos it holds and what they
    /// have to do.
    Spine(Section, usize, Chips),
    Repo(&'a RepoStatus),
}

impl Cell<'_> {
    pub(crate) fn width(&self) -> f32 {
        match self {
            Cell::Spine(..) => SPINE_WIDTH,
            Cell::Repo(_) => crate::timeline::COLUMN_WIDTH,
        }
    }
}

/// Big mode's table: each section with repos as its spine, then its
/// repos' columns unless it is folded. The categories the big window
/// shows, then the GitHub repos with no clone, each in the configured
/// order.
pub(crate) fn table_cells(state: &AppState) -> Vec<Cell<'_>> {
    let sorted = state.sorted(&state.statuses);
    let categories = state.config.categories();
    let grouped = state.categorized(sorted, crate::state::unix_now());
    let remote = state.sorted(&state.remote_statuses);
    let mut cells = Vec::new();
    let sections = grouped
        .into_iter()
        .enumerate()
        .filter(|(i, _)| categories[*i].window)
        .map(|(i, repos)| (Section::Category(i as u8), repos))
        .chain([(Section::GithubOnly, remote)]);
    for (section, repos) in sections {
        if repos.is_empty() {
            continue;
        }
        cells.push(Cell::Spine(section, repos.len(), Chips::of(&repos)));
        if !folded(state, section) {
            cells.extend(repos.into_iter().map(Cell::Repo));
        }
    }
    cells
}

/// The cell holding `path`'s column.
pub(crate) fn cell_of(cells: &[Cell], path: &std::path::Path) -> Option<usize> {
    cells
        .iter()
        .position(|c| matches!(c, Cell::Repo(s) if s.path == path))
}

/// What a section's repos have to do, for its heading: how many have
/// uncommitted changes, commits to push and commits to pull.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Chips {
    pub dirty: usize,
    pub ahead: usize,
    pub behind: usize,
}

impl Chips {
    pub(crate) fn of(repos: &[&RepoStatus]) -> Self {
        let n = |f: fn(&RepoStatus) -> bool| repos.iter().filter(|s| f(s)).count();
        Self {
            dirty: n(|s| s.dirty),
            ahead: n(|s| s.ahead > 0 || !s.unpushed_branches.is_empty()),
            behind: n(|s| s.behind > 0),
        }
    }

    /// As words after a heading: `· 3 changed ⬆2 ⬇1`, the ones there are.
    fn words(&self) -> String {
        let mut parts = Vec::new();
        if self.dirty > 0 {
            parts.push(format!("{} changed", self.dirty));
        }
        if self.ahead > 0 {
            parts.push(format!("⬆{}", self.ahead));
        }
        if self.behind > 0 {
            parts.push(format!("⬇{}", self.behind));
        }
        if parts.is_empty() {
            String::new()
        } else {
            format!("  · {}", parts.join(" "))
        }
    }
}

/// A category's colour.
pub(crate) fn tone_color(tone: crate::config::Tone, p: &Palette) -> Hsla {
    use crate::config::Tone;
    match tone {
        Tone::Red => p.red,
        Tone::Amber => p.amber,
        Tone::Green => p.green,
        Tone::Blue => p.button,
        Tone::Purple => gpui::hsla(272.0 / 360.0, 0.62, 0.68, 1.0),
        Tone::Grey => p.muted,
    }
}

/// A section's colour: its heading's words in the panel and its spine's
/// in the big window.
pub(crate) fn section_color(section: Section, categories: &[Category], p: &Palette) -> Hsla {
    match section {
        Section::Category(i) => categories
            .get(i as usize)
            .map_or(p.muted, |c| tone_color(c.tone, p)),
        Section::GithubOnly | Section::PullRequests => p.muted,
    }
}

/// A section's heading words, alike in the panel and on its spine.
pub(crate) fn section_text(
    section: Section,
    categories: &[Category],
    n: usize,
    chips: Chips,
) -> String {
    match section {
        Section::Category(i) => match categories.get(i as usize) {
            Some(c) => format!("{} {n} {}{}", c.glyph(), c.label, chips.words()),
            None => n.to_string(),
        },
        Section::PullRequests => format!("{n} pull requests"),
        Section::GithubOnly => format!("◌ {n} on GitHub only"),
    }
}

/// The faint wash of a section's colour behind its heading in the panel
/// and its spine in the big window, alike.
pub(crate) fn section_tint(color: Hsla) -> Hsla {
    color.opacity(0.10)
}

/// A section's spine in big mode: its fold arrow, count and name down a
/// narrow column; a click folds or opens it. Its wash and the line at its
/// side are the scene's parts, drawn under this.
pub(crate) fn spine(
    section: Section,
    color: Hsla,
    label: String,
    folded: bool,
    p: &Palette,
) -> AnyElement {
    let id: ElementId = match section {
        Section::Category(i) => ("spine-category", i as usize).into(),
        Section::GithubOnly => "spine-github-only".into(),
        Section::PullRequests => "spine-prs".into(),
    };
    let len = crate::turned_text::length(&label, SPINE_TEXT);
    div()
        .id(id)
        .flex()
        .flex_col()
        .items_center()
        .gap_1()
        .size_full()
        .pt_2()
        .cursor_pointer()
        .child(motion::lit(p.wash(0.0), true))
        .text_xs()
        .text_color(color)
        // The panel's heading turned a quarter turn anticlockwise: its
        // arrow at the top (open, its columns are to the right; folded,
        // it points up), its words below reading upwards.
        .child(
            div()
                .text_color(p.muted)
                .child(if folded { "▴" } else { "▸" }),
        )
        .child(
            canvas(
                |_, _, _| {},
                move |bounds, _, window, _| {
                    crate::turned_text::paint(window, bounds, &label, SPINE_TEXT, color)
                },
            )
            .w_full()
            .h(px(len)),
        )
        .on_click(fold(section))
        .into_any_element()
}

/// Opens a repo the way config's `repo_click` says: its folder, or its
/// GitHub page (the folder when it has none). Only opens; changes nothing.
pub fn open_repo(path: &std::path::Path, cx: &mut App) {
    let github = cx
        .try_global::<Ui>()
        .is_some_and(|ui| ui.state.read(cx).config.repo_click == crate::config::RepoClick::Github);
    // A repo with no clone has only its GitHub page.
    if github || crate::github::remote_slug(path).is_some() {
        crate::repo_menu::open_github(path, cx);
    } else {
        cx.open_with_system(path);
    }
}

fn refresh(cx: &mut App) {
    if let Some(refresh) = cx.try_global::<Ui>().map(|ui| ui.refresh.clone()) {
        refresh(cx);
    }
}

fn mode_text(mode: &WatchMode) -> String {
    match mode {
        WatchMode::Events => "Watching for changes".to_string(),
        WatchMode::Polling { reason } => format!("Polling ({reason})"),
        WatchMode::Off => "Interval only".to_string(),
    }
}

/// The colour a repo's row says how it stands in: [`status_color`], or red
/// while its default branch's checks fail.
fn repo_color(s: &RepoStatus, state: &AppState, p: &Palette) -> Hsla {
    match state.fleet.main_failing.contains_key(&s.path) {
        true => p.red,
        false => status_color(s, p),
    }
}

pub(crate) fn status_color(s: &RepoStatus, p: &Palette) -> Hsla {
    if s.remote_only || s.waiting {
        p.muted
    } else if s.error.is_some() || s.is_diverged() || s.behind > 0 {
        p.red
    } else if !s.is_synced() {
        p.amber
    } else {
        p.green
    }
}

/// One repo; a click opens its folder (and closes the panel).
fn repo_row(s: &RepoStatus, p: &Palette, mode: Mode, cx: &App) -> AnyElement {
    let color = status_color(s, p);
    let path = s.path.clone();
    let (py, gap) = match mode {
        Mode::Panel => (px(6.), px(10.)),
        Mode::Window => (px(8.), px(12.)),
    };
    div()
        .id(ElementId::Path(path.as_path().into()))
        .flex()
        .items_center()
        .gap(gap)
        .px_4()
        .py(py)
        .cursor_pointer()
        .child(motion::lit(p.wash(0.0), true))
        .on_click(move |_, window, cx| {
            open_repo(&path, cx);
            if mode == Mode::Panel {
                panel::dismiss(window, cx);
            }
        })
        .on_mouse_down(gpui::MouseButton::Right, {
            let s = s.clone();
            move |_, window, cx| {
                cx.stop_propagation();
                crate::repo_menu::show(&s, window, cx);
            }
        })
        .child(crate::repo_marks::global_mark(s, 16.0, color, cx))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_color(p.text)
                .child(s.name.clone()),
        )
        .child(
            // Long fetch errors would otherwise push the name out.
            div()
                .flex_none()
                .max_w(gpui::relative(0.6))
                .truncate()
                .text_sm()
                .text_color(color)
                .child(s.label()),
        )
        .into_any_element()
}

/// A click handler, boxed.
type OnClick = Box<dyn Fn(&gpui::ClickEvent, &mut Window, &mut App)>;

/// Big mode's pull request list at its tallest: the heading and about
/// six rows.
const WINDOW_PRS_HEIGHT: f32 = 230.;

/// The top bar's words: the headline in its colour, and the line under it.
fn titles(state: &AppState, p: &Palette) -> (SharedString, Hsla, String) {
    let unsynced = state.unsynced();
    let problem = state.problem();
    let sweeping = state.sweeping;
    let known = crate::tray::known(state);
    let headline: SharedString = crate::tray::summary(
        &TraySnapshot {
            statuses: &state.statuses,
            checking: sweeping,
            has_result: known,
            problem: problem.as_deref(),
            incomplete: state.capped.is_some(),
        },
        unsynced,
    )
    .into();
    let headline_color = match (&problem, known) {
        (None, false) => p.muted,
        (None, true) if unsynced == 0 => p.green,
        _ => p.red,
    };
    let roots = state.config.roots();
    let mut subline = roots
        .first()
        .map(|r| r.display().to_string())
        .unwrap_or_default();
    if roots.len() > 1 {
        subline.push_str(&format!(" + {} more", roots.len() - 1));
    }
    if let Some(time) = &state.last_checked {
        subline.push_str(&format!(" · checked {time}"));
    }
    if sweeping {
        subline.push_str(" · checking…");
    }
    if !state.filter.is_empty() {
        let found =
            state.sorted(&state.statuses).len() + state.sorted(&state.remote_statuses).len();
        subline = format!(
            "Filter “{}”: {found} {} · Esc clears",
            state.filter,
            if found == 1 { "repo" } else { "repos" }
        );
    }
    (headline, headline_color, subline)
}

impl Render for StatusView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        motion::begin_frame(cx);
        glance::step(self.state.read(cx), cx);
        if self.mode == Mode::Panel {
            self.list.step(window);
            return self.render_panel(window, cx);
        }
        self.table.step(window);
        PRS_SCROLL.with(|r| r.step(window));
        self.render_window(window, cx)
    }
}

/// Typing filters the repos: letters add to the filter, Backspace takes
/// one off, Esc clears it, Enter opens the first repo listed. True when
/// the key was the filter's.
fn filter_key(
    state: &Entity<AppState>,
    event: &gpui::KeyDownEvent,
    mode: Mode,
    window: &mut Window,
    cx: &mut App,
) -> bool {
    let k = &event.keystroke;
    let m = &k.modifiers;
    if m.control || m.alt || m.platform || m.function {
        return false;
    }
    let filter = state.read(cx).filter.clone();
    let new = match k.key.as_str() {
        "escape" if !filter.is_empty() => String::new(),
        "backspace" if !filter.is_empty() => {
            let mut f = filter.clone();
            f.pop();
            f
        }
        "enter" if !filter.is_empty() => {
            let shown: fn(&Category) -> bool = match mode {
                Mode::Panel => |c| c.panel,
                Mode::Window => |c| c.window,
            };
            let first = state
                .read(cx)
                .first_listed(shown, crate::state::unix_now())
                .map(|r| r.path.clone());
            if let Some(path) = first {
                open_repo(&path, cx);
                if mode == Mode::Panel {
                    panel::dismiss(window, cx);
                }
            }
            return true;
        }
        _ => match typed(k) {
            // A space can't start a filter.
            Some(c) if !(filter.is_empty() && c.trim().is_empty()) => format!("{filter}{c}"),
            _ => return false,
        },
    };
    state.update(cx, |s, cx| {
        s.filter = new;
        cx.notify();
    });
    true
}

/// The text a key press types. GPUI gives the space bar's a name but no
/// character.
pub(crate) fn typed(k: &gpui::Keystroke) -> Option<&str> {
    if k.key == "space" {
        return Some(" ");
    }
    k.key_char
        .as_deref()
        .filter(|c| !c.is_empty() && c.chars().all(|ch| !ch.is_control()))
}

/// The light rim Windows 11 draws around a window, for where gitstat
/// draws it itself (the flip, a clipped slide).
/// gitstat sets it on its windows itself (`win::set_frame_colors`), so the
/// one it draws is exactly the same and they hand over unseen.
pub(crate) fn rim(dark: bool) -> Hsla {
    gpui::rgb(rim_rgb(dark)).into()
}

thread_local! {
    /// How thick Windows draws the rim, physical px, by the scale (in
    /// hundredths) it was read at: each monitor's scale has its own.
    static RIM_PX: std::cell::RefCell<std::collections::HashMap<u32, u32>> =
        std::cell::RefCell::new(std::collections::HashMap::new());
}

fn scale_key(s: f32) -> u32 {
    (s * 100.0).round() as u32
}

/// Notes how thick Windows draws `h`'s rim at the scale it draws at, for
/// gitstat to draw its own exactly as thick.
pub(crate) fn seen_rim(h: isize) {
    if let (Some(v), Some(s)) = (win::rim_thickness(h), win::window_scale(h)) {
        RIM_PX.with(|c| {
            c.borrow_mut().insert(scale_key(s), v);
        });
    }
}

/// The rim's thickness, physical px, at scale `s`: as Windows draws it
/// there, else one logical px.
pub(crate) fn rim_width(s: f32) -> f32 {
    RIM_PX
        .with(|c| c.borrow().get(&scale_key(s)).copied())
        .map_or(s.round().max(1.0), |v| v as f32)
}

/// The rim's colour, 0xRRGGBB.
pub(crate) fn rim_rgb(dark: bool) -> u32 {
    if dark { 0x444444 } else { 0xd6d6d6 }
}

/// The big window's title bar colour, set on it and drawn by the flip.
pub(crate) fn title_bar(dark: bool) -> Hsla {
    gpui::rgb(title_bar_rgb(dark)).into()
}

/// The title bar's colour, 0xRRGGBB.
pub(crate) fn title_bar_rgb(dark: bool) -> u32 {
    if dark { 0x202020 } else { 0xf3f3f3 }
}

/// Repos synced, with local work, and needing a look.
pub(crate) fn tone_counts<'a>(statuses: impl IntoIterator<Item = &'a RepoStatus>) -> [usize; 3] {
    let mut counts = [0usize; 3];
    for s in statuses {
        let i = match crate::icon::FolderState::of(s).tone() {
            crate::icon::Tone::Synced => 0,
            crate::icon::Tone::Local => 1,
            crate::icon::Tone::Attention => 2,
        };
        counts[i] += 1;
    }
    counts
}

/// The tooltip's widest, and the characters of `text_xs` that fit in it.
const TIP_WIDTH: f32 = 320.;
const TIP_LINE_CHARS: usize = 44;

/// A tooltip of coloured lines.
struct Tip {
    lines: Vec<(SharedString, Hsla)>,
    bg: Hsla,
    border: Hsla,
}

impl Render for Tip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        tip_body(&self.lines, self.bg, self.border)
    }
}

/// What a tooltip shows: its lines on the app's tooltip plate. The
/// floating view draws the same in a window of its own.
pub(crate) fn tip_body(lines: &[(SharedString, Hsla)], bg: Hsla, border: Hsla) -> gpui::Div {
    // A line that wraps needs a definite width: under only a max width
    // its height is measured as one line and the next line overlaps it.
    let wraps = lines
        .iter()
        .any(|(text, _)| text.chars().count() > TIP_LINE_CHARS);
    div()
        .flex()
        .flex_col()
        .max_w(px(TIP_WIDTH))
        .when(wraps, |d| d.w(px(TIP_WIDTH)))
        .px_2()
        .py_1()
        .rounded_md()
        .border_1()
        .border_color(border)
        .bg(bg)
        .shadow_md()
        .text_xs()
        .children(
            lines
                .iter()
                .filter(|(text, _)| !text.is_empty())
                .map(|(text, color)| div().text_color(*color).child(text.clone())),
        )
}

/// What a repo's tooltip adds below its name and status: the rest of a
/// fetch error, the unpushed branches by name, the stash, and where the
/// actions are.
pub(crate) fn status_details(s: &RepoStatus, p: &Palette) -> Vec<(String, Hsla)> {
    let mut lines = Vec::new();
    if let Some(error) = &s.error {
        for line in error.lines().skip(1).filter(|l| !l.trim().is_empty()) {
            lines.push((line.trim().to_string(), p.muted));
        }
    }
    for (branch, n) in &s.unpushed_branches {
        let commits = if *n == 1 { "commit" } else { "commits" };
        lines.push((format!("{branch}: {n} {commits} on no remote"), p.amber));
    }
    if s.stashes > 0 {
        lines.push((format!("{} stashed", s.stashes), p.muted));
    }
    let hint = if s.error.is_some() && !s.remote_only {
        "Right-click to fetch again, or for more"
    } else {
        "Right-click for more"
    };
    lines.push((hint.to_string(), p.muted));
    lines
}

/// A tooltip builder showing `lines`.
pub(crate) fn tip(
    lines: Vec<(String, Hsla)>,
    p: &Palette,
) -> impl Fn(&mut Window, &mut App) -> gpui::AnyView + 'static {
    tip_by(move |_| lines.clone(), p)
}

/// The same for lines worked out only as it comes up.
pub(crate) fn tip_by(
    lines: impl Fn(&App) -> Vec<(String, Hsla)> + 'static,
    p: &Palette,
) -> impl Fn(&mut Window, &mut App) -> gpui::AnyView + 'static {
    let (bg, border) = (p.bg, p.border);
    move |_, cx| {
        let lines = lines(cx);
        // Nothing is pointed at while the views turn into one another.
        if crate::flip::running(cx) || lines.is_empty() {
            return cx.new(|_| gpui::EmptyView).into();
        }
        let lines = lines.into_iter().map(|(t, c)| (t.into(), c)).collect();
        cx.new(|_| Tip { lines, bg, border }).into()
    }
}

#[derive(Clone, Copy)]
pub struct Palette {
    /// Drawn for a dark theme.
    pub dark: bool,
    pub bg: Hsla,
    pub surface: Hsla,
    pub hover: Hsla,
    /// What is pressed, a step on from `hover`.
    pub press: Hsla,
    pub border: Hsla,
    pub text: Hsla,
    pub muted: Hsla,
    pub green: Hsla,
    pub red: Hsla,
    pub amber: Hsla,
    /// Agents' commits, and what was merged, as on the trees.
    pub blue: Hsla,
    pub purple: Hsla,
    pub button: Hsla,
    pub button_text: Hsla,
}

impl Palette {
    /// The wash of what the mouse can press, its corners rounded by
    /// `radius`.
    pub(crate) fn wash(&self, radius: f32) -> motion::LitLook {
        motion::LitLook {
            hover: self.hover,
            press: self.press,
            radii: gpui::Corners::all(px(radius)),
        }
    }

    pub fn for_appearance(appearance: WindowAppearance) -> Self {
        let dark = matches!(
            appearance,
            WindowAppearance::Dark | WindowAppearance::VibrantDark
        );
        if dark {
            Self {
                dark,
                bg: rgb(0x1e1f22).into(),
                surface: rgb(0x2b2d31).into(),
                hover: rgb(0x35373c).into(),
                press: rgb(0x404249).into(),
                border: rgb(0x3a3c42).into(),
                text: rgb(0xe8e8ea).into(),
                muted: rgb(0x9a9ca3).into(),
                green: rgb(0x3fb950).into(),
                red: rgb(0xf26b6b).into(),
                amber: rgb(0xd6a33b).into(),
                blue: rgb(0x4493f8).into(),
                purple: rgb(0xa371f7).into(),
                button: rgb(0x3d6fe0).into(),
                button_text: rgb(0xffffff).into(),
            }
        } else {
            Self {
                dark,
                bg: rgb(0xf6f7f9).into(),
                surface: rgb(0xffffff).into(),
                hover: rgb(0xeef0f4).into(),
                press: rgb(0xe0e4ea).into(),
                border: rgb(0xdcdfe5).into(),
                text: rgb(0x1f2328).into(),
                muted: rgb(0x656d76).into(),
                green: rgb(0x1a7f37).into(),
                red: rgb(0xcf222e).into(),
                amber: rgb(0x9a6700).into(),
                blue: rgb(0x0969da).into(),
                purple: rgb(0x8250df).into(),
                button: rgb(0x2f5fd0).into(),
                button_text: rgb(0xffffff).into(),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_place_is_found_on_a_monitor_of_another_scale() {
        // As kept from before the scale was: the primary's.
        let old: Place =
            serde_json::from_str(r#"{"x":100,"y":50,"w":200,"h":100,"maximized":false}"#).unwrap();
        assert_eq!(old.centre(1.5), (300, 150));
        // Left on a monitor of its own scale, whatever the primary's.
        let place = Place {
            x: 2000.0,
            scale: Some(1.0),
            ..old
        };
        assert_eq!(place.centre(1.5), (2100, 100));
    }
}
