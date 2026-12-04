//! The timeline strips: each repo's history as a row of dots joined by
//! noodles, newest at the right next to the repo's name, the tail running
//! off the left edge.
//!
//! `Timelines` owns every repo's loaded graph and loads it off the UI
//! thread, only once its strip is on screen: when the panel opens or the
//! row scrolls into view. A check of a repo marks its strip stale, and a
//! stale strip reloads the next time it is drawn. The strip itself is a
//! canvas that paints only the dots and noodles in view and hit-tests the
//! mouse against the dots it painted.

mod chrono;
pub use chrono::Axis;
mod column;
mod health;
pub(crate) mod ink;
mod maxed;
mod open;
mod table_ruler;
mod turn;

pub use column::{COLUMN_WIDTH, row_lines};
pub use turn::{Turning, paint_turning, turned};

use crate::git::RepoStatus;
use crate::graph::{self, Class, PrColors, PrState, Seg};
use crate::history::{self, Ref, Stat};
use crate::repo_graph::{More, RepoGraph};
use crate::state::AppState;
use crate::view::Palette;
use gpui::{
    Animation, AnimationExt, AnyElement, App, AppContext, BorderStyle, Bounds, ClipboardItem,
    ContentMask, Context, Corner, DispatchPhase, Entity, HitboxBehavior, Hsla, IntoElement,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, PathBuilder, Pixels,
    Point, ScrollWheelEvent, Styled, Window, anchored, canvas, deferred, div, fill,
    linear_color_stop, linear_gradient, outline, point, prelude::*, px, rgb, size,
};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Px between commits along a strip.
const STEP: f32 = 14.0;
/// A panel row's tree band: a plain strip's height.
const STRIP_BAND: f32 = crate::scene::panel::STRIP;
/// Px between lanes across a strip.
const LANE: f32 = 5.0;
/// Lanes a strip shows; the rest fold into a dimmed band at its edge. The
/// outermost sit `2 * LANE` from the centre line, so a hovered dot's glow
/// and a tag's diamond above it stay inside the strip.
const LANES: usize = 5;
/// Px a strip may paint past its top and bottom, into its neighbours'
/// empty margins, so nothing near its edge is cut flat.
pub const BLEED: f32 = 6.0;
const DOT: f32 = 3.0;
const DOT_HOVER: f32 = 4.5;
const STROKE: f32 = 1.5;
/// How wide the band under another worktree's line is.
const BAND: f32 = 7.0;
/// Px from the strip's right edge to HEAD.
const PAD: f32 = 12.0;
/// The tail fades out over this many px at the left edge.
const FADE: f32 = 24.0;
/// A dot is hit within this many px.
const HIT: f32 = 7.0;
/// Load the next page while fewer than this many px of history are left
/// past the left edge.
const PRELOAD: f32 = 1200.0;
/// The mouse rests on a dot this long before its card shows, so sweeping
/// across a strip doesn't flash cards.
const CARD_DELAY: Duration = Duration::from_millis(150);
/// How long a dot shows it was copied.
const COPIED_FOR: Duration = Duration::from_millis(900);
/// Px between a hovered dot and its card.
const CARD_GAP: f32 = 8.0;
/// A wheel step glides the strip to its new place over this long.
const GLIDE: Duration = Duration::from_millis(140);
/// A dot grows into its hover size, and back, over this long.
const GROW: Duration = Duration::from_millis(110);
/// A column's health fades in over its commits, and out, over this long.
const HEALTH_FADE: Duration = Duration::from_millis(220);
/// A card fades in over this long.
const CARD_FADE: Duration = Duration::from_millis(120);
/// How long a card stays once the mouse is off its dot, for the mouse to
/// get onto it.
const CARD_GRACE: Duration = Duration::from_millis(350);

/// Where the card that shows is on the screen, physical px, as last laid
/// out; and in which window.
#[derive(Default)]
struct CardRect(Option<(i32, i32, i32, i32)>);

impl gpui::Global for CardRect {}

/// The mouse is on the card that shows.
fn card_holds_mouse(cx: &App) -> bool {
    if on_float_tip(cx) {
        return true;
    }
    let Some(CardRect(Some((l, t, r, b)))) = cx.try_global::<CardRect>() else {
        return false;
    };
    let (x, y) = crate::win::cursor_pos();
    x >= *l && x < *r && y >= *t && y < *b
}

/// The mouse is on the floating view's card, as its window drew it.
#[cfg(windows)]
fn on_float_tip(cx: &App) -> bool {
    crate::float_tip::holds_mouse(cx)
}

#[cfg(not(windows))]
fn on_float_tip(_: &App) -> bool {
    false
}
/// How long a failed page of older history waits before it is asked again.
const MORE_RETRY: Duration = Duration::from_secs(10);

#[derive(Default)]
struct Slot {
    graph: Option<Arc<RepoGraph>>,
    error: Option<String>,
    /// The load under way, so a slower, older load can't land last.
    generation: u64,
    /// The repo's check count the graph, or the load under way, reflects;
    /// `None` until first loaded.
    checks: Option<u64>,
    /// A reload is queued or running.
    loading: bool,
    loading_more: bool,
    /// When a page of older history last failed: the next waits a while.
    more_failed: Option<Instant>,
    /// Px the strip is scrolled into the past from the newest row; HEAD's
    /// row, `RepoGraph::home`, is where it rests.
    scroll: f32,
    /// Where the strip was shown when the wheel last moved it, and when:
    /// it glides from there to `scroll`.
    glide: Option<(f32, Instant, Duration)>,
    /// Big mode's column scrolls on its own, apart from the strip: the row
    /// at its top, 0 for the newest.
    top: f32,
    /// Like `glide`, for `top`.
    top_glide: Option<(f32, Instant, Duration)>,
}

/// Where a glide from `glide` to `to` is at `now`, and whether it is still
/// going.
fn glided(to: f32, glide: Option<(f32, Instant, Duration)>, now: Instant) -> (f32, bool) {
    match glide {
        Some((from, start, over)) => {
            let t = progress(start, now, over);
            (from + (to - from) * t, t < 1.0)
        }
        None => (to, false),
    }
}

impl Slot {
    /// The scroll to draw at `now`, part way along a glide, and whether
    /// the glide is still going.
    fn shown_scroll(&self, now: Instant) -> (f32, bool) {
        glided(self.scroll, self.glide, now)
    }

    /// Moves the scroll to `to`, gliding from wherever it shows now.
    fn glide_to(&mut self, to: f32, now: Instant) {
        self.glide_over(to, now, GLIDE);
    }

    /// Moves the scroll to `to` over `over`, gliding from wherever it
    /// shows now.
    fn glide_over(&mut self, to: f32, now: Instant, over: Duration) {
        let (shown, _) = self.shown_scroll(now);
        self.glide = Some((shown, now, over));
        self.scroll = to;
    }

    /// The column's top row to draw at `now`, and whether it is gliding.
    fn shown_top(&self, now: Instant) -> (f32, bool) {
        glided(self.top, self.top_glide, now)
    }

    /// Moves the column's top to `to`, gliding from wherever it shows now.
    fn glide_top_to(&mut self, to: f32, now: Instant) {
        self.glide_top_over(to, now, GLIDE);
    }

    fn glide_top_over(&mut self, to: f32, now: Instant, over: Duration) {
        let (shown, _) = self.shown_top(now);
        self.top_glide = Some((shown, now, over));
        self.top = to;
    }
}

/// How far an `over`-long transition begun at `start` is at `now`, eased
/// out: 0 to 1, fast at first and settling gently.
fn progress(start: Instant, now: Instant, over: Duration) -> f32 {
    let t = (now.saturating_duration_since(start).as_secs_f32() / over.as_secs_f32()).min(1.0);
    1.0 - (1.0 - t).powi(3)
}

/// How far each dot has grown toward its hover size: the hovered one up,
/// the one the mouse just left down.
#[derive(Clone, Copy, Default)]
struct Grow {
    hovered: Option<(Dot, f32)>,
    left: Option<(Dot, f32)>,
}

impl Grow {
    /// 0 at rest, 1 at full hover size.
    fn of(&self, dot: Dot) -> f32 {
        match (self.hovered, self.left) {
            (Some((d, k)), _) if d == dot => k,
            (_, Some((d, k))) if d == dot => k,
            _ => 0.0,
        }
    }

    fn going(&self) -> bool {
        let moving = |g: Option<(Dot, f32)>| g.is_some_and(|(_, k)| k > 0.0 && k < 1.0);
        moving(self.hovered) || moving(self.left)
    }

    /// The radius of a dot between `rest` and `hover`.
    fn radius(&self, dot: Dot, rest: f32, hover: f32) -> f32 {
        rest + (hover - rest) * self.of(dot)
    }
}

/// A dot on a strip: a commit's row, or the uncommitted changes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Dot {
    Commit(usize),
    Wip,
}

/// The dot under the mouse.
#[derive(Clone, Debug, PartialEq)]
pub struct Hover {
    pub repo: PathBuf,
    pub dot: Dot,
    /// Window position of the dot, where the card is anchored.
    pub at: Point<Pixels>,
    /// The card goes above the dot, as it sits in the window's lower half.
    pub above: bool,
    /// The tree was dirty: a change moves every dot a step, and the WIP dot
    /// comes or goes, so the hover holds only while it doesn't.
    pub dirty: bool,
    /// The window it is in: only that one shows its card.
    pub window: Option<isize>,
    /// Its card shows: not in big mode, whose rows open to show it all.
    pub card: bool,
}

/// What a queued load reads.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Load {
    Reload,
    More,
}

/// What a load read.
enum Loaded {
    Graph(Option<Box<RepoGraph>>),
    Page(More),
}

pub struct Timelines {
    state: Entity<AppState>,
    slots: HashMap<PathBuf, Slot>,
    /// Loads waiting for one of the `git::MAX_PARALLEL` places, so a
    /// panel of many repos doesn't tie up every background thread, nor a
    /// Shift+wheel paging them all at once.
    queue: VecDeque<(PathBuf, Load)>,
    running: usize,
    /// Only ever grows, so a load for a slot since dropped and made again
    /// can't pass for the new slot's.
    generation: u64,
    hover: Option<Hover>,
    /// When `hover` began, so its dot grows.
    hover_since: Instant,
    /// The dot the mouse last left, and when, so it shrinks back.
    left: Option<(PathBuf, Dot, Instant)>,
    /// The hover has lasted `CARD_DELAY`, so its card shows.
    card: bool,
    /// Bumped each time a card comes up, so it fades in once rather than
    /// on every dot the mouse slides to.
    card_shown: u64,
    /// Bumped on every hover change, so an older card timer does nothing.
    hover_generation: u64,
    /// The mouse went off the hovered dot while its card showed: the card
    /// waits a moment for it.
    letting_go: bool,
    /// The commit whose id was just copied, flashed until its timer ends.
    copied: Option<(PathBuf, usize)>,
    copied_generation: u64,
    /// Line stats by commit id, read on first hover.
    stats: HashMap<String, Stat>,
    stats_pending: HashSet<String>,
    /// A repo whose column big mode should bring into view.
    focus: Option<PathBuf>,
    /// Each repo's GitHub PRs by branch, given to its graph as it lands.
    prs: HashMap<PathBuf, Arc<PrColors>>,
    /// Big mode columns whose header was clicked open: the column shows
    /// the repo's health in place of its commits. Whether it is open, and
    /// the fade there: from how far, since when, over how long.
    expanded: HashMap<PathBuf, (bool, f32, Instant, Duration)>,
    /// Rows past home that big mode's columns were last scrolled to
    /// together; a column with fewer rows stops at its last.
    table_top: f32,
    /// Full commit messages by id, read on first hover.
    messages: HashMap<String, Arc<str>>,
    messages_pending: HashSet<String>,
    /// Big mode's open rows ([`open`]), oldest first.
    open: Vec<open::Open>,
    /// The last open row's id.
    open_next: u64,
    /// A press on a big mode column, until the button goes up.
    press: Option<column::Press>,
    /// Panel rows opened into their chronology ([`chrono`]), the time
    /// ruler they share, a press on one, and the width of their strips.
    chrono: HashMap<PathBuf, chrono::Chrono>,
    ruler: chrono::Ruler,
    chrono_press: Option<chrono::Press>,
    chrono_width: f32,
    /// Each card's Ctrl+wheel scroll and its message's whole height, by
    /// commit id.
    chrono_cards: HashMap<String, (f32, f32)>,
    /// The mouse is on the time ruler; where that is across its window,
    /// and how wide, logical px.
    ruler_lit: bool,
    ruler_at: (f32, f32),
    /// The panel ruler's top, window px: its first line holds the
    /// heads of open slots.
    ruler_top: f32,
    /// The panel ruler's slot under the mouse that opens, lit.
    ruler_hot: Option<(chrono::Level, i64)>,
    /// The ruler gliding to its oldest end, following history in.
    seek_oldest: Option<Axis>,
    /// How far back every strip was scrolled at once (Shift+wheel).
    all_scroll: f32,
    /// The time the last zoom from a tree kept put, and when: marked on
    /// the ruler for a moment.
    ruler_pivot: Option<(f64, Instant)>,
    /// Rows the flip closed, to open again with the panel.
    chrono_parked: Vec<PathBuf>,
    /// Which commit each stack's card shows, by its newest commit's id;
    /// Ctrl+wheel short of a flip.
    chrono_pick: HashMap<String, usize>,
    chrono_flip: f32,
    /// The commit opened whole by a right click on its stack's card.
    maxed: Option<maxed::Maxed>,
    /// The files each commit opened whole changed, by id, read once.
    files: HashMap<String, Arc<Vec<history::FileStat>>>,
    files_pending: HashSet<String>,
    /// The commit the last stack opened around, and when: its card glows
    /// a moment, so the eye finds it in its finer stack.
    chrono_focus: Option<(String, Instant)>,
    /// The stacks opened, in order, by axis and key, and the commit each
    /// was opened around: Esc closes the last, and each folds back onto
    /// its commit.
    stack_trail: Vec<StackStep>,
    /// Each deck's glide, by its stack's lead.
    chrono_glides: std::cell::RefCell<HashMap<String, chrono::Glide>>,
    /// The last press on an open row was a drag, not a click.
    chrono_dragged: bool,
    /// The slots of the open rows at each level, and what they were made
    /// from.
    chrono_layouts: chrono::Layouts,
    /// The big window's table laid out in time ([`column`]): whether it
    /// is and how far on its way, the ruler down its columns, how long
    /// that ruler is, its slots at each level, whether the flip turned it
    /// off (to turn it on again as the window opens), the mouse on its
    /// ruler, the ruler's top in its window, logical px, and the time the
    /// last Ctrl+wheel kept put.
    table_chrono: chrono::Chrono,
    table_ruler: chrono::Ruler,
    table_len: f32,
    table_layouts: chrono::Layouts,
    table_parked: bool,
    /// The table's ruler's left edge, window px.
    table_ruler_left: f32,
    table_lit: bool,
    /// The table ruler's row under the mouse that opens, lit.
    table_hot: Option<(chrono::Level, i64)>,
    table_at: f32,
    table_pivot: Option<(f64, Instant)>,
    /// The table's stacks open side by side, by level and start, and a
    /// count of their changes, for its layouts' keys.
    table_stacks: HashSet<(chrono::Level, i64)>,
    table_stacks_gen: u64,
    /// The panel's open slots of stacks, as the table's.
    panel_stacks: HashSet<(chrono::Level, i64)>,
    panel_stacks_gen: u64,
    /// Each column's stacks side by side: the commits each holds, and the
    /// oldest commit's time, by the slots and history they were read for.
    stack_groups: StackGroups,
    /// The table ruler's coarse lines, run on across every column: read
    /// once a frame, not once a column.
    table_guides: std::cell::RefCell<Option<TableGuides>>,
    /// When the table's commits were made, sorted, for its ruler, by the
    /// histories they were read from.
    table_times: std::cell::RefCell<TableTimes>,
}

