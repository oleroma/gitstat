//! The always-on-top corner badge with the unsynced count, and the
//! floating view it grows into on a right click: a row per repo, its tree
//! and its icon.
//!
//! The badge is a small sheet with its count on it; the view is that
//! sheet grown, with the same corners, away from the screen's corner the
//! badge is kept by. Growing, the count fades, then the sheet grows, then
//! the rows fade in; shrinking is the same run backwards. All of it is
//! drawn inside a window that stays put, as big as the view: nothing is
//! moved or resized to animate.
//!
//! The window is always just as big as what it has to hold (the badge,
//! or the view once it grows) plus a little transparent room. When that
//! changes, a new window comes up cloaked, draws the same picture in the
//! same place, and takes the old one's place in one step, as the flip's
//! windows do: resizing a window would show a frame of it stretched or
//! empty.
//!
//! A window is opened hidden (`show: false`) and never activated: GPUI's
//! first `activate()` would apply the placement parked at creation. It is
//! placed, shown, hidden and moved natively from spawned tasks, so GPUI's
//! WndProc callbacks never meet a borrowed App.
//!
//! Clicks outside the sheet go to the window underneath through a window
//! region. A region is the only per-pixel hit test that works across
//! processes here: `WS_EX_TRANSPARENT` passes every click, `HTTRANSPARENT`
//! from `WM_NCHITTEST` only reaches windows of the same thread, and a
//! layered window's alpha hit-testing needs `UpdateLayeredWindow`, which
//! GPUI's DirectComposition swap chain doesn't use. The region is 1-bit and
//! so jagged; it is a few px larger than the sheet, which GPUI draws
//! anti-aliased with a soft shadow entirely inside it.
//!
//! Dragging with the left button moves the badge, or the view by its top
//! bar; a press that moves less than 4 px is a click. GPUI captures the
//! mouse on button-down (`SetCapture` in its `WM_LBUTTONDOWN` handler,
//! released on button-up), so moves and the release arrive while the
//! cursor is outside the small window. Positions come from the screen
//! cursor, not GPUI's window-relative ones, which shift as the window
//! moves. The window is moved with `SetWindowPos` from spawned tasks, never
//! activated. On release the position is saved as the nearest corner plus
//! offsets.

use crate::config::Corner;
use crate::git::RepoStatus;
use crate::icon::{self, Badge};
use crate::layout::{self, Drag, Rect};
use crate::motion::{PLACE_EPS, Spring};
use crate::panel::{self, Anchor};
use crate::scene::float as place;
use crate::scene::paint;
use crate::scene::panel::{TINY, line_height};
use crate::scene::parts::{Key, Part, Picture, Sheet, What, lerp_color};
use crate::scene::text::Look;
use crate::state::{AppState, FloatLists, Input};
use crate::timeline::{StripIn, Timelines, TreeBy};
use crate::view::{self, Palette, Ui};
use crate::win;
use gpui::{
    AnyElement, App, AppContext, Bounds, BoxShadow, ContentMask, Context, DispatchPhase, Element,
    ElementId, Entity, Global, GlobalElementId, Hsla, InspectorElementId, IntoElement, LayoutId,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Render, ScrollWheelEvent,
    SharedString, Style, Window, WindowBackgroundAppearance, WindowBounds, WindowHandle,
    WindowKind, WindowOptions, point, px, relative, rgb, size,
};
use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};
mod placing;
pub(crate) use placing::sync;
use placing::sync_tooltip;
mod scene;
use scene::{RowPart, Scene, contains};
mod mouse;
use mouse::{Shake, ask_take_out, down, moved, open_row, release, steady, up};
pub(crate) use mouse::{
    drop_position, drop_saved, first_strip, hwnd, origin, plate_showing, take_out_first, undo,
};

/// How often the badge rechecks the work area, fullscreen apps, its
/// z-order and the keepalive, while it is enabled.
const TICK: Duration = Duration::from_secs(2);
/// How long the badge takes to grow into the view, or back.
const GROW: Duration = Duration::from_millis(280);
/// Of that: how long the badge's count takes to fade, and how long the
/// view's rows take. The sheet grows over the rest, between the two.
const FACE: f32 = 0.18;
const ROWS: f32 = 0.24;
/// How fast a row comes to its place, as the time it takes to cover
/// most of the way, seconds.
const SETTLE: f32 = 0.045;
/// How many changes to the rows can be undone.
const UNDO_STEPS: usize = 20;

pub struct OverlayView {
    state: Entity<AppState>,
    timelines: Option<Entity<Timelines>>,
}

impl OverlayView {
    fn new(state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        cx.observe(&state, |_, _, cx| cx.notify()).detach();
        // The view's trees, and its repos' icons as they are drawn.
        let timelines = cx.try_global::<Ui>().map(|ui| ui.timelines.clone());
        if let Some(t) = &timelines {
            cx.observe(t, |_, _, cx| cx.notify()).detach();
        }
        if let Some(marks) = cx.try_global::<Ui>().map(|ui| ui.marks.clone()) {
            cx.observe(&marks, |_, _, cx| cx.notify()).detach();
        }
        Self { state, timelines }
    }
}