/// A stack opened: its axis, its level and start, and the commit (by
/// repo and id) it was opened around.
type StackStep = (
    chrono::Axis,
    (chrono::Level, i64),
    Option<(PathBuf, String)>,
);

/// The table ruler's coarse lines, with the scale, length and height
/// they were read for.
type TableGuides = (chrono::Scale, f32, f32, Arc<Vec<(f32, f32)>>);

/// The table's commit times, sorted, with the histories (length and
/// newest time each) they were read from.
type TableTimes = (Vec<(usize, i64)>, Arc<Vec<i64>>);

type StackGroups = std::cell::RefCell<
    HashMap<
        PathBuf,
        (
            (usize, usize, i64),
            Arc<(Vec<(usize, Vec<usize>)>, Option<i64>)>,
        ),
    >,
>;

/// A repo's strip in the panel ([`Timelines::strip`]).
pub struct Strip {
    /// Its tree, as big as the row's graph box.
    pub graph: AnyElement,
    /// Where the mouse finds its label, as big as that.
    pub label: AnyElement,
    /// Its label's second line: what is checked out, and how it stands.
    pub checkout: String,
    pub status: String,
    /// Logical px its chronology's ruler takes above its tree now, and
    /// its cards below it.
    pub ruler: f32,
    pub below: f32,
}

/// How many commits' line stats and messages are kept: past that, the
/// cache starts over, and the rows in view ask again.
const MAX_STATS: usize = 50_000;
const MAX_MESSAGES: usize = 2_000;

impl Timelines {
    fn keep_stat(&mut self, id: String, stat: Stat) {
        if self.stats.len() >= MAX_STATS {
            self.stats.clear();
        }
        self.stats.insert(id, stat);
    }

    fn keep_message(&mut self, id: String, message: Arc<str>) {
        if self.messages.len() >= MAX_MESSAGES {
            self.messages.clear();
        }
        self.messages.insert(id, message);
    }

    pub fn new(state: &Entity<AppState>, cx: &mut Context<Self>) -> Self {
        cx.observe(state, |this, state, cx| this.sync(&state, cx))
            .detach();
        Self {
            state: state.clone(),
            slots: HashMap::new(),
            queue: VecDeque::new(),
            running: 0,
            generation: 0,
            hover: None,
            hover_since: Instant::now(),
            left: None,
            card: false,
            card_shown: 0,
            hover_generation: 0,
            letting_go: false,
            copied: None,
            copied_generation: 0,
            stats: HashMap::new(),
            stats_pending: HashSet::new(),
            focus: None,
            prs: HashMap::new(),
            expanded: HashMap::new(),
            table_top: 0.0,
            messages: HashMap::new(),
            messages_pending: HashSet::new(),
            open: Vec::new(),
            open_next: 0,
            press: None,
            chrono: HashMap::new(),
            ruler: chrono::Ruler::default(),
            chrono_press: None,
            chrono_width: 0.0,
            chrono_cards: HashMap::new(),
            ruler_lit: false,
            ruler_at: (0.0, 0.0),
            ruler_top: 0.0,
            ruler_hot: None,
            seek_oldest: None,
            all_scroll: 0.0,
            ruler_pivot: None,
            chrono_parked: Vec::new(),
            chrono_pick: HashMap::new(),
            chrono_flip: 0.0,
            chrono_dragged: false,
            maxed: None,
            chrono_focus: None,
            stack_trail: Vec::new(),
            files: HashMap::new(),
            files_pending: HashSet::new(),
            chrono_glides: Default::default(),
            chrono_layouts: Default::default(),
            table_chrono: chrono::Chrono::closed(),
            table_ruler: chrono::Ruler::table(),
            table_len: 0.0,
            table_layouts: Default::default(),
            // The window's table opens side by side in time from the start.
            table_parked: true,
            table_ruler_left: 0.0,
            table_lit: false,
            table_hot: None,
            table_at: 0.0,
            table_pivot: None,
            table_stacks: HashSet::new(),
            table_stacks_gen: 0,
            panel_stacks: HashSet::new(),
            panel_stacks_gen: 0,
            stack_groups: Default::default(),
            table_guides: Default::default(),
            table_times: Default::default(),
        }
    }

    /// A repo's loaded graph, for the flip.
    pub fn graph_of(&self, path: &Path) -> Option<Arc<RepoGraph>> {
        self.slots.get(path)?.graph.clone()
    }

    /// Whether `path`'s column shows its health rather than its commits.
    pub fn header_open(&self, path: &Path) -> bool {
        self.expanded.get(path).is_some_and(|e| e.0)
    }

    /// How far `path`'s health shows over its commits at `now`, 0 to 1,
    /// and whether it is fading.
    fn health_shown(&self, path: &Path, now: Instant) -> (f32, bool) {
        match self.expanded.get(path) {
            Some(&(open, from, since, over)) => {
                let to = if open { 1.0 } else { 0.0 };
                let k = progress(since, now, over);
                (from + (to - from) * k, k < 1.0)
            }
            None => (0.0, false),
        }
    }

    /// Shows `path`'s health in its column, or its commits again, fading
    /// over `over`.
    fn set_header(&mut self, path: &Path, open: bool, over: Duration) {
        let now = Instant::now();
        let (from, _) = self.health_shown(path, now);
        self.expanded
            .insert(path.to_path_buf(), (open, from, now, over));
    }

    pub fn toggle_header(&mut self, path: &Path, cx: &mut Context<Self>) {
        let open = !self.header_open(path);
        self.set_header(path, open, HEALTH_FADE);
        self.unhover();
        cx.notify();
    }

    /// The repo's GitHub page, once its graph has loaded.
    pub fn web(&self, path: &Path) -> Option<String> {
        self.slots.get(path)?.graph.as_ref()?.info.web.clone()
    }

    /// Sets the PR states `path`'s graph colours its branches by. Cheap
    /// when nothing changed, so it can be called on every PR refresh.
    pub fn set_prs(&mut self, path: &Path, prs: PrColors, cx: &mut Context<Self>) {
        if self.prs.get(path).map(|p| p.as_ref()) == Some(&prs)
            || (prs.is_empty() && !self.prs.contains_key(path))
        {
            return;
        }
        let prs = Arc::new(prs);
        self.prs.insert(path.to_path_buf(), prs.clone());
        if let Some(g) = self.slots.get_mut(path).and_then(|s| s.graph.as_mut()) {
            Arc::make_mut(g).prs = prs;
            cx.notify();
        }
    }

    /// Forgets the repos gone from the list, and loads the trees of the
    /// rest that are new or checked since.
    fn sync(&mut self, state: &Entity<AppState>, cx: &mut Context<Self>) {
        let s = state.read(cx);
        let listed: HashSet<&Path> = s
            .statuses
            .iter()
            .chain(&s.remote_statuses)
            .map(|s| s.path.as_path())
            .collect();
        self.slots.retain(|p, _| listed.contains(p.as_path()));
        self.prs.retain(|p, _| listed.contains(p.as_path()));
        self.queue.retain(|(p, _)| listed.contains(p.as_path()));
        // Every tree loads, and reloads after each check, in the
        // background, so the panel and the window open with them all
        // drawn. GitHub-only repos only while their section is open: their
        // history is fetched from GitHub. From the top of the panel down,
        // so what shows first is drawn first.
        let mut wanted: Vec<PathBuf> = s.panel_order();
        if !s.folded(crate::config::Section::GithubOnly) {
            wanted.extend(s.remote_statuses.iter().map(|s| s.path.clone()));
        }
        for path in wanted {
            self.shown(&path, cx);
        }
    }

    /// `path`'s strip is on screen: loads it if it never was, or reloads it
    /// if the repo was checked since.
    fn shown(&mut self, path: &Path, cx: &mut Context<Self>) {
        let checks = self.state.read(cx).checks(path);
        let slot = self.slots.entry(path.to_path_buf()).or_default();
        // A load under way finishes first; its redraw comes back here.
        if slot.loading || slot.checks == Some(checks) {
            return;
        }
        slot.checks = Some(checks);
        self.reload(path.to_path_buf(), cx);
    }

    fn reload(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.generation += 1;
        let slot = self.slots.entry(path.clone()).or_default();
        slot.generation = self.generation;
        slot.loading = true;
        slot.loading_more = false;
        // A page queued for the old graph would land on the new one.
        self.queue
            .retain(|(p, load)| !(*p == path && *load == Load::More));
        let entry = (path, Load::Reload);
        if !self.queue.contains(&entry) {
            self.queue.push_back(entry);
        }
        self.start_loads(cx);
    }

    /// Starts queued loads while there is room.
    fn start_loads(&mut self, cx: &mut Context<Self>) {
        while self.running < crate::git::MAX_PARALLEL {
            let Some((path, load)) = self.queue.pop_front() else {
                return;
            };
            let Some(slot) = self.slots.get_mut(&path) else {
                continue;
            };
            let generation = slot.generation;
            let prev = slot.graph.clone();
            let repo = path.clone();
            let task = match (load, prev) {
                // A GitHub repo with no clone: its history comes from GitHub,
                // all of it at once.
                (Load::Reload, _) if crate::github::remote_slug(&repo).is_some() => cx
                    .background_spawn(async move {
                        let slug = crate::github::remote_slug(&repo).unwrap_or_default();
                        let h = crate::github::remote_history(slug)?;
                        let web = format!("https://github.com/{slug}");
                        Ok(Loaded::Graph(Some(Box::new(RepoGraph::from_remote(
                            h, web,
                        )))))
                    }),
                (Load::Reload, prev) => cx.background_spawn(async move {
                    RepoGraph::load(&repo, prev.as_deref(), history::PAGE_SIZE)
                        .map(|g| Loaded::Graph(g.map(Box::new)))
                }),
                (Load::More, Some(graph)) => cx.background_spawn(async move {
                    graph.more(&repo, history::PAGE_SIZE).map(Loaded::Page)
                }),
                (Load::More, None) => {
                    slot.loading_more = false;
                    continue;
                }
            };
            self.running += 1;
            cx.spawn(async move |this, cx| {
                let result = task.await;
                this.update(cx, |this, cx| {
                    this.running -= 1;
                    this.start_loads(cx);
                    this.landed(path, generation, result, cx);
                })
                .ok();
            })
            .detach();
        }
    }