/// The badge's fill and its text for a badge state.
fn face(badge: Badge) -> (Hsla, String) {
    match badge {
        Badge::Checking => (rgb(0x6e7681).into(), "…".to_string()),
        Badge::Problem => (rgb(0xd29922).into(), "!".to_string()),
        Badge::AllSynced => (rgb(0x2ea043).into(), "✓".to_string()),
        Badge::Unsynced(n) => (rgb(0xd73a49).into(), icon::count_text(n)),
        Badge::Count(n) => (rgb(0x2ea043).into(), icon::count_text(n)),
    }
}

/// Text height as a share of the badge's side, smaller for longer counts.
fn text_share(text: &str) -> f32 {
    match text.chars().count() {
        0 | 1 => 0.45,
        2 => 0.38,
        _ => 0.30,
    }
}

/// How far each of the three things that change is, `g` of the way from
/// the badge to the view. Never two at once: nothing fades while the
/// sheet moves.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Pose {
    /// The badge's count, 1 on the badge.
    face: f32,
    /// The sheet, 0 the badge's and 1 the view's.
    sheet: f32,
    /// The view's rows, 1 in the view.
    rows: f32,
}

fn pose(g: f32) -> Pose {
    let g = g.clamp(0.0, 1.0);
    let k = ((g - FACE) / (1.0 - FACE - ROWS)).clamp(0.0, 1.0);
    Pose {
        face: 1.0 - (g / FACE).min(1.0),
        // Eased the same at both ends: shrinking is growing run backwards.
        sheet: k * k * (3.0 - 2.0 * k),
        rows: ((g - (1.0 - ROWS)) / ROWS).clamp(0.0, 1.0),
    }
}

/// What of the view the mouse is on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Spot {
    /// Not on it.
    #[default]
    Off,
    /// The sheet itself: where the mouse takes hold of it.
    Sheet,
    /// A row's tree, which the view is dragged by too, and its icon.
    Strip(usize),
    Icon(usize),
    /// The undo button on its plate beside the view.
    Undo,
    /// The side edge that is dragged to make the view wider.
    Edge,
    /// The pull requests' marks.
    Tail,
}

/// A row taken hold of by its icon, on its way to another place.
struct Reorder {
    path: PathBuf,
    from: usize,
    /// Where it would land now.
    to: usize,
    /// The cursor's y when it was taken, and how far it has gone since.
    start: i32,
    dy: i32,
}

impl Reorder {
    /// The view now lists `rows`, each `strip` px tall: the row goes on
    /// from the place it has there, staying under the mouse. False when it
    /// is no longer listed.
    fn follow(&mut self, rows: &[&Path], strip: i32) -> bool {
        let Some(at) = rows.iter().position(|path| *path == self.path) else {
            return false;
        };
        let moved = (at as i32 - self.from as i32) * strip;
        self.from = at;
        self.start += moved;
        self.dy -= moved;
        self.to = self.to.min(rows.len() - 1);
        true
    }
}

/// One change made to the view's lists here, to undo.
struct Change {
    before: FloatLists,
    after: FloatLists,
}

/// Where the mouse finds what, in the frame drawn last: device px from
/// the window's corner.
#[derive(Default)]
struct Spots {
    /// The rows are in: before that, and as the badge, there is only the
    /// sheet.
    live: bool,
    sheet: Rect,
    edge: Option<Rect>,
    undo: Option<Rect>,
    list: Option<Rect>,
    /// Each row and its icon's column, cut to the list.
    rows: Vec<(Rect, Rect)>,
    /// The first row's tree, cut to the list: for the self-test.
    first_strip: Option<Rect>,
    tail: Option<Rect>,
}

impl Spots {
    fn at(&self, at: (i32, i32)) -> Spot {
        if self.undo.is_some_and(|r| contains(r, at)) {
            return Spot::Undo;
        }
        if !self.live {
            return if contains(self.sheet, at) {
                Spot::Sheet
            } else {
                Spot::Off
            };
        }
        if self.edge.is_some_and(|r| contains(r, at)) {
            return Spot::Edge;
        }
        if !contains(self.sheet, at) {
            return Spot::Off;
        }
        if self.tail.is_some_and(|r| contains(r, at)) {
            return Spot::Tail;
        }
        if self.list.is_some_and(|l| contains(l, at)) {
            for (i, (rect, label)) in self.rows.iter().enumerate() {
                if contains(*label, at) {
                    return Spot::Icon(i);
                }
                if contains(*rect, at) {
                    return Spot::Strip(i);
                }
            }
        }
        Spot::Sheet
    }
}

/// The undo button's glyph, in the title bar's font, and its size,
/// logical px.
const GLYPH_UNDO: &str = "\u{e7a7}";
const GLYPH: f32 = 12.0;
/// How long the undo plate stays after the last change, and how long it
/// takes to come and go.
const PLATE_STAYS: Duration = Duration::from_secs(8);
const PLATE_FADE: f32 = 0.15;

impl Render for OverlayView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::motion::begin_frame(cx);
        let hwnd = win::hwnd(window);
        let p = Palette::for_appearance(window.appearance());
        let font = view::caption_font(cx);
        let slot = cx.default_global::<OverlaySlot>();
        let (g, moving) = slot.growth();
        let pose = pose(g);
        let (scroll, rolling) = slot.scrolled(crate::motion::now());
        let spot = slot.spot;
        let plate_alpha = slot.plate_alpha();
        let held_lists = slot.lists.clone();
        let held_corner = slot.held.map(|(_, corner)| corner);
        // Where this window is, and so where in it the badge and the view
        // are: nowhere before it is placed.
        let placed = slot
            .pane(hwnd)
            .and_then(|pane| Some((pane.area?, pane.frame, pane.plate)))
            .zip(slot.placed);
        let Some(((area, frame, plate), badge)) = placed else {
            return gpui::div().into_any_element();
        };
        let local = |r: Rect| {
            Rect::new(
                r.left - area.left,
                r.top - area.top,
                r.right - area.left,
                r.bottom - area.top,
            )
        };

        let state = self.state.read(cx);
        let cfg = &state.config;
        let (fill, text) = face(state.badge());
        let (radius, opacity) = (cfg.overlay_radius(), cfg.float_opacity());
        let corner = held_corner.unwrap_or(cfg.overlay.corner);
        let health = cfg
            .float
            .health
            .then(|| (view::tone_counts(state.checked_statuses()), state.sweeping));
        let mut rows = Vec::new();
        let mut tips = Vec::new();
        let mut names = Vec::new();
        let mut prs = Vec::new();
        let mut pr_tip = Lines::new();
        if pose.rows > 0.0 {
            // The trees end on the sheet itself: see-through, they fade
            // into nothing rather than into a colour that isn't there.
            let strip_p = Palette {
                surface: if opacity < 1.0 {
                    p.bg.opacity(0.0)
                } else {
                    p.bg
                },
                ..p
            };
            let lists = held_lists.unwrap_or_else(|| FloatLists::of(cfg));
            for (i, s) in state
                .float_repos_of(&lists, unix_now())
                .into_iter()
                .enumerate()
            {
                let color = view::status_color(s, &p);
                let (graph, label, checkout, status) = match &self.timelines {
                    Some(t) => {
                        let strip =
                            Timelines::strip(t, i, s, &strip_p, TreeBy::Itself, StripIn::Float, cx);
                        (
                            Some(strip.graph),
                            Some(strip.label),
                            strip.words.checkout,
                            strip.words.status,
                        )
                    }
                    None => (None, None, String::new(), s.label()),
                };
                let mut tip = vec![(s.name.clone(), p.text)];
                if !checkout.is_empty() {
                    tip.push((checkout, p.muted));
                }
                tip.push((status, color));
                tip.extend(
                    view::status_details(s, &p)
                        .into_iter()
                        .map(|(l, c)| (l.to_string(), c)),
                );
                tips.push(tip);
                names.push((s.path.clone(), AppState::listed_name(s)));
                rows.push(RowPart {
                    repo: Arc::new(s.clone()),
                    color,
                    graph,
                    label,
                    offset: 0,
                });
            }
            if show_prs(cfg) {
                for (repo, pr) in state.open_prs() {
                    let (color, words) = view::pr_tone(pr, &p);
                    prs.push(color);
                    let mut line = format!("{} #{}: {}", repo.name, pr.number, pr.title);
                    if !words.is_empty() {
                        line.push_str(&format!(" ({words})"));
                    }
                    pr_tip.push((line, color));
                }
            }
        }
        let strip = place::px(place::STRIP, window.scale_factor());
        let slot = cx.default_global::<OverlaySlot>();
        let paths: Vec<&Path> = names.iter().map(|(path, _)| path.as_path()).collect();
        // The rows can change while one of them is held.
        if slot
            .reorder
            .as_mut()
            .is_some_and(|r| !r.follow(&paths, strip))
        {
            slot.reorder = None;
        }
        let rows_moving = slot.settle(&paths, strip);
        let plate_moving = slot.plate_fading();
        for (row, (path, _)) in rows.iter_mut().zip(&names) {
            row.offset = slot.offset(path);
        }
        let dragged = slot
            .reorder
            .as_ref()
            .and_then(|r| names.iter().position(|(path, _)| *path == r.path));
        slot.tips = tips;
        slot.names = names;
        slot.pr_tip = pr_tip;
        slot.ink = (p.text, p.muted);
        slot.strip = strip;
        Scene {
            hwnd,
            p,
            fill,
            text: text.into(),
            pose,
            moving: moving || rows_moving || plate_moving || rolling,
            badge: local(badge),
            frame: local(frame),
            radius,
            opacity,
            health,
            rows,
            scroll,
            plate: plate.map(|r| (local(r), plate_alpha)),
            dragged,
            spot,
            font,
            prs,
            free_left: matches!(corner, Corner::TopRight | Corner::BottomRight),
        }
        .into_any_element()
    }
}

/// Whether the view shows the open pull requests' marks.
fn show_prs(cfg: &crate::config::Config) -> bool {
    cfg.float.prs && cfg.github_prs
}

fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// A window of the badge's: the one on the screen, or the one coming up
/// to take its place.
struct Pane {
    handle: WindowHandle<OverlayView>,
    hwnd: isize,
    /// Its inside on the screen, physical px, once it is placed.
    area: Option<Rect>,
    /// The view's sheet on the screen, as this window holds it, and the
    /// undo plate beside it.
    frame: Rect,
    plate: Option<Rect>,
    /// How it is cut, as last asked: see `win::shape_overlay`.
    shape: Option<Option<Vec<(Rect, i32)>>>,
    /// Frames it has drawn where it is placed.
    drawn: u32,
}