    fn landed(
        &mut self,
        path: PathBuf,
        generation: u64,
        result: Result<Loaded, String>,
        cx: &mut Context<Self>,
    ) {
        // Never under a flip, or the glide home before one: the trees it
        // turns stay as it planned them, and the new ones land after.
        if crate::flip::running(cx) {
            cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(50))
                        .await;
                    if !cx.update(|cx| crate::flip::running(cx)).unwrap_or(false) {
                        break;
                    }
                }
                this.update(cx, |this, cx| this.landed(path, generation, result, cx))
                    .ok();
            })
            .detach();
            return;
        }
        let Some(slot) = self.slots.get_mut(&path) else {
            return;
        };
        if slot.generation != generation {
            return;
        }
        match result {
            Ok(Loaded::Graph(Some(g))) => {
                slot.loading = false;
                // Rows shift under a reload; the view keeps its commit.
                let at = slot.scroll / STEP;
                // A first load starts at the newest commits.
                let row = match &slot.graph {
                    Some(old) => g.carry_scroll(old, at),
                    None => 0.0,
                };
                slot.scroll = row * STEP;
                slot.glide = None;
                slot.top = match &slot.graph {
                    Some(old) => column::carry_top(&g, old, slot.top),
                    None => 0.0,
                };
                slot.top_glide = None;
                let mut g = *g;
                if let Some(prs) = self.prs.get(&path) {
                    g.prs = prs.clone();
                }
                slot.graph = Some(Arc::new(g));
                slot.error = None;
                slot.more_failed = None;
                if self.hover.as_ref().is_some_and(|h| h.repo == path) {
                    self.unhover();
                }
            }
            Ok(Loaded::Graph(None)) => {
                slot.loading = false;
                slot.error = None;
            }
            // The last frame's paint has let go of the graph, so this
            // appends in place rather than copying it all.
            Ok(Loaded::Page(More::Page(commits, end))) => {
                slot.loading_more = false;
                if let Some(g) = &mut slot.graph {
                    Arc::make_mut(g).append(commits, end);
                }
                // On its way to the oldest end: on, with this page in.
                if let Some(a) = self.seek_oldest {
                    self.seek_end(a, true, cx);
                }
            }
            Ok(Loaded::Page(More::Reload)) => self.reload(path, cx),
            // A repo with a graph keeps it, and its status label: a page
            // of older history that failed (or a reload) is no reason to
            // call the whole history unreadable.
            Err(_) if slot.graph.is_some() => {
                if slot.loading_more && !slot.loading {
                    slot.more_failed = Some(Instant::now());
                }
                slot.loading = false;
                slot.loading_more = false;
            }
            Err(e) => {
                slot.loading = false;
                slot.loading_more = false;
                slot.error = Some(e);
            }
        }
        cx.notify();
    }

    fn load_more(&mut self, path: &Path, cx: &mut Context<Self>) {
        let Some(slot) = self.slots.get_mut(path) else {
            return;
        };
        let Some(graph) = &slot.graph else {
            return;
        };
        // A reload under way would land under the page, or the page on it.
        if slot.loading || slot.loading_more || graph.end {
            return;
        }
        if slot.more_failed.is_some_and(|at| at.elapsed() < MORE_RETRY) {
            return;
        }
        slot.loading_more = true;
        self.queue.push_back((path.to_path_buf(), Load::More));
        self.start_loads(cx);
    }

    /// Scrolls one strip, or every strip with `all`, by `dx` px into the
    /// past (negative: toward HEAD), loading more history near the end.
    fn scroll(&mut self, path: &Path, dx: f32, all: bool, cx: &mut Context<Self>) {
        let now = Instant::now();
        let mut more = Vec::new();
        let width = self.chrono_width;
        // Every strip at once: one scroll for all, as far as the longest
        // goes; each stops at its oldest commit, and the ones stopped
        // grey out.
        if all {
            let top = self
                .slots
                .values()
                .filter_map(|s| s.graph.as_deref())
                .map(|g| scroll_max(g, width))
                .fold(0.0f32, f32::max);
            self.all_scroll = (self.all_scroll + dx).clamp(0.0, top);
        }
        let shared = self.all_scroll;
        for (p, slot) in self.slots.iter_mut() {
            if !all && p != path {
                continue;
            }
            let Some(g) = &slot.graph else { continue };
            let rows = g.commits.len() as f32;
            let max = scroll_max(g, width);
            let to = if all {
                shared.min(max)
            } else {
                (slot.scroll + dx).clamp(0.0, max)
            };
            if !g.end && rows * STEP - to < PRELOAD {
                more.push(p.clone());
            }
            slot.glide_to(to, now);
        }
        for p in more {
            self.load_more(&p, cx);
        }
        self.unhover();
        cx.notify();
    }

    /// No dot is hovered any more, and its card goes: the view under the
    /// mouse is moving away.
    pub fn drop_hover(&mut self, cx: &mut Context<Self>) {
        if self.hover.is_some() {
            self.unhover();
            cx.notify();
        }
    }

    /// No dot of `window` is hovered any more: the mouse left it.
    pub fn drop_hover_in(&mut self, window: Option<isize>, cx: &mut Context<Self>) {
        if self.hover.as_ref().is_some_and(|h| h.window == window) {
            self.unhover();
            cx.notify();
        }
    }

    fn unhover(&mut self) {
        self.letting_go = false;
        self.leave(Instant::now());
        self.hover = None;
        self.card = false;
        self.hover_generation += 1;
    }

    /// Every strip and column back at its newest commits, as the panel or
    /// the big window opens: neither ever opens scrolled into the past.
    pub fn show_newest(&mut self, cx: &mut Context<Self>) {
        for slot in self.slots.values_mut() {
            slot.scroll = 0.0;
            slot.glide = None;
            slot.top = 0.0;
            slot.top_glide = None;
        }
        self.table_top = 0.0;
        self.open.clear();
        self.expanded.clear();
        // Rows open into their chronology stay open, as they were left.
        self.chrono_resume();
        self.chrono_press = None;
        self.unhover();
        cx.notify();
    }

    /// Whether any strip or column is gliding now.
    pub fn gliding(&self) -> bool {
        let now = Instant::now();
        self.open_moving(now)
            || self.chrono_moving(now)
            || self.expanded.keys().any(|p| self.health_shown(p, now).1)
            || self
                .slots
                .values()
                .any(|s| s.shown_scroll(now).1 || s.shown_top(now).1)
    }

    /// Every strip and column scrolls back to its newest commits over
    /// `over`, as the flip starts from them: true when any had to, false
    /// when all are there already.
    pub fn glide_newest(&mut self, over: Duration, cx: &mut Context<Self>) -> bool {
        let now = Instant::now();
        let mut moving = false;
        for slot in self.slots.values_mut() {
            if slot.shown_scroll(now).0.abs() > 0.5 {
                slot.glide_over(0.0, now, over);
                moving = true;
            } else {
                slot.scroll = 0.0;
                slot.glide = None;
            }
            if slot.shown_top(now).0.abs() > 0.01 {
                slot.glide_top_over(0.0, now, over);
                moving = true;
            } else {
                slot.top = 0.0;
                slot.top_glide = None;
            }
        }
        self.table_top = 0.0;
        // Open rows close with the glide, so the flip starts from rows at
        // rest.
        moving |= self.close_all(over, cx);
        // And the panel's rows open into their chronology.
        moving |= self.close_chrono(over);
        // So do the columns showing their health.
        let shown: Vec<PathBuf> = self
            .expanded
            .iter()
            .filter(|(_, e)| e.0)
            .map(|(p, _)| p.clone())
            .collect();
        for p in shown {
            self.set_header(&p, false, over);
            moving = true;
        }
        if moving {
            self.unhover();
            cx.notify();
        }
        moving
    }

    /// Px `path`'s strip is scrolled into the past, as it will rest: for
    /// the self-test.
    pub fn scrolled(&self, path: &Path) -> Option<f32> {
        self.slots.get(path).map(|s| s.scroll)
    }

    pub fn scroll_home(&mut self, path: &Path, cx: &mut Context<Self>) {
        if let Some(slot) = self.slots.get_mut(path) {
            let home = slot.graph.as_ref().map_or(0.0, |g| g.home() * STEP);
            slot.glide_to(home, Instant::now());
            cx.notify();
        }
    }

    /// The hovered dot, if any, starts shrinking back.
    fn leave(&mut self, now: Instant) {
        if let Some(h) = &self.hover {
            self.left = Some((h.repo.clone(), h.dot, now));
        }
    }

    /// How far `path`'s dots have grown into their hover size at `now`.
    fn grow(&self, path: &Path, dirty: bool, now: Instant) -> Grow {
        Grow {
            hovered: self
                .hover
                .as_ref()
                .filter(|h| h.repo == path && h.dirty == dirty)
                .map(|h| (h.dot, progress(self.hover_since, now, GROW))),
            left: self
                .left
                .as_ref()
                .filter(|(p, ..)| p == path)
                .map(|&(_, dot, at)| (dot, 1.0 - progress(at, now, GROW)))
                .filter(|&(_, k)| k > 0.0),
        }
    }

    /// The mouse moved to `pos` over `path`'s strip, onto a dot or off them;
    /// `card`, the dot's card shows once the mouse settles.
    fn hover_at(
        &mut self,
        path: &Path,
        pos: Point<Pixels>,
        hit: Option<(Dot, Point<Pixels>, bool, bool)>,
        window: Option<isize>,
        card: bool,
        cx: &mut Context<Self>,
    ) {
        // Dragging the table, no dot is hovered.
        if self.dragging() {
            return;
        }
        // On the card that shows, the dots it covers are out of reach.
        if self.card && self.hover.is_some() && card_holds_mouse(cx) {
            return;
        }
        let new = match hit {
            Some((dot, at, above, dirty)) => Some(Hover {
                repo: path.to_path_buf(),
                dot,
                at,
                above,
                dirty,
                window,
                card,
            }),
            // Another strip's hover is not ours to clear.
            None if self.hover.as_ref().is_some_and(|h| h.repo != path) => return,
            // A card snapped over its dot, in a short window, hides the dot
            // from the strip; dropping the hover would hide the card and
            // bring it back on every move.
            None if self.card
                && self.hover.as_ref().is_some_and(|h| {
                    f32::from(h.at.x - pos.x).hypot(f32::from(h.at.y - pos.y)) <= HIT
                }) =>
            {
                return;
            }
            // Off a dot whose card shows: the mouse may be on its way to
            // the card, which stays a moment for it to get there, and for
            // as long as it is on it.
            None if self.card && self.hover.is_some() => {
                if !self.letting_go {
                    self.letting_go = true;
                    let held = self.hover.clone();
                    let timer = cx.background_executor().timer(CARD_GRACE);
                    cx.spawn(async move |this, cx| {
                        timer.await;
                        let mut wait = Duration::from_millis(40);
                        loop {
                            let on_card = cx.update(|cx| card_holds_mouse(cx)).unwrap_or(false);
                            let again = this
                                .update(cx, |this, cx| {
                                    if this.hover != held {
                                        this.letting_go = false;
                                        return false;
                                    }
                                    if on_card {
                                        return true;
                                    }
                                    this.letting_go = false;
                                    this.unhover();
                                    cx.notify();
                                    false
                                })
                                .unwrap_or(false);
                            if !again {
                                break;
                            }
                            cx.background_executor().timer(wait).await;
                            wait = Duration::from_millis(40);
                        }
                    })
                    .detach();
                }
                return;
            }
            None => None,
        };
        if new == self.hover {
            return;
        }
        // Sliding from dot to dot keeps a card already up; a fresh hover
        // waits for the mouse to settle.
        let sliding = self.card && self.hover.is_some() && new.is_some();
        // The line counts only show on the card, so a mouse passing over
        // dots on its way somewhere doesn't start a git call for each.
        if sliding {
            self.request_hovered_stat(new.as_ref(), cx);
        }
        let now = Instant::now();
        self.letting_go = false;
        self.leave(now);
        self.hover_since = now;
        self.hover = new;
        self.hover_generation += 1;
        self.card = sliding;
        if self.hover.is_some() && !sliding {
            let generation = self.hover_generation;
            let timer = cx.background_executor().timer(CARD_DELAY);
            cx.spawn(async move |this, cx| {
                timer.await;
                this.update(cx, |this, cx| {
                    if this.hover_generation == generation
                        && this.hover.as_ref().is_some_and(|h| h.card)
                    {
                        this.card = true;
                        this.card_shown += 1;
                        let hover = this.hover.clone();
                        this.request_hovered_stat(hover.as_ref(), cx);
                        cx.notify();
                    }
                })
                .ok();
            })
            .detach();
        }
        cx.notify();
    }

    /// Flashes `row`'s dot, its id now on the clipboard.
    fn flash_copied(&mut self, path: &Path, row: usize, cx: &mut Context<Self>) {
        self.copied = Some((path.to_path_buf(), row));
        self.copied_generation += 1;
        let generation = self.copied_generation;
        let timer = cx.background_executor().timer(COPIED_FOR);
        cx.spawn(async move |this, cx| {
            timer.await;
            this.update(cx, |this, cx| {
                if this.copied_generation == generation {
                    this.copied = None;
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn request_hovered_stat(&mut self, hover: Option<&Hover>, cx: &mut Context<Self>) {
        if let Some(Hover {
            dot: Dot::Commit(row),
            repo,
            ..
        }) = hover
        {
            self.request_stat(repo, *row, cx);
            self.request_message(repo, *row, cx);
        }
    }

    /// Reads the whole message of the commit at `row`, for its card. A
    /// GitHub-only repo's history came with its messages.
    fn request_message(&mut self, path: &Path, row: usize, cx: &mut Context<Self>) {
        if crate::github::remote_slug(path).is_some() {
            return;
        }
        let Some(id) = self.commit_id(path, row) else {
            return;
        };
        if self.messages.contains_key(&id) || !self.messages_pending.insert(id.clone()) {
            return;
        }
        let repo = path.to_path_buf();
        let key = id.clone();
        let task = cx.background_spawn(async move { history::message(&repo, &key) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| {
                this.messages_pending.remove(&id);
                if let Ok(message) = result {
                    this.keep_message(id, message.into());
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    fn request_stat(&mut self, path: &Path, row: usize, cx: &mut Context<Self>) {
        // A GitHub-only repo has no clone to ask.
        if crate::github::remote_slug(path).is_some() {
            return;
        }
        let Some(id) = self.commit_id(path, row) else {
            return;
        };
        if self.stats.contains_key(&id) || !self.stats_pending.insert(id.clone()) {
            return;
        }
        let repo = path.to_path_buf();
        let key = id.clone();
        let task = cx.background_spawn(async move { history::stat(&repo, &key) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| {
                this.stats_pending.remove(&id);
                if let Ok(stat) = result {
                    this.keep_stat(id, stat);
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// Esc in the panel: closes its chronology's last level opened, if
    /// any is open.
    pub fn escape_panel(&mut self, cx: &mut Context<Self>) -> bool {
        self.escape_level(chrono::Axis::Panel, cx)
    }

    /// Esc in the window: closes its table's last level opened, if any is
    /// open; else the maximised commit.
    pub fn escape_table(&mut self, cx: &mut Context<Self>) -> bool {
        if self.maxed.take().is_some() {
            cx.notify();
            return true;
        }
        self.table_on() && self.escape_level(chrono::Axis::Table, cx)
    }

    fn commit_id(&self, path: &Path, row: usize) -> Option<String> {
        let g = self.slots.get(path)?.graph.as_ref()?;
        Some(g.commits.get(row)?.id.clone())
    }

    /// One repo's strip in the panel: what lies under its row's parts (its
    /// tree, and where the mouse finds its label), and its label's words
    /// for the scene to draw. `float`, it is the floating view's: that
    /// window is no bigger than the view, so it says what the mouse rests
    /// on itself, and a click opens the big window through the panel.
    #[allow(clippy::too_many_arguments)]
    #[allow(clippy::too_many_lines, reason = "over the limit today; split in cleanup step 4")]
    pub fn strip(
        this: &Entity<Timelines>,
        index: usize,
        status: &RepoStatus,
        p: &Palette,
        dark: bool,
        tree: bool,
        float: bool,
        cx: &App,
    ) -> Strip {
        let t = this.read(cx);
        let path = status.path.clone();
        let slot = t.slots.get(&path);
        let graph = slot.and_then(|s| s.graph.clone());
        let now = Instant::now();
        let (scroll, gliding) = slot.map_or((0.0, false), |s| s.shown_scroll(now));
        let error = slot.and_then(|s| s.error.clone());
        let dirty = status.dirty;
        let grow = t.grow(&path, dirty, now);
        // Opened into its chronology: how far, and the ruler it is on.
        let (open_t, opening) = if float {
            (0.0, false)
        } else {
            t.chrono_shown(&path, now)
        };
        let (scale, zooming) = t.scale(now);
        let time = (open_t > 0.0).then_some((scale.clone(), open_t));
        // Greyed once it has no older commits where the others still go:
        // scrolled together past its first commit, or on the ruler with
        // its first commit right of the strip's left end.
        let grey = match graph.as_deref().filter(|g| g.end && !float) {
            None => 0.0,
            Some(g) => {
                let width = t.chrono_width;
                let max = scroll_max(g, width);
                let plain = if slot.is_some_and(|s| s.scroll >= max - 0.5) {
                    ((t.all_scroll - max) / STEP).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let first = g.commits.iter().map(|c| c.time).min();
                let timed = first.map_or(0.0, |f| {
                    ((scale.x(width, f as f64) - PAD - STEP) / FADE).clamp(0.0, 1.0)
                });
                (plain * (1.0 - open_t)).max(timed * open_t)
            }
        };
        // The ruler is the panel's own, at its top.
        let ruler = 0.0;
        // Side by side, each card is a deck, taller than a card in time.
        let below = open_t * chrono::below(scale.slotted());
        // Its commits' cards, laid out where their dots will be.
        let width = t.chrono_width;
        let groups: Arc<Vec<chrono::Group>> = Arc::new(match (&graph, open_t > 0.0) {
            (Some(g), true) => {
                let dots: Vec<(usize, f32)> = g
                    .commits
                    .iter()
                    .enumerate()
                    .map(|(row, _)| (row, scale.x(width, chrono::moment(g, row))))
                    .collect();
                // Laid out in slots, a card for each slot; in time, the
                // cards that would meet stack.
                let mut groups = if scale.slotted() >= 1.0 {
                    chrono::slot_groups(&dots, width)
                } else {
                    chrono::groups(&dots, width)
                };
                for gr in &mut groups {
                    gr.shown = t.picked(g, gr);
                }
                groups
            }
            _ => Vec::new(),
        });
        let (cards, decks_moving) = match &graph {
            Some(g) if open_t > 0.0 => t.chrono_cards(
                this,
                g,
                &path,
                &groups,
                (ruler + STRIP_BAND + chrono::STEM, width, open_t),
                g.info.web.as_deref(),
                &Colors::new(dark, p),
                p,
            ),
            _ => (Vec::new(), false),
        };
        // The commit opened whole, over its stack's card from its top to
        // the strip's foot, as wide as the card.
        let maxed = graph.as_ref().filter(|_| open_t > 0.0).and_then(|g| {
            let lead = &t.maxed.as_ref().filter(|m| m.path == path)?.ids[0];
            let gr = groups.iter().find(|gr| {
                gr.rows
                    .first()
                    .and_then(|&r| g.commits.get(r))
                    .is_some_and(|c| &c.id == lead)
            })?;
            let view = t.maxed_view(this, g, &path, &Colors::new(dark, p), p)?;
            Some(
                div()
                    .absolute()
                    .left(px(gr.left))
                    .w(px(chrono::CARD_W))
                    .bottom_0()
                    .top(px(ruler + STRIP_BAND + chrono::STEM))
                    .child(view),
            )
        });
        let wanted: Vec<usize> = groups
            .iter()
            .filter_map(|g| g.rows.get(g.shown).copied())
            .collect();
        // Each commit in a stack: its stack's newest commit's id, and its
        // place in that stack, for a click on its dot to put it on top.
        let picks: Arc<HashMap<usize, (String, usize)>> = Arc::new(match &graph {
            Some(g) => groups
                .iter()
                .filter_map(|gr| {
                    let lead = g.commits.get(*gr.rows.first()?)?.id.clone();
                    Some(
                        gr.rows
                            .iter()
                            .enumerate()
                            .map(move |(k, &r)| (r, (lead.clone(), k))),
                    )
                })
                .flatten()
                .collect(),
            None => HashMap::new(),
        });
        let wheel_picks = picks.clone();
        // Where each stack's card meets its stem, and the moment of the
        // commit it shows.
        let leads: Vec<(f32, f64)> = match &graph {
            Some(g) => groups
                .iter()
                .filter_map(|gr| {
                    let row = *gr.rows.get(gr.shown)?;
                    Some((gr.attach, chrono::moment(g, row)))
                })
                .collect(),
            None => Vec::new(),
        };
        let painted_groups = groups.clone();
        let stem_fades: Vec<f32> = vec![1.0; groups.len()];
        let is_open = !float && t.chrono_open(&path);
        let moving = gliding
            || grow.going()
            || opening
            || decks_moving
            || t.focus_moving(Instant::now())
            || (time.is_some() && zooming);
        let strip_bounds = std::rc::Rc::new(std::cell::Cell::new(None::<Bounds<Pixels>>));
        let painted_bounds = strip_bounds.clone();
        // The dots as last painted, for Ctrl+wheel on one.
        let strip_dots =
            std::rc::Rc::new(std::cell::RefCell::new(Vec::<(Point<Pixels>, Dot)>::new()));
        let painted_dots = strip_dots.clone();
        let copied = t
            .copied
            .as_ref()
            .filter(|(p, _)| *p == path)
            .map(|&(_, row)| row);
        let colors = Colors::new(dark, p);
        let web = graph.as_ref().and_then(|g| g.info.web.clone());

        let checkout = match graph.as_ref().map(|g| &g.info.checkout) {
            Some(crate::repo_info::Checkout::Branch(b) | crate::repo_info::Checkout::Unborn(b)) => {
                b.clone()
            }
            Some(crate::repo_info::Checkout::Detached(h)) => format!("@{h}"),
            None => String::new(),
        };
        let status_color = crate::view::status_color(status, p);

        let entity = this.clone();
        let paint_path = path.clone();
        let (shown, shown_path) = (this.clone(), path.clone());
        let surface = p.surface;
        let painter = canvas(
            // Only strips inside the list's scrolled viewport load.
            move |bounds, window, cx| {
                if window.content_mask().bounds.intersects(&bounds) {
                    shown.update(cx, |t, cx| {
                        t.shown(&shown_path, cx);
                        // The cards follow the strip as the panel's width
                        // changes; its title opens rows at that width too.
                        t.chrono_width = f32::from(bounds.size.width);
                        if !wanted.is_empty() {
                            t.want_cards(&shown_path, &wanted, cx);
                        }
                    });
                }
                // The mouse handlers act only while this hitbox is hovered,
                // so the hover card, which occludes it, keeps its clicks.
                window.insert_hitbox(bounds, HitboxBehavior::Normal)
            },
            move |bounds, hitbox, window, _cx| {
                painted_bounds.set(Some(bounds));
                let Some(g) = graph else { return };
                if moving {
                    window.request_animation_frame();
                }
                let mask = Bounds::new(
                    point(bounds.left(), bounds.top() - px(BLEED)),
                    size(bounds.size.width, bounds.size.height + px(2.0 * BLEED)),
                );
                // The tree's band: under the ruler, over the cards. Shut,
                // exactly the strip, as the flip draws it.
                let band = Bounds::new(
                    point(bounds.left(), bounds.top() + px(ruler)),
                    size(
                        bounds.size.width,
                        bounds.size.height - px(ruler) - px(below),
                    ),
                );
                let dots = window.with_content_mask(Some(ContentMask { bounds: mask }), |window| {
                    paint_strip(
                        band,
                        &g,
                        scroll,
                        grow,
                        copied,
                        dirty,
                        (tree, true),
                        time.as_ref().map(|(s, t)| (s, *t)),
                        &colors,
                        window,
                    )
                });
                let (older, newer) = strip_hidden(
                    band,
                    &g,
                    scroll,
                    dirty,
                    time.as_ref().map(|(s, t)| (s, *t)),
                    window,
                );
                fade(bounds, surface, (older, newer), window);
                if grey > 0.0 {
                    window.paint_quad(fill(bounds, surface.opacity(0.6 * grey)));
                }
                if let Some((_, t)) = time {
                    let top = f32::from(band.bottom()) + chrono::STEM;
                    window.with_content_mask(Some(ContentMask { bounds }), |window| {
                        chrono_stems(
                            bounds,
                            top,
                            &painted_groups,
                            &stem_fades,
                            &dots,
                            t,
                            &g,
                            &colors,
                            window,
                        );
                    });
                }
                if !tree {
                    return;
                }

                // Only dots that show can be hovered: not ones past the
                // strip's ends, nor ones the list clips away.
                let shown = window.content_mask().bounds.intersect(&mask);
                let dots: Vec<_> = dots
                    .into_iter()
                    .filter(|(at, _)| shown.contains(at))
                    .collect();
                let (e1, e2) = (entity.clone(), entity);
                let (path1, path2) = (paint_path.clone(), paint_path);
                *painted_dots.borrow_mut() = dots.clone();
                let dots = Arc::new(dots);
                let dots2 = dots.clone();
                // The nearest dot within reach.
                let nearest = |dots: &[(Point<Pixels>, Dot)], pos: Point<Pixels>| {
                    dots.iter()
                        .map(|&(at, dot)| {
                            let d = f32::from(at.x - pos.x).hypot(f32::from(at.y - pos.y));
                            (dot, at, d)
                        })
                        .filter(|&(_, _, d)| d <= HIT)
                        .min_by(|a, b| a.2.total_cmp(&b.2))
                        .map(|(dot, at, _)| (dot, at))
                };
                let hitbox2 = hitbox.clone();
                // A click on a dot copies its commit's id; with Ctrl, opens
                // it on GitHub.
                let click = {
                    let (entity, path, web) = (e2.clone(), path2.clone(), web.clone());
                    std::rc::Rc::new(move |row: usize, ctrl: bool, cx: &mut App| {
                        let Some(id) = entity.read(cx).commit_id(&path, row) else {
                            return;
                        };
                        match (&web, ctrl) {
                            (Some(web), true) => cx.open_url(&format!("{web}/commit/{id}")),
                            _ => {
                                cx.write_to_clipboard(ClipboardItem::new_string(id));
                                entity.update(cx, |t, cx| t.flash_copied(&path, row, cx));
                            }
                        }
                    })
                };
                let click2 = click.clone();
                let (e3, e4, path3, path4) = (e1.clone(), e2.clone(), path1.clone(), path1.clone());
                let left = f32::from(bounds.left());
                let dots3 = dots.clone();
                window.on_mouse_event(move |e: &MouseMoveEvent, phase, window, cx| {
                    if phase != DispatchPhase::Bubble {
                        return;
                    }
                    // A press on an open row drags its ruler.
                    let pressed = e.pressed_button == Some(MouseButton::Left);
                    let dragging = e3.update(cx, |t, cx| {
                        if t.chrono_press.as_ref().is_none_or(|p| p.path != path3) {
                            return false;
                        }
                        if !pressed {
                            t.chrono_press = None;
                            return false;
                        }
                        t.chrono_drag(f32::from(e.position.x) - left, cx);
                        t.chrono_dragging()
                    });
                    if dragging {
                        window.refresh();
                        return;
                    }
                    // Not while the panel slides away under the mouse.
                    let found = (hitbox.is_hovered(window) && !crate::panel::is_leaving(cx))
                        .then(|| nearest(&dots, e.position))
                        .flatten()
                        .map(|(dot, at)| {
                            let above = at.y > window.viewport_size().height / 2.0;
                            (dot, at, above, dirty)
                        });
                    // On the floating view's card, over the tree: the
                    // card holds.
                    if crate::float_tip::holds_event(e.position, window, cx) {
                        return;
                    }
                    let win = crate::win::hwnd(window);
                    e1.update(cx, |t, cx| {
                        t.hover_at(&path1, e.position, found, win, !is_open, cx)
                    });
                });
                window.on_mouse_event(move |e: &MouseDownEvent, phase, window, cx| {
                    if phase != DispatchPhase::Bubble
                        || e.button != MouseButton::Left
                        || !hitbox2.is_hovered(window)
                    {
                        return;
                    }
                    // A double click on a commit's dot opens the row down to
                    // that commit, alone at its finest level.
                    if e.click_count >= 2
                        && !float
                        && let Some((Dot::Commit(row), _)) = nearest(&dots2, e.position)
                    {
                        let (x, width) =
                            (f32::from(e.position.x) - left, f32::from(bounds.size.width));
                        e2.update(cx, |t, cx| t.dive_to(&path2, row, x, width, cx));
                        return;
                    }
                    // Elsewhere it opens the row into its chronology; open,
                    // only its title closes it.
                    if e.click_count >= 2 && (float || !is_open) {
                        let width = f32::from(bounds.size.width);
                        e2.update(cx, |t, cx| {
                            if float {
                                t.scroll_home(&path2, cx);
                            } else {
                                t.chrono_press = None;
                                t.toggle_chrono(&path2, width, cx);
                            }
                        });
                        return;
                    }
                    if is_open {
                        // A drag pans the ruler; let go where it went down,
                        // it is a click.
                        let x = f32::from(e.position.x) - left;
                        e2.update(cx, |t, _| t.chrono_press(&path2, x));
                        return;
                    }
                    let Some((Dot::Commit(row), _)) = nearest(&dots2, e.position) else {
                        return;
                    };
                    click(row, e.modifiers.control, cx);
                });
                window.on_mouse_event(move |e: &MouseUpEvent, phase, _, cx| {
                    if phase != DispatchPhase::Bubble || e.button != MouseButton::Left {
                        return;
                    }
                    let clicked = e4.update(cx, |t, _| {
                        if t.chrono_press.as_ref().is_none_or(|p| p.path != path4) {
                            return None;
                        }
                        t.chrono_release()
                    });
                    if clicked == Some(true)
                        && let Some((Dot::Commit(row), _)) = nearest(&dots3, e.position)
                    {
                        // A click on an open row's dot puts its commit on
                        // top of its stack; Ctrl+click opens it on GitHub.
                        if !e.modifiers.control
                            && let Some((lead, k)) = picks.get(&row)
                        {
                            e4.update(cx, |t, cx| t.pick(lead, *k, cx));
                            return;
                        }
                        click2(row, e.modifiers.control, cx);
                    }
                });
            },
        )
        .size_full();

        let entity = this.clone();
        let wheel_path = path.clone();
        // A plain wheel scrolls the panel's list, anywhere on the strip.
        // Shift+wheel, which Windows sends sideways, scrolls every strip
        // through time; a sideways swipe or tilt scrolls this one. Up or
        // left goes back in time.
        let wheel = std::rc::Rc::new(move |e: &ScrollWheelEvent, cx: &mut App| {
            let d = e.delta.pixel_delta(px(STEP * 3.0));
            let (x, y) = (f32::from(d.x), f32::from(d.y));
            let (dx, all) = if e.modifiers.shift {
                (if x != 0.0 { x } else { y }, true)
            } else if x.abs() > y.abs() {
                (x, false)
            } else if float {
                // The floating view's trees each go their own way, with
                // the plain wheel too.
                (y, false)
            } else {
                // The strips move under the mouse, and no mouse move
                // follows to say so: the hover and its card go.
                entity.update(cx, |t, cx| {
                    if t.hover.is_some() {
                        t.unhover();
                        cx.notify();
                    }
                });
                return;
            };
            // The list would read a sideways delta as a vertical one.
            cx.stop_propagation();
            entity.update(cx, |t, cx| t.scroll(&wheel_path, dx, all, cx));
        });
        let on_strip = wheel.clone();
        let zoom_entity = this.clone();
        let lead_path = path.clone();
        // On a row open into its chronology the wheel scrolls its commits
        // through time; with Ctrl it zooms the ruler about the commit
        // shown nearest the mouse, which stays put.
        let on_graph = move |e: &ScrollWheelEvent, cx: &mut App| {
            if !is_open {
                on_strip(e, cx);
                return;
            }
            let d = e.delta.pixel_delta(px(STEP * 3.0));
            let (x, y) = (f32::from(d.x), f32::from(d.y));
            cx.stop_propagation();
            let at = strip_bounds
                .get()
                .map(|b| f32::from(e.position.x - b.left()));
            zoom_entity.update(cx, |t, cx| {
                if e.modifiers.control
                    && y != 0.0
                    && let Some(at) = at
                {
                    let width = t.chrono_width;
                    // On a dot: its commit goes on top of its stack, and
                    // the zoom is about it exactly.
                    let on_dot = strip_dots
                        .borrow()
                        .iter()
                        .map(|&(p, d)| {
                            (
                                d,
                                f32::from(p.x - e.position.x).hypot(f32::from(p.y - e.position.y)),
                            )
                        })
                        .filter(|&(_, d)| d <= HIT)
                        .min_by(|a, b| a.1.total_cmp(&b.1))
                        .map(|(d, _)| d);
                    if let Some(Dot::Commit(row)) = on_dot
                        && let Some((lead, k)) = wheel_picks.get(&row)
                    {
                        let time = t
                            .slots
                            .get(&lead_path)
                            .and_then(|s| s.graph.as_deref())
                            .map(|g| chrono::moment(g, row));
                        t.pick(lead, *k, cx);
                        if let Some(time) = time {
                            t.zoom_on(y / (STEP * 3.0), time, cx);
                        }
                        return;
                    }
                    // The stack whose card is nearest the mouse.
                    let near = leads
                        .iter()
                        .min_by(|a, b| (a.0 - at).abs().total_cmp(&(b.0 - at).abs()));
                    match near {
                        Some(&(home, time)) => t.zoom_about(y / (STEP * 3.0), (time, home), cx),
                        None => t.zoom(Axis::Panel, y / (STEP * 3.0), at, width, cx),
                    }
                    return;
                }
                t.pan_by(Axis::Panel, if x.abs() > y.abs() { x } else { y }, cx);
            });
        };
        let graph_slot = div()
            .id(("strip-graph", index))
            .relative()
            .size_full()
            .on_scroll_wheel(move |e: &ScrollWheelEvent, _, cx| on_graph(e, cx))
            .child(painter)
            .when(!cards.is_empty(), |d| {
                // Cut to the row as it grows.
                d.child(div().absolute().inset_0().overflow_hidden().children(cards))
            })
            .children(maxed)
            .into_any_element();

        let this_for_label = this.clone();
        let open_path = path.clone();
        let status_text = match &error {
            Some(_) if status.error.is_none() => "history unreadable".to_string(),
            _ => status.label(),
        };
        // Its icon and words are the scene's parts, drawn over this: here
        // only where the mouse finds them, and what it says when it rests.
        let mut lines = vec![(status.name.clone(), p.text)];
        if float {
            lines.push((checkout.clone(), p.muted));
        }
        lines.push((status_text.clone(), status_color));
        lines.extend(crate::view::status_details(status, p));
        // In the floating view the view itself handles an icon's clicks
        // (it is dragged by it too) and the wheel over it, which scrolls
        // its rows.
        let label = div()
            .id(("label", index))
            .size_full()
            .cursor_pointer()
            .hover(|s| s.bg(p.hover))
            .when(!float, |d| {
                let status = status.clone();
                d.on_scroll_wheel(move |e: &ScrollWheelEvent, _, cx| wheel(e, cx))
                    .on_mouse_down(gpui::MouseButton::Right, move |_, window, cx| {
                        cx.stop_propagation();
                        crate::repo_menu::show(&status, window, cx);
                    })
                    // A double click opens or closes its chronology; the
                    // big window opens from the panel's own button only.
                    .on_mouse_down(gpui::MouseButton::Left, {
                        let path = open_path.clone();
                        move |e, _, cx| {
                            if e.click_count < 2 {
                                return;
                            }
                            this_for_label.update(cx, |t, cx| {
                                let width = t.chrono_width;
                                t.chrono_press = None;
                                t.toggle_chrono(&path, width, cx);
                            });
                        }
                    })
            })
            .when(!float, |d| d.tooltip(crate::view::tip(lines, p)))
            .into_any_element();
        Strip {
            graph: graph_slot,
            label,
            checkout,
            status: status_text,
            ruler,
            below,
        }
    }

    /// The panel's time ruler, over the trees under its top bar, while any
    /// row is open into its chronology: how tall it is now, logical px,
    /// and the element that draws it. The wheel on it zooms the time
    /// under the mouse in or out.
    pub fn ruler_bar(
        this: &Entity<Timelines>,
        p: &Palette,
        dark: bool,
        cx: &App,
    ) -> (f32, Option<AnyElement>) {
        let t = this.read(cx);
        let now = Instant::now();
        let open = t
            .chrono
            .values()
            .map(|c| c.shown(now).0)
            .fold(0.0f32, f32::max);
        if open <= 0.0 {
            return (0.0, None);
        }
        let (scale, moving) = t.scale(now);
        // As tall as its lanes, side by side.
        let height = open * chrono::ruler_height(&scale);
        // The pivot of the last zoom from a tree, fading.
        let pivot = t.ruler_pivot.and_then(|(time, at)| {
            let k = progress(at, now, chrono::PIVOT);
            (k < 1.0).then_some((time, 1.0 - k))
        });
        let moving = moving || pivot.is_some();
        // When the open rows' commits were made, for the band along its
        // foot.
        let mut times: Vec<i64> = t
            .chrono
            .keys()
            .filter(|p| t.chrono_open(p))
            .filter_map(|p| t.slots.get(p)?.graph.as_deref())
            .flat_map(|g| g.commits.iter().map(|c| c.time))
            .collect();
        times.sort_unstable();
        let marks = RulerMarks {
            side: t.layout(Axis::Panel).is_some(),
            hot: t.ruler_hot,
            scale,
            strip: t.chrono_width,
            times,
            pivot,
            lit: t.ruler_lit,
            t: open,
            height,
            cell_in: if t.layout(Axis::Panel).is_some() {
                chrono::LANE_BUTTON + 6.0
            } else {
                0.0
            },
        };
        // Beside the trees, under what is in view: side by side, a button
        // by each lane that opens every slot on it, or folds them all;
        // beside those, to either end of the timeline. Each lit under the
        // mouse.
        let chips_left = t.chrono_width + 10.0;
        let lanes = t.lane_buttons(now);
        let lane_buttons = lanes.iter().map(|&(d, level, all_open)| {
            let [(b, _)] = segmented(
                &format!("chrono-lane-{}", level.name()),
                [(chrono::lane_name(level), all_open)],
                p,
            );
            let fold = this.clone();
            b.absolute()
                .left_0()
                .w(px(chrono::LANE_BUTTON))
                .top(px((chrono::LANE_TOP + d as f32 * chrono::LANE
                    - chrono::BUTTON / 2.0)
                    * open))
                .on_click(move |_, _, cx| {
                    fold.update(cx, |t, cx| t.toggle_lane(Axis::Panel, level, cx));
                })
        });
        let ends_left = if lanes.is_empty() {
            0.0
        } else {
            chrono::LANE_BUTTON + 6.0
        };
        let ends =
            segmented("chrono-end", [("⇤ oldest", false), ("newest ⇥", false)], p).map(|(b, i)| {
                let seek = this.clone();
                b.on_click(move |_, _, cx| {
                    seek.update(cx, |t, cx| t.seek_end(Axis::Panel, i == 0, cx));
                })
            });
        let chips = div()
            .absolute()
            .left(px(chips_left))
            .top_0()
            .right_0()
            .bottom_0()
            .text_size(px(10.0))
            .opacity(open)
            .children(lane_buttons)
            .child(
                div()
                    .absolute()
                    .left(px(ends_left))
                    .top(px(chrono::CELL_TOP * open))
                    .flex()
                    .children(ends),
            );
        let colors = Colors::new(dark, p);
        let (hover, wheel, placed, click) =
            (this.clone(), this.clone(), this.clone(), this.clone());
        let painter = canvas(
            move |bounds, window, cx| {
                // Where its time runs, for the wheel to zoom about the
                // mouse: over the trees, which start at its left.
                placed.update(cx, |t, _| {
                    let strip = if t.chrono_width > 0.0 {
                        t.chrono_width
                    } else {
                        f32::from(bounds.size.width)
                    };
                    t.ruler_at = (f32::from(bounds.left()), strip);
                    t.ruler_top = f32::from(bounds.top());
                });
                window.insert_hitbox(bounds, HitboxBehavior::Normal)
            },
            move |bounds, hitbox, window, cx| {
                if moving {
                    window.request_animation_frame();
                }
                chrono_ruler(bounds, &marks, &colors, window, cx);
                window.on_mouse_event(move |_: &MouseMoveEvent, phase, window, cx| {
                    if phase != DispatchPhase::Bubble {
                        return;
                    }
                    let on = hitbox.is_hovered(window);
                    let at = window.mouse_position();
                    let (x, y) = (f32::from(at.x), f32::from(at.y));
                    hover.update(cx, |t, cx| {
                        if t.ruler_lit != on {
                            t.ruler_lit = on;
                            cx.notify();
                        }
                        // The dot under the mouse lights, inviting a press.
                        let hot = on
                            .then(|| t.panel_ruler_hit(x - t.ruler_at.0, y - t.ruler_top))
                            .flatten()
                            .map(|(r, _)| (r.level, r.start as i64));
                        if t.ruler_hot != hot {
                            t.ruler_hot = hot;
                            cx.notify();
                        }
                    });
                });
            },
        )
        .size_full();
        let bar = div()
            .id("chrono-ruler")
            .size_full()
            .on_scroll_wheel(move |e: &ScrollWheelEvent, _, cx| {
                let d = e.delta.pixel_delta(px(STEP * 3.0));
                let (x, y) = (f32::from(d.x), f32::from(d.y));
                cx.stop_propagation();
                wheel.update(cx, |t, cx| {
                    if x.abs() > y.abs() || e.modifiers.shift {
                        t.pan_by(Axis::Panel, if x != 0.0 { x } else { y }, cx);
                    } else {
                        t.zoom_at(y / (STEP * 3.0), e.position.x, cx);
                    }
                });
            })
            // Side by side, a double click on a slot's dot opens it into
            // the slots under it, a lane lower; one on an open slot's pill
            // closes it.
            .on_mouse_down(gpui::MouseButton::Left, move |e, _, cx| {
                // A pill is a button: a press folds it back into its dot.
                // A press on a dot opens it.
                click.update(cx, |t, cx| {
                    let x = f32::from(e.position.x) - t.ruler_at.0;
                    let y = f32::from(e.position.y) - t.ruler_top;
                    match t.panel_ruler_hit(x, y) {
                        Some((r, true)) if e.click_count == 1 => {
                            cx.stop_propagation();
                            t.toggle_stack(Axis::Panel, r.level, r.start, cx);
                        }
                        Some((r, false)) if e.click_count == 1 => {
                            cx.stop_propagation();
                            if r.opens() {
                                t.toggle_stack(Axis::Panel, r.level, r.start, cx);
                            } else {
                                t.fold_parent(Axis::Panel, r, cx);
                            }
                        }
                        _ => {}
                    }
                });
            })
            .child(painter)
            .when(chips_left > 0.0 && open > 0.5, |d| d.child(chips))
            .into_any_element();
        (height, Some(bar))
    }

    /// The card for the dot under the mouse, drawn above everything once
    /// the mouse has settled, beside the dot rather than over it.
    pub fn hover_card(
        &self,
        p: &Palette,
        dark: bool,
        window: Option<isize>,
        cx: &App,
    ) -> Option<AnyElement> {
        let (card, h) = self.card_for(p, dark, window, cx)?;
        let gap = px(DOT_HOVER + CARD_GAP);
        let x = h.at.x - px(12.);
        let (corner, y) = if h.above {
            (Corner::BottomLeft, h.at.y - gap)
        } else {
            (Corner::TopLeft, h.at.y + gap)
        };
        Some(
            deferred(
                anchored()
                    .anchor(corner)
                    .position(point(x, y))
                    .snap_to_window_with_margin(px(8.))
                    .child(card),
            )
            .with_priority(1)
            .into_any_element(),
        )
    }

    /// How far from its dot a card sits, logical px: beside the dot's
    /// hover ring, and that far to the left of it.
    pub const CARD_OFFSET: (f32, f32) = (12.0, DOT_HOVER + CARD_GAP);

    /// Where in `window` the dot is whose card shows, once the mouse has
    /// settled on it.
    pub fn card_at(&self, window: Option<isize>) -> Option<Point<Pixels>> {
        self.hover
            .as_ref()
            .filter(|h| self.card && h.window == window)
            .map(|h| h.at)
    }

    /// The card for the dot under the mouse in `window`, unplaced, and
    /// that hover, once the mouse has settled on it.
    pub fn card_for(
        &self,
        p: &Palette,
        dark: bool,
        window: Option<isize>,
        cx: &App,
    ) -> Option<(AnyElement, Hover)> {
        let h = self
            .hover
            .as_ref()
            .filter(|h| self.card && h.window == window)?;
        // Gone with the dot when the tree turned clean or dirty under it.
        let state = self.state.read(cx);
        let dirty = state
            .statuses
            .iter()
            .chain(&state.remote_statuses)
            .find(|s| s.path == h.repo)?
            .dirty;
        if dirty != h.dirty {
            return None;
        }
        let g = self.slots.get(&h.repo)?.graph.as_ref()?;
        let colors = Colors::new(dark, p);
        let card = match h.dot {
            Dot::Commit(row) => self.commit_card(g, row, &h.repo, &colors, p, false)?,
            Dot::Wip => wip_card(g, &colors, p),
        };
        let card = div()
            .flex()
            .flex_col()
            .gap_1()
            .max_w(px(420.))
            .px_3()
            .py_2()
            .rounded_md()
            .border_1()
            .border_color(p.border)
            .bg(p.bg)
            .shadow_md()
            .text_xs()
            .text_color(p.text)
            // The strips under it don't see the mouse, so a click here
            // copies nothing.
            .occlude()
            .relative()
            .children(card)
            // Where it lands on the screen: the mouse may stay on it.
            .child(
                canvas(
                    |b, window, cx| {
                        // From the window's inside on the screen: GPUI's
                        // own window bounds are off by the work area's
                        // corner.
                        let s = window.scale_factor();
                        let Some(c) = crate::win::hwnd(window).and_then(crate::win::client_rect)
                        else {
                            return;
                        };
                        let e = |v: Pixels| (f32::from(v) * s).round() as i32;
                        cx.set_global(CardRect(Some((
                            c.left + e(b.left()),
                            c.top + e(b.top()),
                            c.left + e(b.right()),
                            c.top + e(b.bottom()),
                        ))));
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            )
            .with_animation(
                ("card", self.card_shown),
                Animation::new(CARD_FADE).with_easing(gpui::ease_out_quint()),
                |card, k| card.opacity(k),
            );
        Some((card.into_any_element(), h.clone()))
    }

    /// A commit card's lines. `cell`, for an open row's cell, which shows
    /// the id on its first line: the subject alone, and the whole body.
    fn commit_card(
        &self,
        g: &RepoGraph,
        row: usize,
        repo: &Path,
        colors: &Colors,
        p: &Palette,
        cell: bool,
    ) -> Option<Vec<AnyElement>> {
        self.card_lines(g, row, repo, colors, p, cell, None)
    }

    /// A commit card's lines cut to a card of fixed size: each one line,
    /// cut off with "…", and at most `body` lines of its message's body.
    fn short_card(
        &self,
        g: &RepoGraph,
        row: usize,
        repo: &Path,
        colors: &Colors,
        p: &Palette,
        body: usize,
    ) -> Vec<AnyElement> {
        self.card_lines(g, row, repo, colors, p, true, Some(body))
            .unwrap_or_default()
    }

    #[allow(clippy::too_many_arguments)]
    fn card_lines(
        &self,
        g: &RepoGraph,
        row: usize,
        repo: &Path,
        colors: &Colors,
        p: &Palette,
        cell: bool,
        short: Option<usize>,
    ) -> Option<Vec<AnyElement>> {
        let c = g.commits.get(row)?;
        let node = g.layout.nodes.get(row)?;
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs() as i64);
        let refs: Vec<String> = g
            .ctx
            .refs
            .at(&c.id)
            .iter()
            .map(|r| match r {
                Ref::Tag(t) => format!("tag {t}"),
                r => r.name().to_string(),
            })
            .chain(g.stashes_at(row).map(|s| s.name.clone()))
            .collect();
        let stat = self.stats.get(&c.id).map_or_else(
            || "…".to_string(),
            |s| {
                format!(
                    "+{} −{} in {} file{}",
                    s.added,
                    s.removed,
                    s.files,
                    if s.files == 1 { "" } else { "s" }
                )
            },
        );
        let head = g.ctx.refs.is_head(&c.id);
        let what = match node.class {
            Class::Unpushed => "not pushed",
            Class::Unpulled => "not pulled",
            Class::Trunk => "on the default branch",
            Class::Merged => "merged",
            Class::Branch => g
                .prs
                .of_node(node, &g.layout.branches)
                .map_or("", PrState::label),
        };
        let copied = self
            .copied
            .as_ref()
            .is_some_and(|(p, r)| p == repo && *r == row);
        // The whole message once read, else the subject until it is.
        let message = self
            .messages
            .get(&c.id)
            .map(|m| m.to_string())
            .or_else(|| (!c.message.is_empty()).then(|| c.message.clone()))
            .unwrap_or_else(|| c.subject.clone());
        let (subject, body) = message_parts(&message, !cell);
        if let Some(n) = short {
            let one = |d: gpui::Div| d.whitespace_nowrap().overflow_hidden().text_ellipsis();
            let mut out = vec![
                one(div().font_weight(gpui::FontWeight::SEMIBOLD))
                    .child(subject)
                    .into_any_element(),
            ];
            let words: Vec<&String> = body.iter().filter(|l| !l.is_empty()).collect();
            for (k, l) in words.iter().take(n).enumerate() {
                let line = if k + 1 == n && words.len() > n {
                    format!("{l} …")
                } else {
                    l.to_string()
                };
                out.push(one(div()).child(line).into_any_element());
            }
            out.push(
                one(div().text_color(p.muted))
                    .child(format!("{} · {} ago", c.author, history::ago(now, c.time)))
                    .into_any_element(),
            );
            out.push(
                one(div().text_color(p.muted))
                    .child(stat)
                    .into_any_element(),
            );
            let mut parts = Vec::new();
            if head {
                parts.push("HEAD".to_string());
            }
            parts.extend(refs);
            if !what.is_empty() {
                parts.push(what.to_string());
            }
            if !parts.is_empty() {
                out.push(
                    one(div().text_color(p.muted))
                        .child(parts.join(" · "))
                        .into_any_element(),
                );
            }
            return Some(out);
        }
        // The id, then the subject wrapping under itself: a column's width
        // is known when its text is laid out, a flexible row's isn't, which
        // let a wrapped subject run over the line under it.
        let id_width = c.short().chars().count() as f32 * CARD_MONO_ADVANCE + 8.0;
        let mut lines = vec![if cell {
            div()
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .child(subject)
                .into_any_element()
        } else {
            div()
                .relative()
                .pl(px(id_width))
                .child(
                    div()
                        .absolute()
                        .left_0()
                        .top_0()
                        .font_family("Consolas")
                        .text_color(colors.node(g, row))
                        .child(c.short().to_string()),
                )
                .child(div().font_weight(gpui::FontWeight::SEMIBOLD).child(subject))
                .into_any_element()
        }];
        // An open cell keeps its height: its dot's ring says it.
        if copied && !cell {
            lines.push(div().text_color(p.muted).child("Copied").into_any_element());
        }
        if !body.is_empty() {
            lines.push(
                div()
                    .flex()
                    .flex_col()
                    .pb_1()
                    .children(body.into_iter().map(|line| {
                        // A blank line between paragraphs keeps its height.
                        div().min_h(px(6.)).child(line).into_any_element()
                    }))
                    .into_any_element(),
            );
        }
        lines.extend([
            div()
                .text_color(p.muted)
                .child(format!(
                    "{} · {} ago · {} UTC",
                    c.author,
                    history::ago(now, c.time),
                    history::utc(c.time)
                ))
                .into_any_element(),
            div().text_color(p.muted).child(stat).into_any_element(),
        ]);
        if head || !what.is_empty() || !refs.is_empty() {
            let mut parts = Vec::new();
            if head {
                parts.push("HEAD".to_string());
            }
            parts.extend(refs);
            if !what.is_empty() {
                parts.push(what.to_string());
            }
            lines.push(
                div()
                    .text_color(p.muted)
                    .child(parts.join(" · "))
                    .into_any_element(),
            );
        }
        for b in g.bands_at(row) {
            let what = match &b.branch {
                Some(branch) => format!("Checked out in worktree {} on {branch}", b.name),
                None => format!("Checked out in worktree {}, detached", b.name),
            };
            lines.push(
                div()
                    .text_color(colors.node(g, row))
                    .child(what)
                    .into_any_element(),
            );
            lines.push(
                div()
                    .text_color(p.muted)
                    .truncate()
                    .child(b.path.display().to_string())
                    .into_any_element(),
            );
        }
        Some(lines)
    }
}

/// Lines of a message body a card shows at most; longer ones end in "…".
const BODY_LINES: usize = 24;
/// How far a card's Consolas glyph advances, logical px at its text size
/// (0.55 em of 12 px).
const CARD_MONO_ADVANCE: f32 = 6.6;
/// Characters of one body line a card shows at most.
const BODY_LINE_CHARS: usize = 400;

/// A message's subject, its first paragraph joined into one line as git
/// does, and its body's lines after the blank line; `capped`, at most
/// `BODY_LINES` of them.
fn message_parts(message: &str, capped: bool) -> (String, Vec<String>) {
    let message = message.trim();
    let (subject, body) = message.split_once("\n\n").unwrap_or((message, ""));
    let subject = subject.lines().map(str::trim).collect::<Vec<_>>().join(" ");
    let mut lines: Vec<String> = body
        .trim_matches('\n')
        .lines()
        .map(|l| {
            let l = l.trim_end();
            match l.char_indices().nth(BODY_LINE_CHARS) {
                Some((cut, _)) => format!("{}…", &l[..cut]),
                None => l.to_string(),
            }
        })
        .collect();
    // Runs of blank lines show as one.
    lines.dedup_by(|a, b| a.is_empty() && b.is_empty());
    if capped && lines.len() > BODY_LINES {
        lines.truncate(BODY_LINES);
        lines.push("…".to_string());
    }
    (subject, lines)
}

/// The work-in-progress card's lines. The repo's status says only that the
/// tree is dirty, not how many files, so the card can't count them.
fn wip_card(g: &RepoGraph, colors: &Colors, p: &Palette) -> Vec<AnyElement> {
    let on = match &g.info.checkout {
        crate::repo_info::Checkout::Branch(b) | crate::repo_info::Checkout::Unborn(b) => {
            format!("on {b}")
        }
        crate::repo_info::Checkout::Detached(h) => format!("on @{h}"),
    };
    vec![
        div()
            .text_color(colors.unpushed)
            .child("Uncommitted changes")
            .into_any_element(),
        div().text_color(p.muted).child(on).into_any_element(),
    ]
}

/// The strip's colours: GitHub's Primer palette.
#[derive(Clone)]
struct Colors {
    merged: Hsla,
    unpushed: Hsla,
    unpulled: Hsla,
    trunk: Hsla,
    head: Hsla,
    stash: Hsla,
    added: Hsla,
    removed: Hsla,
    /// Branches with an open or a draft PR; closed PRs use `removed`,
    /// merged ones `merged`.
    pr_open: Hsla,
    pr_draft: Hsla,
    hues: [Hsla; 6],
    /// What the graph is drawn on.
    bg: Hsla,
    /// The chronology's time ruler.
    ruler: Hsla,
}

impl Colors {
    fn new(dark: bool, p: &Palette) -> Self {
        let c = |v: u32| -> Hsla { rgb(v).into() };
        if dark {
            Self {
                merged: c(0xa371f7),
                unpushed: c(0xd29922),
                unpulled: c(0x58a6ff),
                trunk: c(0x8b949e),
                head: c(0xe6edf3),
                stash: p.muted,
                added: c(0x3fb950),
                removed: c(0xf85149),
                pr_open: c(0x3fb950),
                // Darker than the trunk's grey, so the two stay apart.
                pr_draft: c(0x6e7681),
                // blue, orange, pink, lemon, teal, coral
                hues: [
                    c(0x4493f8),
                    c(0xf0883e),
                    c(0xf778ba),
                    c(0xe3b341),
                    c(0x39c5cf),
                    c(0xff7b72),
                ],
                bg: p.surface,
                ruler: p.muted,
            }
        } else {
            Self {
                merged: c(0x8250df),
                unpushed: c(0x9a6700),
                unpulled: c(0x0969da),
                trunk: c(0x656d76),
                head: c(0x1f2328),
                stash: p.muted,
                added: c(0x1a7f37),
                removed: c(0xcf222e),
                pr_open: c(0x1a7f37),
                // Lighter than the trunk's grey, so the two stay apart.
                pr_draft: c(0xafb8c1),
                hues: [
                    c(0x0969da),
                    c(0xbc4c00),
                    c(0xbf3989),
                    c(0x9a6700),
                    c(0x1b7c83),
                    c(0xc4432b),
                ],
                bg: p.surface,
                ruler: p.muted,
            }
        }
    }

    /// The band under a worktree's line: its tip's colour, faint.
    /// `folded` when the lane is past the ones shown, so dimmed.
    fn band(&self, g: &RepoGraph, b: &crate::repo_graph::Band, folded: bool) -> Hsla {
        let alpha = if folded { 0.12 } else { 0.24 };
        ink::over(self.node(g, b.top).opacity(alpha), self.bg)
    }

    fn node(&self, g: &RepoGraph, row: usize) -> Hsla {
        let node = &g.layout.nodes[row];
        if let Some(pr) = g.prs.of_node(node, &g.layout.branches) {
            return match pr {
                PrState::Open => self.pr_open,
                PrState::Draft => self.pr_draft,
                PrState::Merged => self.merged,
                PrState::Closed => self.removed,
            };
        }
        match node.class {
            Class::Unpushed => self.unpushed,
            Class::Unpulled => self.unpulled,
            Class::Trunk => self.trunk,
            Class::Merged => self.merged,
            Class::Branch => {
                let i = match node.branch {
                    Some(b) => graph::hue(&g.layout.branches[b], self.hues.len()),
                    None => node.lane % self.hues.len(),
                };
                self.hues[i]
            }
        }
    }
}

/// Px from the strip's centre line to a lane: HEAD's lane on the line,
/// the rest alternating above and below it, the overflow on the edge.
fn lane_offset(lane: usize) -> f32 {
    let lane = lane.min(LANES - 1);
    let step = lane.div_ceil(2) as f32 * LANE;
    if lane % 2 == 1 { -step } else { step }
}

/// The work-in-progress dot's centre, and the ends of the dashed noodle
/// that joins it to HEAD (at HEAD, at the dot) when there is a HEAD commit.
pub(crate) type Wip = ((f32, f32), Option<[(f32, f32); 2]>);

/// Where a strip in `bounds` puts its tree: every row and lane on the
/// device pixel grid, so runs are crisp and bends meet them exactly.
#[derive(Clone, Copy)]
pub(crate) struct StripGeo {
    s: f32,
    /// The newest row's x; at home HEAD sits PAD in, one step further when
    /// the work-in-progress dot leads it.
    top_x: f32,
    cy: f32,
    /// The work-in-progress dot takes a column of its own right of HEAD:
    /// rows newer than HEAD move a step further right to make room.
    gap: f32,
    left: f32,
    right: f32,
}

impl StripGeo {
    pub(crate) fn new(
        bounds: Bounds<Pixels>,
        g: &RepoGraph,
        scroll: f32,
        dirty: bool,
        s: f32,
    ) -> Self {
        let rows = g.layout.nodes.len();
        let (left, right) = (f32::from(bounds.left()), f32::from(bounds.right()));
        let head = g.head_row.filter(|&row| row < rows);
        let gap = head
            .filter(|&row| dirty && row > 0)
            .map_or(0.0, |row| row as f32);
        Self {
            s,
            top_x: right - PAD - if dirty { STEP } else { 0.0 } + scroll,
            cy: f32::from(bounds.center().y),
            gap,
            left,
            right,
        }
    }

    pub(crate) fn x(&self, row: f32) -> f32 {
        let x = self.top_x - row * STEP + if row < self.gap - 0.5 { STEP } else { 0.0 };
        ink::pos(self.s, x, STROKE)
    }

    pub(crate) fn y(&self, lane: f32) -> f32 {
        ink::pos(self.s, self.cy + lane_offset(lane.round() as usize), STROKE)
    }

    /// The rows whose dots are in view, one step of slack each side.
    pub(crate) fn rows(&self, rows: usize) -> (usize, usize) {
        let lo = (((self.top_x - self.right) / STEP).floor() - 1.0).max(0.0) as usize;
        let hi = ((((self.top_x - self.left) / STEP).ceil() + 1.0).max(0.0) as usize).min(rows);
        (lo, hi)
    }

    /// The work-in-progress dot: its centre, and the ends of the dashed
    /// noodle that joins it to HEAD (at HEAD, at the dot), when there is
    /// a HEAD commit. `r` is the dot's radius.
    pub(crate) fn wip(&self, g: &RepoGraph, r: f32) -> Wip {
        let rows = g.layout.nodes.len();
        let head = g.head_row.filter(|&row| row < rows);
        // Right of HEAD, on a lane no noodle crosses that column in; with no
        // HEAD commit (unborn, or not loaded yet) right of the newest row.
        let (hx, hy, lane) = match head {
            Some(row) => (
                self.x(row as f32),
                self.y(g.layout.nodes[row].lane as f32),
                g.layout.free_lane_above(row),
            ),
            None => (self.x(0.0), self.cy, 0),
        };
        let center = (ink::pos(self.s, hx + STEP, STROKE), self.y(lane as f32));
        let noodle = head.map(|_| [(hx + DOT, hy), (hx + STEP - r, center.1)]);
        (center, noodle)
    }
}

/// Paints the visible part of a strip; returns where each painted dot is
/// and what it is, for hit-testing. Without `tree`, only its tag and
/// stash marks (when `marks`): what the flip fades with the panel while it
/// draws the tree itself.
#[allow(clippy::too_many_arguments)]
fn paint_strip(
    bounds: Bounds<Pixels>,
    g: &RepoGraph,
    scroll: f32,
    grow: Grow,
    copied: Option<usize>,
    dirty: bool,
    (tree, marks): (bool, bool),
    time: Option<(&chrono::Scale, f32)>,
    colors: &Colors,
    window: &mut Window,
) -> Vec<(Point<Pixels>, Dot)> {
    let rows = g.layout.nodes.len();
    let left = f32::from(bounds.left());
    let right = f32::from(bounds.right());
    let s = window.scale_factor();
    let geo = StripGeo::new(bounds, g, scroll, dirty, s);
    // Where each commit goes laid out by the ruler.
    let xs = time.map(|(sc, _)| sc.row_xs(right, g));
    let time = xs.as_deref().zip(time.map(|(_, t)| t));
    let x = |row: f32| row_x(&geo, time, row);
    let y = |lane: f32| geo.y(lane);
    let at = |pos: graph::Pos| point(px(x(pos.row)), px(y(pos.lane)));
    let folded = |lane: f32| lane.round() as usize >= LANES;

    // Rows whose dots are in view, one step of slack each side.
    let (lo, hi) = match time {
        None => geo.rows(rows),
        // Laid out in time, rows needn't keep to their order: every row
        // whose dot is in view, or whose noodle may cross it.
        Some(_) => {
            let shown: Vec<usize> = (0..rows)
                .filter(|&r| {
                    let x = x(r as f32);
                    x >= left - STEP && x <= right + STEP
                })
                .collect();
            match (shown.first(), shown.last()) {
                (Some(&lo), Some(&hi)) => (lo.saturating_sub(1), (hi + 2).min(rows)),
                _ => {
                    // None in view: the rows either side of the view, so
                    // a noodle across it still shows.
                    let older = (0..rows).find(|&r| x(r as f32) < left).unwrap_or(rows);
                    (older.saturating_sub(1), older.min(rows))
                }
            }
        }
    };
    if lo >= hi && rows > 0 && lo >= rows {
        return Vec::new();
    }

    // Under everything, a soft band along each other worktree's line.
    for b in g
        .bands
        .iter()
        .filter(|b| tree && b.top < hi && b.bottom + 1 >= lo)
    {
        let color = colors.band(g, b, b.lane >= LANES);
        let yb = y(b.lane as f32);
        let r = BAND / 2.0;
        let x0 = x(b.top as f32);
        let x1 = if b.open { left - r } else { x(b.bottom as f32) };
        let x1 = x1.max(left - r);
        ink::line(window, (x1, yb), (x0, yb), BAND, color, None);
        ink::circle(window, (x0, yb), r, Some(color), None);
        if !b.open {
            ink::circle(window, (x1, yb), r, Some(color), None);
        }
    }

    let mut dots = Vec::with_capacity(hi.saturating_sub(lo) + 1);
    for e in g.layout.visible_edges(lo, hi).filter(|_| tree) {
        let base = if e.first {
            colors.node(g, e.child.0)
        } else {
            match e.parent {
                Some((row, _)) => colors.node(g, row),
                None => colors.node(g, e.child.0),
            }
        };
        for seg in e.segments(rows) {
            let (a, b) = match seg {
                Seg::Straight(a, b) | Seg::Curve(a, b) => (a, b),
            };
            let alpha = if folded(a.lane) || folded(b.lane) {
                0.35
            } else {
                0.8
            };
            let color = ink::over(base.opacity(alpha), colors.bg);
            let (pa, pb) = (at(a), at(b));
            let (pa, pb) = (
                (f32::from(pa.x), f32::from(pa.y)),
                (f32::from(pb.x), f32::from(pb.y)),
            );
            match seg {
                Seg::Straight(..) => ink::line(window, pa, pb, STROKE, color, None),
                Seg::Curve(..) => {
                    let c = graph::noodle(pa, pb, (-1.0, 0.0));
                    ink::cubic(window, c, STROKE, color, None);
                }
            }
        }
    }

    if dirty {
        let r = grow.radius(Dot::Wip, DOT + 0.5, DOT_HOVER);
        let (c, noodle) = wip_at(&geo, g, time, r);
        dots.push((point(px(c.0), px(c.1)), Dot::Wip));
        if let Some([from, to]) = noodle.filter(|_| tree) {
            // Joined to HEAD by a short dashed noodle.
            let [a, c1, c2, b] = graph::noodle(to, from, (-1.0, 0.0));
            ink::cubic(
                window,
                [b, c2, c1, a],
                1.0,
                ink::over(colors.unpushed.opacity(0.8), colors.bg),
                Some(ink::Dash { on: 2.0, off: 2.0 }),
            );
        }
        if tree {
            ink::circle(
                window,
                c,
                r,
                Some(colors.bg),
                Some((1.0, colors.unpushed, true)),
            );
        }
    }

    for row in lo..hi {
        let node = &g.layout.nodes[row];
        if time.is_some() {
            let cx = x(row as f32);
            if cx < left - STEP || cx > right + STEP {
                continue;
            }
        }
        let center = point(px(x(row as f32)), px(y(node.lane as f32)));
        dots.push((center, Dot::Commit(row)));
        let color = colors.node(g, row);
        let color = if node.lane >= LANES {
            color.opacity(0.5)
        } else {
            color
        };
        let id = &g.commits[row].id;
        let head = g.ctx.refs.is_head(id);
        let r = grow.radius(Dot::Commit(row), DOT, DOT_HOVER);
        let c = (f32::from(center.x), f32::from(center.y));
        if copied == Some(row) && tree {
            // Its id just went to the clipboard.
            let ring = r + 3.0;
            ink::circle(window, c, ring, None, Some((1.0, colors.head, false)));
        }
        if !tree {
        } else if head {
            ink::circle(window, c, r + 3.0, Some(colors.head.opacity(0.22)), None);
            ink::circle(window, c, r, Some(colors.head), None);
        } else if node.class == Class::Unpulled || node.merge {
            // Merges and not-yet-pulled commits are rings; a merge's is smaller.
            // Filled with the background, so the noodles under it don't
            // show through the ring.
            let r = if node.merge { r - 0.5 } else { r };
            ink::circle(window, c, r, Some(colors.bg), Some((1.5, color, false)));
        } else {
            ink::circle(window, c, r, Some(color), None);
        }
        if !marks {
            continue;
        }
        if g.ctx.refs.at(id).iter().any(|r| matches!(r, Ref::Tag(_))) {
            diamond(point(center.x, center.y - px(r + 4.0)), 2.5, color, window);
        }
        if g.stashes_at(row).next().is_some() {
            stash(
                center,
                r,
                ink::over(colors.stash.opacity(0.8), colors.bg),
                colors.stash,
                window,
            );
        }
    }
    dots
}

/// How far back a strip `width` px wide scrolls: until its oldest
/// commit is at its left end, once its whole history is read; until then
/// on, for more to load.
fn scroll_max(g: &RepoGraph, width: f32) -> f32 {
    let full = ((g.commits.len() as f32 - 1.0) * STEP).max(0.0);
    if g.end {
        (full - (width - 2.0 * PAD).max(0.0)).max(0.0)
    } else {
        full
    }
}

/// Where row `row`'s dot goes along a strip whose right end is at
/// `right`: its even step, or `t` of the way from there to its commit's
/// time on the ruler `time` gives. Rows past the loaded ones (an open
/// noodle's end) lie past the oldest, a step apart.
fn row_x(geo: &StripGeo, time: Option<(&[f32], f32)>, row: f32) -> f32 {
    let even = geo.x(row);
    let Some((xs, t)) = time.filter(|(_, t)| *t > 0.0) else {
        return even;
    };
    let n = xs.len();
    let r = row.max(0.0) as usize;
    let at = if r < n {
        xs[r]
    } else if let Some(last) = xs.last() {
        last - STEP * (r + 1 - n) as f32
    } else {
        even
    };
    ink::pos(geo.s, even + (at - even) * t, STROKE)
}

/// The work-in-progress dot and its noodle, as `StripGeo::wip` places
/// them, moved with HEAD when the strip is laid out in time.
fn wip_at(geo: &StripGeo, g: &RepoGraph, time: Option<(&[f32], f32)>, r: f32) -> Wip {
    let (c, noodle) = geo.wip(g, r);
    if time.is_none() {
        return (c, noodle);
    }
    let head = g
        .head_row
        .filter(|&row| row < g.layout.nodes.len())
        .unwrap_or(0) as f32;
    let dx = row_x(geo, time, head) - geo.x(head);
    (
        (c.0 + dx, c.1),
        noodle.map(|[a, b]| [(a.0 + dx, a.1), (b.0 + dx, b.1)]),
    )
}

/// What the time ruler shows: its scale, how wide the trees under it
/// are (its time runs over them, its words over their labels), when the
/// open rows' commits were made (sorted), the pivot of a zoom from a tree
/// and how much of it is left, whether the mouse is on it, how open it
/// is, its height now, and whether it lays commits side by side.
struct RulerMarks {
    side: bool,
    /// The slot that opens under the mouse, lit.
    hot: Option<(chrono::Level, i64)>,
    scale: chrono::Scale,
    strip: f32,
    times: Vec<i64>,
    pivot: Option<(f64, f32)>,
    lit: bool,
    t: f32,
    height: f32,
    /// How far in the words beside it start, past its lane buttons.
    cell_in: f32,
}

/// Paints the time ruler: weekends shaded while days show, a tier of
/// coarse labels (each sticks at the left while its span is in view) and
/// a tier of fine ticks, where the open rows' commits fall along its
/// foot, now, the pivot of a zoom from a tree, and beside it, over the
/// labels, under the layout's buttons, the span in view, a tick's step,
/// and how many commits it holds.
#[allow(clippy::too_many_lines, reason = "over the limit today; split in cleanup step 4")]
fn chrono_ruler(
    bounds: Bounds<Pixels>,
    m: &RulerMarks,
    colors: &Colors,
    window: &mut Window,
    _cx: &mut App,
) {
    use crate::scene::text::{Align, Look, paint};
    let s = window.scale_factor();
    let left = f32::from(bounds.left());
    let top = f32::from(bounds.top());
    let strip = if m.strip > 0.0 {
        m.strip.min(f32::from(bounds.size.width))
    } else {
        f32::from(bounds.size.width)
    };
    let right = left + strip;
    let full = f32::from(bounds.right());
    let scale = &m.scale;
    // The scale's x is from the trees' left end.
    let x_of = |time: f64| left + scale.x(strip, time);
    let h = m.height;
    // How far open it is, its lanes and words scaling with it.
    let k = m.t;
    let t = if m.lit { m.t } else { m.t * 0.8 };
    let dev = |v: f32| (v * s).round() as i32;
    if m.lit {
        // Lit while the mouse is on it: the wheel zooms it.
        window.paint_quad(fill(
            Bounds::new(bounds.origin, size(bounds.size.width, px(h))),
            colors.ruler.opacity(0.10 * t),
        ));
    }
    let offset = local_offset();
    let unit = chrono::unit(scale.spp, 64.0);
    let from = scale.time(strip, 0.0);
    let to = scale.time(strip, strip);
    let clip = Bounds::new(bounds.origin, size(px(strip), px(h)));
    window.with_content_mask(Some(ContentMask { bounds: clip }), |window| {
        // In time, or side by side in slots, or on the way
        // between: each fades as the other comes.
        let slotted = scale.slotted();
        let all_t = t;
        let t = all_t * (1.0 - slotted);
        // Weekends, while a day is wide enough to see.
        if scale.spp * 20.0 < 86_400.0 {
            let shade = colors.ruler.opacity(0.07 * t);
            let first = (from.floor() as i64 + offset).div_euclid(86_400);
            let last = (to.ceil() as i64 + offset).div_euclid(86_400);
            for day in first..=last.min(first + 400) {
                if !matches!(chrono::weekday(day), 0 | 6) {
                    continue;
                }
                let a = x_of((day * 86_400 - offset) as f64).max(left);
                let b = x_of(((day + 1) * 86_400 - offset) as f64).min(right);
                if b > a {
                    window.paint_quad(fill(
                        Bounds::new(point(px(a), px(top)), size(px(b - a), px(h))),
                        shade,
                    ));
                }
            }
        }
        let (fine, coarse) = chrono::tiers(unit, from, to, offset);
        // The coarse tier: a line down the ruler at each, its label beside
        // it, the one the view starts inside held at the left until the
        // next one pushes it off.
        let big = Look::new(11.0, colors.ruler.opacity(t)).bold();
        let line = colors.ruler.opacity(0.22 * t);
        let xs: Vec<f32> = coarse.iter().map(|(c, _)| x_of(*c as f64)).collect();
        for (i, (_, label)) in coarse.iter().enumerate() {
            let x = ink::pos(s, xs[i], 1.0);
            if x >= left && x <= right {
                ink::line(window, (x, top), (x, top + h), 1.0, line, None);
            }
            let next = xs.get(i + 1).copied().unwrap_or(f32::INFINITY);
            let at = (x + 4.0).max(left + 4.0).min(next - 4.0 - 90.0);
            if at > right || next < left {
                continue;
            }
            paint(
                window,
                &label.clone().into(),
                &big,
                (dev(at), dev(top + 3.0 * k)),
                14.0,
                None,
                Align::Left,
            );
        }
        // The fine tier.
        let small = Look::new(10.5, colors.ruler.opacity(0.85 * t));
        let tick = colors.ruler.opacity(0.5 * t);
        let foot = top + 30.0 * k;
        for (time, label) in fine {
            let x = ink::pos(s, x_of(time as f64), 1.0);
            if x < left - 60.0 || x > right {
                continue;
            }
            ink::line(window, (x, foot - 4.0), (x, foot), 1.0, tick, None);
            paint(
                window,
                &label.into(),
                &small,
                (dev(x + 3.0), dev(top + 17.0 * k)),
                13.0,
                None,
                Align::Left,
            );
        }
        // Where the commits fall: how many in each few px, as bars along
        // its foot.
        let bin = 3.0;
        let n = (strip / bin).ceil().max(1.0) as usize;
        let mut counts = vec![0u32; n];
        let lo = m.times.partition_point(|&c| (c as f64) < from);
        let hi = m.times.partition_point(|&c| (c as f64) <= to);
        for &c in &m.times[lo..hi] {
            let x = scale.x(strip, c as f64);
            if (0.0..strip).contains(&x) {
                counts[((x / bin) as usize).min(n - 1)] += 1;
            }
        }
        let most = counts.iter().copied().max().unwrap_or(0).max(1) as f32;
        let band = 11.0 * k;
        let base = top + h - 2.0 * k;
        let dots = colors.ruler.opacity(0.55 * t);
        for (i, &c) in counts.iter().enumerate() {
            if c == 0 {
                continue;
            }
            // Even one commit shows; many grow on a gentle curve.
            let tall = (2.0 + (band - 2.0) * ((c as f32).ln_1p() / most.ln_1p())).round();
            let x = left + i as f32 * bin;
            window.paint_quad(fill(
                Bounds::new(point(px(x), px(base - tall)), size(px(bin - 1.0), px(tall))),
                dots,
            ));
        }
        // Now, when it is in view.
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0.0, |d| d.as_secs_f64());
        let x = ink::pos(s, x_of(now), 1.0);
        if x >= left && x <= right {
            ink::line(
                window,
                (x, top),
                (x, top + h),
                1.0,
                colors.unpulled.opacity(0.7 * t),
                None,
            );
        }
        // The time a zoom from a tree kept put.
        if let Some((time, left_of)) = m.pivot {
            let x = ink::pos(s, x_of(time), 1.0);
            let c = colors.unpushed.opacity(left_of * t);
            ink::line(window, (x, top), (x, top + h), 1.0, c, None);
            let tri = 4.0;
            window.paint_quad(fill(
                Bounds::new(
                    point(px(x - tri), px(top + h - 2.0 * tri)),
                    size(px(2.0 * tri), px(2.0 * tri)),
                ),
                c,
            ));
        }
        // In slots: a tick at each, what it holds, and where the day (or
        // month, or year) changes, a line and its name, held at the left
        // while its span is in view.
        let slots = scale
            .slots
            .clone()
            .or_else(|| scale.was.as_ref().and_then(|w| w.slots.clone()));
        let t = all_t * slotted;
        if let Some(slots) = slots.filter(|_| t > 0.0) {
            chrono_lanes(
                (left, right, top, k),
                (scale, strip, &slots),
                (m.hot, m.lit, m.t, t),
                colors,
                window,
            );
        }
    });
    // A hair line along its foot, under the trees and their labels both.
    ink::line(
        window,
        (left, ink::pos(s, top + h - 0.5, 1.0)),
        (full, ink::pos(s, top + h - 0.5, 1.0)),
        1.0,
        colors.ruler.opacity(0.2 * t),
        None,
    );
    // Over the labels: what is in view.
    if full - right > 40.0 {
        let x = ink::pos(s, right, 1.0);
        ink::line(
            window,
            (x, top),
            (x, top + h),
            1.0,
            colors.ruler.opacity(0.2 * t),
            None,
        );
        let count = m.times.partition_point(|&c| (c as f64) <= to)
            - m.times.partition_point(|&c| (c as f64) < from);
        // Under the buttons: in time, a tick's step and how many commits
        // are in view; side by side, how many.
        let commits = format!("{count} commit{}", if count == 1 { "" } else { "s" });
        let line = if m.side {
            commits
        } else {
            format!("tick: {} · {commits}", chrono::unit_words(unit))
        };
        let lines = vec![(
            chrono::CELL_WORDS,
            line,
            Look::new(10.5, colors.ruler.opacity(0.85 * t)),
        )];
        let max = dev(full - right - 16.0 - m.cell_in);
        for (y, text, look) in lines {
            paint(
                window,
                &text.into(),
                &look,
                (dev(right + 10.0 + m.cell_in), dev(top + y * k)),
                14.0,
                Some(max),
                Align::Left,
            );
        }
    }
}

/// Buttons joined into one control, `words` each and whether it is on:
/// each rounded at the control's ends, lit under the mouse, the one on
/// filled. With each, its index.
pub(super) fn segmented<const N: usize>(
    key: &str,
    words: [(&'static str, bool); N],
    p: &Palette,
) -> [(gpui::Stateful<gpui::Div>, usize); N] {
    let (hover, on_bg, border, text, muted) = (p.hover, p.border, p.border, p.text, p.muted);
    let mut i = 0;
    words.map(|(w, on)| {
        let k = i;
        i += 1;
        let r = px(chrono::BUTTON / 2.0);
        let b = div()
            .id(gpui::ElementId::Name(format!("{key}-{k}").into()))
            .h(px(chrono::BUTTON))
            .px(px(5.0))
            .flex()
            .items_center()
            .justify_center()
            .overflow_hidden()
            .border_1()
            .border_color(border)
            .when(k > 0, |d| d.border_l_0())
            .when(k == 0, |d| d.rounded_l(r))
            .when(k + 1 == N, |d| d.rounded_r(r))
            .cursor_pointer()
            .text_color(if on { text } else { muted })
            .when(on, |d| d.bg(on_bg).font_weight(gpui::FontWeight::SEMIBOLD))
            .hover(move |d| d.bg(hover).text_color(text))
            .child(w)
            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation());
        (b, k)
    })
}

/// The panel's ruler side by side: a lane for each level, the coarsest
/// on top. A slot that opens is a dot on its level's lane with its words
/// beside it, lit under the mouse; opened, it stretches into a pill along
/// its lane over the slots it opened into, whose dots, darker, lie on the
/// lane under it. A slot that doesn't open (a single commit) has its words
/// alone.
fn chrono_lanes(
    (left, right, top, k): (f32, f32, f32, f32),
    (scale, strip, slots): (&chrono::Scale, f32, &chrono::Slots),
    (hot, lit, open_t, t): (Option<(chrono::Level, i64)>, bool, f32, f32),
    colors: &Colors,
    window: &mut Window,
) {
    use crate::scene::text::{Align, Look, paint, width};
    let s = window.scale_factor();
    let dev = |v: f32| (v * s).round() as i32;
    let offset = local_offset();
    let half = chrono::SLOT / 2.0;
    let lane = |d: f32| top + (chrono::LANE_TOP + d * chrono::LANE) * k;
    let ground = if lit {
        ink::over(colors.ruler.opacity(0.10 * open_t), colors.bg)
    } else {
        colors.bg
    };
    let seen = |a: f32, b: f32| b >= left && a <= right;
    // A row going back into the one it came out of eases to its lane.
    let toggled = scale
        .was
        .as_ref()
        .filter(|w| w.e < 1.0)
        .and_then(|w| Some((w.slots.as_ref()?, w.e)))
        .filter(|(was, _)| was.level == slots.level);
    let depth_of = |r: &chrono::SlotRow| match toggled {
        Some((was, e)) if !was.place.contains_key(&(r.level, r.start.to_bits())) => {
            (r.depth as f32 - 1.0).max(0.0) + e
        }
        _ => r.depth as f32,
    };
    // Every row is a pill along its lane holding its name: one closed
    // as long as its slot, right over its stack; one open over all the
    // slots it opened into; a commit's with the second it was made.
    let mut pills: Vec<(f32, f32, f32, &chrono::SlotRow)> = Vec::new();
    for &o in &slots.opened {
        let (r, last) = (&slots.rows[o], slots.last_under(o));
        let (Some(newest), Some(oldest)) = (slots.rows.get(o + 1), slots.rows.get(last)) else {
            continue;
        };
        let a = left + scale.row_x(strip, oldest) - half + chrono::PILL_IN;
        let b = left + scale.row_x(strip, newest) + half - chrono::PILL_IN;
        if seen(a, b) {
            pills.push((a, b, depth_of(r), r));
        }
    }
    let near = scale.rows_near(slots, strip, -chrono::SLOT, strip + chrono::SLOT);
    for r in slots.rows[near].iter().filter(|r| !r.open) {
        let x = left + scale.row_x(strip, r);
        let (a, b) = (x - half + chrono::PILL_IN, x + half - chrono::PILL_IN);
        if seen(a, b) {
            pills.push((a, b, depth_of(r), r));
        }
    }
    if let Some((was, e)) = toggled {
        for r in &was.rows {
            if r.open || slots.place.contains_key(&(r.level, r.start.to_bits())) {
                continue;
            }
            let x = left + scale.row_x(strip, r);
            let (a, b) = (x - half + chrono::PILL_IN, x + half - chrono::PILL_IN);
            if seen(a, b) {
                pills.push((a, b, (r.depth as f32 - e).max(0.0), r));
            }
        }
    }
    // The deepest first, so those going back in pass under the others.
    pills.sort_by(|a, b| b.2.total_cmp(&a.2));
    let tall = chrono::PILL * k;
    // Where the span of the top level changes, its words with the slot's.
    let mut spans = std::collections::HashSet::new();
    for &(a, b, d, r) in &pills {
        let y = lane(d);
        let on = hot == Some((r.level, r.start as i64));
        let fill_k = chrono::pill_fill(r.level);
        // Every row a pill on its lane, a commit's too with the second it
        // was made. One that opens is a button: lit under the mouse; a
        // press opens it, or folds it back.
        {
            let tone = if on {
                ink::over(colors.trunk.opacity(0.6 * t), ground)
            } else {
                ink::over(colors.ruler.opacity(fill_k * t), ground)
            };
            let (a0, b0) = (ink::pos(s, a, 1.0), ink::pos(s, b, 1.0));
            window.paint_quad(
                fill(
                    Bounds::new(
                        point(px(a0), px(y - tall / 2.0)),
                        size(px(b0 - a0), px(tall)),
                    ),
                    tone,
                )
                .corner_radii(gpui::Corners::all(px(tall / 2.0))),
            );
        }
        // Its name at its left end, held in view while any of it is.
        let mut text = chrono::slot_words(r.level, r.start, offset).0;
        let top_start = slots.level.start(r.start, offset);
        let (_, key, span) = chrono::slot_words(slots.level, top_start, offset);
        if r.depth == 0 && !r.open && !span.is_empty() && (spans.insert(key) || a < left + 4.0) {
            text = format!("{text} {span}");
        }
        let at = a.max(left + 2.0) + 8.0;
        let room = b.min(right) - at - 6.0;
        if room < 12.0 || k < 0.5 {
            continue;
        }
        // On a dark pill, its words in the ground's colour.
        let tone = if on || fill_k >= 0.4 {
            ground.opacity(t)
        } else {
            colors.ruler.opacity(0.85 * t)
        };
        let look = Look::new(10.5, tone);
        let look = if on || r.open { look.bold() } else { look };
        let w = width(&text, &look, window).min(room);
        if w <= 0.0 {
            continue;
        }
        paint(
            window,
            &text.into(),
            &look,
            (dev(at), dev(y - 6.5)),
            13.0,
            Some(dev(room)),
            Align::Left,
        );
    }
}

/// The stems from an open row's dots down to their cards, whose tops are
/// at `top`: a stack's dots all lead to its one card.
#[allow(clippy::too_many_arguments)]
fn chrono_stems(
    bounds: Bounds<Pixels>,
    top: f32,
    groups: &[chrono::Group],
    fades: &[f32],
    dots: &[(Point<Pixels>, Dot)],
    t: f32,
    g: &RepoGraph,
    colors: &Colors,
    window: &mut Window,
) {
    let left = f32::from(bounds.left());
    let s = window.scale_factor();
    for (gr, &fade) in groups.iter().zip(fades) {
        let t = t * fade;
        if t <= 0.0 {
            continue;
        }
        let to = (ink::pos(s, left + gr.attach, 1.0), top);
        for &row in gr.rows.iter().take(chrono::STEMS) {
            let Some(&(at, _)) = dots.iter().find(|(_, d)| *d == Dot::Commit(row)) else {
                continue;
            };
            let from = (f32::from(at.x), f32::from(at.y) + DOT + 1.0);
            let lead = Some(&row) == gr.rows.get(gr.shown);
            let alpha = if lead { 0.55 } else { 0.25 } * t;
            let color = ink::over(colors.node(g, row).opacity(alpha), colors.bg);
            let c = graph::noodle(from, to, (0.0, 1.0));
            ink::cubic(window, c, 1.0, color, None);
        }
        // The dot whose card shows: larger, ringed apart from the tree.
        let Some(&row) = gr.rows.get(gr.shown) else {
            continue;
        };
        let Some(&(at, _)) = dots.iter().find(|(_, d)| *d == Dot::Commit(row)) else {
            continue;
        };
        let node = colors.node(g, row);
        let c = (f32::from(at.x), f32::from(at.y));
        ink::circle(
            window,
            c,
            DOT + 4.0,
            Some(ink::over(node.opacity(0.18 * t), colors.bg)),
            Some((1.0, ink::over(node.opacity(0.7 * t), colors.bg), false)),
        );
        ink::circle(
            window,
            c,
            DOT + 1.5,
            Some(ink::over(node.opacity(t), colors.bg)),
            None,
        );
    }
}

/// Seconds local time is ahead of UTC, read once a minute.
fn local_offset() -> i64 {
    thread_local! {
        static AT: std::cell::Cell<Option<(Instant, i64)>> = const { std::cell::Cell::new(None) };
    }
    AT.with(|at| match at.get() {
        Some((when, offset)) if when.elapsed() < Duration::from_secs(60) => offset,
        _ => {
            let offset = chrono::local_offset();
            at.set(Some((Instant::now(), offset)));
            offset
        }
    })
}

/// A hollow square for the stashes made on the commit at `base`, newer than
/// it so to its right, joined to it by a dotted noodle.
/// `line` is `color` laid over the background, for the dotted noodle.
fn stash(base: Point<Pixels>, r: f32, line: Hsla, color: Hsla, window: &mut Window) {
    let s = 2.5;
    let at = point(base.x + px(STEP * 0.6), base.y + px(r + 5.0));
    let c = graph::noodle(
        (f32::from(at.x) - s, f32::from(at.y)),
        (f32::from(base.x), f32::from(base.y) + r),
        (-1.0, 0.0),
    );
    ink::cubic(window, c, 1.0, line, Some(ink::Dash { on: 1.0, off: 1.5 }));
    window.paint_quad(outline(
        Bounds::new(
            point(at.x - px(s), at.y - px(s)),
            size(px(2.0 * s), px(2.0 * s)),
        ),
        color,
        BorderStyle::Solid,
    ));
}

fn diamond(c: Point<Pixels>, r: f32, color: Hsla, window: &mut Window) {
    let mut path = PathBuilder::fill();
    path.move_to(point(c.x, c.y - px(r)));
    path.line_to(point(c.x + px(r), c.y));
    path.line_to(point(c.x, c.y + px(r)));
    path.line_to(point(c.x - px(r), c.y));
    path.close();
    if let Ok(path) = path.build() {
        window.paint_path(path, color);
    }
}

/// A strip's tree at rest, for the flip: exactly as the panel draws it
/// with its newest commits home and nothing hovered, without the fade at
/// its tail and the tag and stash marks, which are the panel's own.
/// `bounds` are the strip's graph box, logical px.
fn paint_strip_tree(
    bounds: Bounds<Pixels>,
    g: &RepoGraph,
    dirty: bool,
    colors: &Colors,
    window: &mut Window,
) {
    let mask = Bounds::new(
        point(bounds.left(), bounds.top() - px(BLEED)),
        size(bounds.size.width, bounds.size.height + px(2.0 * BLEED)),
    );
    window.with_content_mask(Some(ContentMask { bounds: mask }), |window| {
        paint_strip(
            bounds,
            g,
            0.0,
            Grow::default(),
            None,
            dirty,
            (true, false),
            None,
            colors,
            window,
        );
    });
}

/// How much of a strip lies past each end, 0 to 1 (1 a fade's width or
/// more): older commits past its left end, newer ones past its right. An
/// end the tree has room to show whole gets no fade.
fn strip_hidden(
    bounds: Bounds<Pixels>,
    g: &RepoGraph,
    scroll: f32,
    dirty: bool,
    time: Option<(&chrono::Scale, f32)>,
    window: &Window,
) -> (f32, f32) {
    let rows = g.layout.nodes.len();
    if rows == 0 {
        return (0.0, 0.0);
    }
    let geo = StripGeo::new(bounds, g, scroll, dirty, window.scale_factor());
    let (left, right) = (f32::from(bounds.left()), f32::from(bounds.right()));
    // Where each commit goes laid out by the ruler.
    let xs = time.map(|(sc, _)| sc.row_xs(right, g));
    let time = xs.as_deref().zip(time.map(|(_, t)| t));
    let x = |row: f32| row_x(&geo, time, row);
    // Laid out in time, the oldest and newest needn't be the last and
    // first rows.
    let (oldest, newest) = match time {
        None => (x((rows - 1) as f32), x(0.0)),
        Some(_) => (0..rows)
            .map(|r| x(r as f32))
            .fold((f32::INFINITY, f32::NEG_INFINITY), |(lo, hi), x| {
                (lo.min(x), hi.max(x))
            }),
    };
    // Shown whole, the oldest dot sits PAD in from the left end; older
    // history still to load is past it.
    let older = if g.end {
        ((left + PAD - oldest) / FADE).clamp(0.0, 1.0)
    } else {
        1.0
    };
    let newest = if dirty {
        wip_at(&geo, g, time, DOT).0.0.max(newest)
    } else {
        newest
    };
    let newer = ((newest - (right - PAD)) / FADE).clamp(0.0, 1.0);
    (older, newer)
}

/// Fades the tree into the background at each end it runs on past, as
/// strongly as `(start, end)` say: its left and right ends, or `down` its
/// top and bottom.
fn fade(bounds: Bounds<Pixels>, bg: Hsla, ends: (f32, f32), window: &mut Window) {
    fade_ends(bounds, bg, ends, false, window);
}

fn fade_ends(
    bounds: Bounds<Pixels>,
    bg: Hsla,
    (start, end): (f32, f32),
    down: bool,
    window: &mut Window,
) {
    let long = if down {
        bounds.size.height
    } else {
        bounds.size.width
    };
    let w = px(FADE.min(f32::from(long) / 2.0));
    // Along the tree: from its start towards its end.
    let (angle, band, far) = if down {
        (
            180.,
            size(bounds.size.width, w),
            point(bounds.left(), bounds.bottom() - w),
        )
    } else {
        (
            90.,
            size(w, bounds.size.height),
            point(bounds.right() - w, bounds.top()),
        )
    };
    if start > 0.0 {
        window.paint_quad(fill(
            Bounds::new(bounds.origin, band),
            linear_gradient(
                angle,
                linear_color_stop(bg.opacity(start), 0.),
                linear_color_stop(bg.opacity(0.), 1.),
            ),
        ));
    }
    if end > 0.0 {
        window.paint_quad(fill(
            Bounds::new(far, band),
            linear_gradient(
                angle,
                linear_color_stop(bg.opacity(0.), 0.),
                linear_color_stop(bg.opacity(end), 1.),
            ),
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn message_parts_split_subject_and_body() {
        let (s, b) = message_parts("Add the thing\n\nWhy it was needed.\n\n\n\nMore.\n", true);
        assert_eq!(s, "Add the thing");
        assert_eq!(b, ["Why it was needed.", "", "More."]);
        let (s, b) = message_parts("One line", true);
        assert_eq!(s, "One line");
        assert!(b.is_empty());
        let (s, _) = message_parts("Wrapped\nsubject\n\nbody", true);
        assert_eq!(s, "Wrapped subject");
    }

    #[test]
    fn message_parts_cap_long_bodies() {
        let long = format!("s\n\n{}", vec!["x"; BODY_LINES + 5].join("\n"));
        let (_, b) = message_parts(&long, true);
        assert_eq!(b.len(), BODY_LINES + 1);
        assert_eq!(b.last().unwrap(), "…");
        let wide = format!("s\n\n{}", "é".repeat(BODY_LINE_CHARS + 3));
        let (_, b) = message_parts(&wide, true);
        assert_eq!(b[0].chars().count(), BODY_LINE_CHARS + 1);
    }
}