#[derive(Default)]
pub struct OverlaySlot {
    /// How the view is being shaken while dragged.
    shake: Shake,
    cur: Option<Pane>,
    /// Coming up cloaked, to take `cur`'s place once it has drawn.
    next: Option<Pane>,
    /// Where the badge was last put, in physical px. Its window is this
    /// (or, grown, the view) grown by `pad`.
    placed: Option<Rect>,
    /// Transparent physical px around the sheet, inside the window region.
    pad: i32,
    visible: bool,
    /// A left-button press on the badge, until its release.
    drag: Option<Drag>,
    /// Where the user put the badge, and the corner it is kept by there,
    /// while dragging and until the config holds it: placement uses this
    /// over the config's corner and offset.
    held: Option<(Rect, Corner)>,
    /// The next window position for the move task; `Some` while one is
    /// queued.
    move_to: Rc<Cell<Option<(i32, i32)>>>,
    /// The running timer's id; a timer whose id is no longer here stops.
    timer: Option<u64>,
    timers_started: u64,
    /// The tooltip asked for last, and where it shows once it does: drawn
    /// by `float_tip`, as this window is no bigger than what it shows.
    tip_text: Lines,
    tip_at: Option<(i32, i32)>,
    /// Counts the tooltips asked for: one whose wait is over shows only
    /// if no other was asked for meanwhile.
    tip_asked: u64,
    /// A press hushed the tooltip, until the mouse goes somewhere else.
    tip_hushed: bool,
    /// What the tooltip asked for last is of.
    tip_spot: Spot,
    /// The mouse is over the window.
    mouse_in: bool,
    /// Whether it is the view (or on its way to it); none before the
    /// first sync.
    grown: Option<bool>,
    /// On its way there: how far grown it set off, and when. No time yet
    /// while the window that holds the view is still coming up.
    anim: Option<(f32, Option<Instant>)>,
    /// How far the view's rows are scrolled, physical px.
    scroll: i32,
    /// On its way there, by the wheel.
    rolling: Option<Spring>,
    /// What of the view the mouse is on, and the button it went down on.
    spot: Spot,
    armed: Option<Spot>,
    /// What each row says under the mouse, the pull requests' marks, and
    /// the view as a whole.
    tips: Vec<Lines>,
    pr_tip: Lines,
    summary: Lines,
    /// The colours of a tooltip's words and of its hints.
    ink: (Hsla, Hsla),
    /// The rows as drawn last: each repo's path and the name it is
    /// listed by; and a row's height, device px.
    names: Vec<(PathBuf, String)>,
    strip: i32,
    /// The lists before each change made here, the latest last.
    undo: Vec<Change>,
    /// The plate that holds the undo button, while there is one.
    plate: Option<Plate>,
    /// A left press on a row's icon, and where the cursor was: a click
    /// opens the repo, a drag takes the row to another place.
    icon_press: Option<(PathBuf, (i32, i32))>,
    /// The press on the view under way is a click that opens the panel
    /// (on the sheet), or none (on a tree).
    press_opens: bool,
    /// The lists as changed here, until the config holds them.
    lists: Option<FloatLists>,
    /// A row on its way to another place.
    reorder: Option<Reorder>,
    /// How far from its place each row is drawn, device px down, for the
    /// ones that are; and when that was last worked out.
    offsets: Vec<(PathBuf, f32)>,
    offsets_at: Option<Instant>,
    /// The view's width as dragged, device px, until the config holds
    /// it; and whether the drag is still on.
    width: Option<(i32, bool)>,
    /// That drag: the cursor's x and the width when it began.
    resize: Option<(i32, i32)>,
    /// The window the press of that drag landed in, kept (unseen) while
    /// the drag lasts: it has the mouse.
    captor: Option<Pane>,
    /// The first row's tree in `cur`, client px: for the self-test.
    first_strip: Option<Rect>,
}

impl Global for OverlaySlot {}

/// A tooltip's lines, each in its colour.
type Lines = Vec<(String, Hsla)>;

/// The undo plate's coming and going.
#[derive(Clone, Copy, Debug)]
struct Plate {
    /// When it began to show: none while the window that holds it is
    /// still coming up.
    shown: Option<Instant>,
    /// When it goes.
    until: Instant,
}

impl OverlaySlot {
    /// How far the undo plate has come, 0 to 1.
    fn plate_alpha(&self) -> f32 {
        let Some(plate) = self.plate else { return 0.0 };
        let Some(shown) = plate.shown else { return 0.0 };
        let now = Instant::now();
        let came = (now.duration_since(shown).as_secs_f32() / PLATE_FADE).min(1.0);
        let left = if now >= plate.until {
            1.0 - (now.duration_since(plate.until).as_secs_f32() / PLATE_FADE).min(1.0)
        } else {
            1.0
        };
        came.min(left)
    }

    /// The plate is coming or going: drawn every frame.
    fn plate_fading(&self) -> bool {
        let Some(Plate {
            shown: Some(shown),
            until,
        }) = self.plate
        else {
            return false;
        };
        let now = Instant::now();
        now.duration_since(shown).as_secs_f32() < PLATE_FADE || now >= until
    }

    /// The plate has faded away.
    fn plate_gone(&self) -> bool {
        self.plate
            .is_some_and(|p| p.shown.is_some() && Instant::now() >= p.until)
            && self.plate_alpha() <= 0.0
    }

    /// How far grown it is now, 0 the badge and 1 the view, and whether
    /// it is on its way.
    fn growth(&self) -> (f32, bool) {
        let target = if self.grown == Some(true) { 1.0 } else { 0.0 };
        match self.anim {
            None => (target, false),
            Some((from, None)) => (from, false),
            Some((from, Some(start))) => {
                let span = (target - from).abs();
                if span <= 0.0 {
                    return (target, false);
                }
                let len = GROW.as_secs_f32() * span;
                let e = (start.elapsed().as_secs_f32() / len).min(1.0);
                (from + (target - from) * e, e < 1.0)
            }
        }
    }

    fn pane(&self, hwnd: Option<isize>) -> Option<&Pane> {
        let hwnd = hwnd?;
        [&self.cur, &self.next, &self.captor]
            .into_iter()
            .flatten()
            .find(|pane| pane.hwnd == hwnd)
    }

    /// How far from its place the row of `path` is drawn.
    fn offset(&self, path: &Path) -> i32 {
        self.offsets
            .iter()
            .find(|(p, _)| p == path)
            .map_or(0, |(_, d)| d.round() as i32)
    }

    /// How far the rows are scrolled at `now`, and whether they still move.
    fn scrolled(&self, now: Instant) -> (i32, bool) {
        match self.rolling.map(|r| r.shown(now, PLACE_EPS)) {
            Some((at, true)) => (at.round() as i32, true),
            _ => (self.scroll, false),
        }
    }

    /// The wheel took the rows to `to`: they glide there.
    fn roll(&mut self, to: i32, settle: Duration, now: Instant) {
        let mut rolling = self
            .rolling
            .unwrap_or_else(|| Spring::at_rest(self.scroll as f32));
        rolling.go(to as f32, settle, PLACE_EPS, now);
        self.rolling = Some(rolling);
        self.scroll = to;
    }

    /// Moves each row a step nearer to where it belongs: its own place,
    /// or out of the way of the row taken hold of, which goes where the
    /// mouse has it. Whether any is still on its way.
    fn settle(&mut self, rows: &[&Path], strip: i32) -> bool {
        let now = Instant::now();
        let dt = self
            .offsets_at
            .replace(now)
            .map_or(0.0, |t| now.duration_since(t).as_secs_f32())
            .min(0.05);
        let near = 1.0 - (-dt / SETTLE).exp();
        let mut next = Vec::new();
        let mut moving = false;
        for (i, path) in rows.iter().enumerate() {
            let mut d = self
                .offsets
                .iter()
                .find(|(p, _)| p == path)
                .map_or(0.0, |(_, d)| *d);
            let target = match &self.reorder {
                Some(r) if r.path == *path => {
                    d = r.dy as f32;
                    d
                }
                Some(r) if r.from < i && i <= r.to => -strip as f32,
                Some(r) if r.to <= i && i < r.from => strip as f32,
                _ => 0.0,
            };
            d += (target - d) * near;
            if (target - d).abs() < 0.5 {
                d = target;
            } else {
                moving = true;
            }
            if d != 0.0 {
                next.push((path.to_path_buf(), d));
            }
        }
        self.offsets = next;
        if !moving {
            self.offsets_at = None;
        }
        moving
    }

    /// What shows on the screen now: the view once grown, else the badge.
    fn shape(&self) -> Option<Rect> {
        let cur = self.cur.as_ref()?;
        if self.growth().0 >= 1.0 && cur.area.is_some() {
            Some(cur.frame)
        } else {
            self.placed
        }
    }
}

/// How far grown the badge was in the frame drawn last, in thousandths:
/// for the self-test, which reads it beside each picture it takes of the
/// screen.
static DRAWN: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(u32::MAX);

/// How far grown the frame drawn last is, in thousandths, if any was.
pub fn drawn() -> Option<(u16, u16, u16)> {
    let g = DRAWN.load(std::sync::atomic::Ordering::Relaxed);
    u16::try_from(g).ok().map(|g| (g, 0, 0))
}

/// At rest: whether it is the view, once nothing grows, shrinks or
/// changes windows any more.
pub fn resting(cx: &App) -> Option<bool> {
    let slot = cx.try_global::<OverlaySlot>()?;
    let cur = slot.cur.as_ref()?;
    (slot.anim.is_none() && slot.next.is_none() && cur.area.is_some() && slot.visible)
        .then_some(slot.grown == Some(true))
}

/// A window of the badge's drew a frame: one coming up counts them until
/// it can take over, and a growth that has arrived ends.
fn drew(hwnd: Option<isize>, window: &mut Window, cx: &mut App) {
    let s = window.scale_factor();
    let viewport = window.viewport_size();
    let size = (
        (f32::from(viewport.width) * s).round() as i32,
        (f32::from(viewport.height) * s).round() as i32,
    );
    let slot = cx.default_global::<OverlaySlot>();
    let (g, moving) = slot.growth();
    DRAWN.store(
        (g * 1000.0).round() as u32,
        std::sync::atomic::Ordering::Relaxed,
    );
    let arrived = matches!(slot.anim, Some((_, Some(_)))) && !moving;
    let faded = slot.plate_gone();
    let mut swap = false;
    if let Some(next) = slot.next.as_mut().filter(|n| Some(n.hwnd) == hwnd) {
        // Only frames drawn where it belongs, at the size it is to have.
        if next.area.is_some_and(|a| {
            (a.width(), a.height()) == size && win::client_rect(next.hwnd) == Some(a)
        }) {
            next.drawn += 1;
        }
        // Twice: the second is surely of that place.
        swap = next.drawn >= 2;
        if !swap {
            window.request_animation_frame();
        }
    }
    if swap {
        cx.defer(finish_swap);
    }
    if faded {
        cx.defer(sync);
    }
    if arrived {
        cx.defer(|cx| {
            let slot = cx.default_global::<OverlaySlot>();
            if matches!(slot.anim, Some((_, Some(_)))) && !slot.growth().1 {
                slot.anim = None;
            }
            sync(cx);
        });
    }
}

/// The window coming up has drawn what the one on the screen shows, in
/// the same place: it takes over in one step, between two frames.
fn finish_swap(cx: &mut App) {
    let slot = cx.default_global::<OverlaySlot>();
    let Some(next) = slot.next.take() else {
        return;
    };
    let new = next.hwnd;
    let old = slot.cur.replace(next);
    win::dwm_flush();
    win::uncloak(new);
    // What the view says stays over it.
    if let Some(tip) = crate::float_tip::shown_hwnd(cx) {
        cx.spawn(async move |_| unsafe { win::reassert_topmost(tip) })
            .detach();
    }
    if let Some(old) = old {
        win::cloak(old.hwnd);
        let slot = cx.default_global::<OverlaySlot>();
        if slot.resize.is_some() && slot.captor.is_none() {
            // The press of a drag landed in it: it has the mouse until
            // the release, so it stays, unseen.
            slot.captor = Some(old);
        } else {
            view::remove(old.handle.into(), cx);
        }
    }
    sync(cx);
}

/// Redraws the badge's windows.
fn redraw(cx: &mut App) {
    let slot = cx.default_global::<OverlaySlot>();
    let handles: Vec<_> = [&slot.cur, &slot.next]
        .into_iter()
        .flatten()
        .map(|pane| pane.handle)
        .collect();
    // Not from inside one of their own mouse events, where the window
    // is out of reach.
    cx.defer(move |cx| {
        for handle in handles {
            handle.update(cx, |_, window, _| window.refresh()).ok();
        }
    });
}

/// A right click on the badge or the view: the one becomes the other.
fn toggle(cx: &mut App) {
    let slot = cx.default_global::<OverlaySlot>();
    if slot.drag.is_some() || slot.resize.is_some() || slot.reorder.is_some() {
        return;
    }
    let grown = slot.grown == Some(true);
    if grown {
        // Shrinking ends whatever was being done to the rows.
        slot.reorder = None;
        slot.armed = None;
        slot.icon_press = None;
        // and any card: the dot under the mouse goes.
        let own = slot.cur.as_ref().map(|cur| cur.hwnd);
        if let Some(t) = cx.try_global::<Ui>().map(|ui| ui.timelines.clone()) {
            t.update(cx, |t, cx| t.drop_hover_in(own, cx));
        }
    }
    if let Some(ui) = cx.try_global::<Ui>() {
        ui.input.unbounded_send(Input::OverlayGrown(!grown)).ok();
    }
}

/// The mouse moved: what it rests on says what it is, and shows it.
fn hover(spot: Spot, cx: &mut App) {
    let slot = cx.default_global::<OverlaySlot>();
    slot.mouse_in = true;
    if slot.spot == spot {
        return;
    }
    slot.spot = spot;
    slot.tip_hushed = false;
    let text = tip_for(slot);
    sync_tooltip(text, cx);
    redraw(cx);
}

/// The mouse left the window: nothing of it is hovered any more, and
/// what was said of it goes.
pub fn left(cx: &mut App) {
    if !cx.default_global::<OverlaySlot>().mouse_in {
        return;
    }
    // A tooltip or card shows: the mouse may be on its way onto it, past
    // the view's edge. It stays a moment for the mouse to get there, and
    // as long as the mouse is on it.
    if crate::float_tip::shown_hwnd(cx).is_some() {
        crate::float_tip::watch_mouse(cx);
        return;
    }
    let_go(cx);
}

/// The mouse is gone from the view and from what it shows: its tooltip
/// and card go.
pub fn let_go(cx: &mut App) {
    if !cx.default_global::<OverlaySlot>().mouse_in {
        return;
    }
    let slot = cx.default_global::<OverlaySlot>();
    slot.mouse_in = false;
    slot.spot = Spot::Off;
    slot.tip_at = None;
    let own = slot.cur.as_ref().map(|cur| cur.hwnd);
    sync_tooltip(Vec::new(), cx);
    if let Some(t) = cx.try_global::<Ui>().map(|ui| ui.timelines.clone()) {
        t.update(cx, |t, cx| t.drop_hover_in(own, cx));
    }
    redraw(cx);
}

/// A press: the tooltip goes, until the mouse moves on to something else.
fn hush(cx: &mut App) {
    let slot = cx.default_global::<OverlaySlot>();
    slot.tip_hushed = true;
    // At once: no wait for the mouse to reach it.
    slot.tip_at = None;
    sync_tooltip(Vec::new(), cx);
}

/// What the tooltip says now: what the mouse is on, else, grown, the
/// tray's summary. A tree says nothing: its dots have their cards.
fn tip_for(slot: &OverlaySlot) -> Lines {
    if slot.growth().0 < 1.0
        || slot.reorder.is_some()
        || slot.resize.is_some()
        || slot.tip_hushed
        || !slot.mouse_in
    {
        return Lines::new();
    }
    let hint = |t: &str| (t.to_string(), slot.ink.1);
    match slot.spot {
        Spot::Icon(row) => match slot.tips.get(row) {
            Some(tip) => {
                let mut tip = tip.clone();
                tip.push(hint("Click: its GitHub page. Right-click: its folder."));
                tip.push(hint("Drag: another place. Middle-click: take it out."));
                tip
            }
            None => Lines::new(),
        },
        Spot::Strip(_) => Lines::new(),
        Spot::Undo => vec![("Undo".into(), slot.ink.0)],
        Spot::Edge => vec![hint("Drag to make it wider or narrower")],
        Spot::Tail => slot.pr_tip.clone(),
        Spot::Sheet => slot.summary.clone(),
        Spot::Off => Lines::new(),
    }
}

/// Whether the badge stays over the panel's window for now: while a flip
/// is drawn in it, unless the badge sits where the panel itself rests. The
/// badge shows over the big window, so it shows over the flip into it and
/// out of it too, and never blinks as the windows change hands.
fn badge_over_flip(cx: &App) -> bool {
    if !crate::flip::running(cx) {
        return false;
    }
    let badge = cx.try_global::<OverlaySlot>().and_then(|s| s.shape());
    match (badge, panel::last_rect(cx)) {
        (Some(b), Some(p)) => {
            !(b.left < p.right && p.left < b.right && b.top < p.bottom && p.top < b.bottom)
        }
        _ => true,
    }
}

/// The panel's window, when it belongs over the badge.
fn panel_over_badge(cx: &App) -> Option<isize> {
    panel::hwnd(cx).filter(|_| !badge_over_flip(cx))
}

/// Where the badge (or, grown, the view) is on the screen, physical px,
/// while it shows.
pub fn placed(cx: &App) -> Option<Rect> {
    let slot = cx.try_global::<OverlaySlot>()?;
    slot.shape().filter(|_| slot.visible)
}

/// A flip starts in the panel's window: the badge goes over it, where it
/// stays over the big window.
pub fn over_flip(cx: &mut App) {
    if !badge_over_flip(cx) {
        return;
    }
    let slot = cx.default_global::<OverlaySlot>();
    let mut panes: Vec<isize> = [&slot.cur, &slot.next]
        .into_iter()
        .flatten()
        .map(|pane| pane.hwnd)
        .collect();
    let visible = slot.visible;
    panes.extend(crate::float_tip::shown_hwnd(cx));
    if visible {
        cx.spawn(async move |_| {
            for h in panes {
                unsafe { win::reassert_topmost(h) };
            }
        })
        .detach();
    }
}

/// Removes the badge and stops its timer.
pub fn close(cx: &mut App) {
    let slot = cx.default_global::<OverlaySlot>();
    let panes = [slot.cur.take(), slot.next.take(), slot.captor.take()];
    slot.resize = None;
    slot.reorder = None;
    slot.plate = None;
    slot.undo.clear();
    slot.placed = None;
    slot.visible = false;
    slot.drag = None;
    slot.held = None;
    slot.timer = None;
    slot.tip_text.clear();
    slot.tip_at = None;
    slot.grown = None;
    slot.anim = None;
    for pane in panes.into_iter().flatten() {
        view::remove(pane.handle.into(), cx);
    }
    crate::float_tip::close(cx);
    win::wheel_to(None);
}

/// The panel's anchor for a badge click: the badge's rect and corner, or
/// `None` while it isn't showing (then anchor at the tray instead).
pub fn anchor(cx: &App) -> Option<Anchor> {
    let slot = cx.try_global::<OverlaySlot>()?;
    let rect = slot.shape().filter(|_| slot.visible)?;
    let corner: Corner = match slot.held {
        Some((_, corner)) => corner,
        None => cx.try_global::<Ui>()?.state.read(cx).config.overlay.corner,
    };
    Some(Anchor::Overlay { rect, corner })
}

/// Opens a window for the badge: hidden, to be placed and shown from a
/// task; `cloaked`, unseen even then, until it takes another's place.
fn open(
    state: Entity<AppState>,
    cloaked: bool,
    cx: &mut App,
) -> Option<(WindowHandle<OverlayView>, isize)> {
    let mut hwnd = None;
    let handle = cx
        .open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                    point(px(0.), px(0.)),
                    size(px(64.), px(64.)),
                ))),
                titlebar: None,
                focus: false,
                show: false,
                kind: WindowKind::PopUp,
                is_movable: false,
                is_resizable: false,
                is_minimizable: false,
                window_background: WindowBackgroundAppearance::Transparent,
                ..Default::default()
            },
            |window, cx| {
                // Only read the HWND here; styling sends messages, so it
                // runs in a task once this update has returned.
                hwnd = win::hwnd(window);
                if let Some(h) = hwnd {
                    win::keep_refresh(h);
                    if cloaked {
                        win::cloak(h);
                    }
                }
                cx.new(|cx| OverlayView::new(state, cx))
            },
        )
        .ok()?;
    Some((handle, hwnd?))
}

fn ensure_open(state: Entity<AppState>, cx: &mut App) {
    if cx
        .try_global::<OverlaySlot>()
        .and_then(|slot| slot.cur.as_ref().map(|cur| cur.handle))
        .is_some_and(|h| view::is_live(h.into(), cx))
    {
        return;
    }
    if std::env::var_os("GPUI_DISABLE_DIRECT_COMPOSITION").is_some() {
        eprintln!(
            "gitstat: GPUI_DISABLE_DIRECT_COMPOSITION is set; the badge will draw on a black square"
        );
    }
    let opened = open(state, false, cx);
    if let Some((_, h)) = opened {
        cx.spawn(async move |_| unsafe { win::style_overlay(h) })
            .detach();
    }
    let slot = cx.default_global::<OverlaySlot>();
    let next = slot.next.take();
    *slot = OverlaySlot {
        cur: opened.map(|(handle, hwnd)| Pane {
            handle,
            hwnd,
            area: None,
            frame: Rect::new(0, 0, 0, 0),
            plate: None,
            shape: None,
            drawn: 0,
        }),
        timer: slot.timer,
        timers_started: slot.timers_started,
        ..Default::default()
    };
    if let Some(next) = next {
        view::remove(next.handle.into(), cx);
    }
}

fn ensure_timer(cx: &mut App) {
    let slot = cx.default_global::<OverlaySlot>();
    if slot.timer.is_some() {
        return;
    }
    slot.timers_started += 1;
    let id = slot.timers_started;
    slot.timer = Some(id);
    cx.spawn(async move |cx| {
        loop {
            cx.background_executor().timer(TICK).await;
            if !cx.update(|cx| tick(id, cx)).unwrap_or(false) {
                break;
            }
        }
    })
    .detach();
}

/// One timer pass: Win32 queries only, no git. Returns false once this
/// timer should stop.
fn tick(id: u64, cx: &mut App) -> bool {
    let Some(slot) = cx.try_global::<OverlaySlot>() else {
        return false;
    };
    if slot.timer != Some(id) {
        return false;
    }
    // A press whose release never arrived (capture taken away mid-drag)
    // ends here rather than leaving the badge stuck to a drag.
    if slot.drag.is_some() && !win::left_button_down() {
        let slot = cx.default_global::<OverlaySlot>();
        if slot.drag.as_mut().is_some_and(|d| d.stale()) {
            release(None, cx);
        }
    }
    // So does the hold of a row or of the view's edge.
    let slot = cx.default_global::<OverlaySlot>();
    if (slot.resize.is_some() || slot.reorder.is_some()) && !win::left_button_down() {
        moved(false, cx);
    }
    let slot = cx.default_global::<OverlaySlot>();
    if slot.resize.is_none()
        && let Some(captor) = slot.captor.take()
    {
        view::remove(captor.handle.into(), cx);
    }
    let slot = cx.default_global::<OverlaySlot>();
    // Something other than us may have hidden or shown it; sync corrects
    // whatever it finds.
    if let Some(h) = slot.cur.as_ref().map(|cur| cur.hwnd) {
        let shown = win::is_visible(h);
        cx.default_global::<OverlaySlot>().visible = shown;
    }
    // A window that never came to take over (it could not be placed, or
    // never drew) is let go after two passes, and tried again.
    let slot = cx.default_global::<OverlaySlot>();
    let stuck = slot.next.take_if(|next| {
        next.drawn += 100;
        next.drawn >= 200
    });
    if let Some(next) = stuck {
        view::remove(next.handle.into(), cx);
    }
    sync(cx);
    let slot = cx.default_global::<OverlaySlot>();
    if slot.timer != Some(id) {
        return false;
    }
    let shown = slot.cur.as_ref().map(|cur| cur.hwnd);
    if let Some(h) = shown.filter(|_| slot.visible) {
        let panel = panel_over_badge(cx);
        let tip = crate::float_tip::shown_hwnd(cx);
        cx.spawn(async move |_| unsafe {
            win::reassert_topmost(h);
            // and what it says over it.
            if let Some(tip) = tip {
                win::reassert_topmost(tip);
            }
            // Topmost puts the badge above the panel; put the panel back.
            if let Some(p) = panel {
                win::panel_restack(p);
            }
        })
        .detach();
    }
    view::hide_keepalive_if_shown(cx);
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_held_row_stays_itself_as_the_rows_change() {
        let paths = ["a", "b", "c", "new"].map(PathBuf::from);
        let [a, b, c, new] = paths.each_ref().map(PathBuf::as_path);
        // "b", second of three, held 10 px below its place.
        let mut held = Reorder {
            path: b.to_path_buf(),
            from: 1,
            to: 1,
            start: 100,
            dy: 10,
        };
        assert!(held.follow(&[a, b, c], 30));
        assert_eq!((held.from, held.start, held.dy), (1, 100, 10));
        // Another comes in above it: still where the mouse has it.
        assert!(held.follow(&[new, a, b, c], 30));
        assert_eq!((held.from, held.start, held.dy), (2, 130, -20));
        // It goes itself.
        assert!(!held.follow(&[new, a, c], 30));
    }

    #[test]
    fn nothing_fades_while_the_sheet_moves() {
        for i in 0..=1000 {
            let p = pose(i as f32 / 1000.0);
            assert!(p.face == 0.0 || p.sheet == 0.0);
            assert!(p.rows == 0.0 || p.sheet == 1.0);
        }
        assert_eq!(
            pose(0.0),
            Pose {
                face: 1.0,
                sheet: 0.0,
                rows: 0.0
            }
        );
        assert_eq!(
            pose(1.0),
            Pose {
                face: 0.0,
                sheet: 1.0,
                rows: 1.0
            }
        );
    }
}
