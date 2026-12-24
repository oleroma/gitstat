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

mod alive;
mod card;
mod chrono;
mod column;
mod health;
pub(crate) mod ink;
mod maxed;
mod open;
mod paint;
mod ruler;
mod strip;
mod table_ruler;
mod turn;

#[cfg(test)]
use card::{BODY_LINE_CHARS, BODY_LINES, message_parts};
pub use chrono::Axis;
pub use column::{COLUMN_WIDTH, row_lines};
use paint::{
    Ink, StripPose, fade, fade_ends, paint_strip, paint_strip_tree, scroll_max, strip_hidden,
};
use ruler::segmented;
pub use turn::{Turning, paint_turning, turned};

use crate::git::RepoStatus;
use crate::graph::{self, Class, PrColors, PrState, Seg};
use crate::history::{self, Ref, Stat};
use crate::motion::{self, Rolling, Spring};
use crate::repo_graph::{Load, More, Places, RepoGraph, next_load};
use crate::state::AppState;
use crate::view::Palette;
use gpui::{
    Animation, AnimationExt, AnyElement, App, AppContext, AsyncApp, BorderStyle, Bounds,
    ContentMask, Context, Corner, DispatchPhase, Entity, HitboxBehavior, Hsla, IntoElement,
    MouseButton, MouseMoveEvent, ParentElement, PathBuilder, Pixels, Point, ScrollWheelEvent,
    Styled, WeakEntity, Window, anchored, canvas, deferred, div, fill, linear_color_stop,
    linear_gradient, outline, point, prelude::*, px, rgb, size,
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
/// An open row's own scroll glides to its new place over this long.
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
/// Histories read from GitHub at once.
const MAX_REMOTE: usize = 4;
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
    /// The last reload failed, so the graph is older than `checks` says.
    failed: bool,
    loading_more: bool,
    /// When a page of older history last failed: the next waits a while.
    more_failed: Option<Instant>,
    /// Px the strip is scrolled into the past from the newest row; HEAD's
    /// row, `RepoGraph::home`, is where it rests.
    scroll: f32,
    /// How it gets there, while it is on its way.
    glide: Option<Scroll>,
    /// Big mode's column scrolls on its own, apart from the strip: the row
    /// at its top, 0 for the newest.
    top: f32,
    /// Like `glide`, for `top`.
    top_glide: Option<Scroll>,
    /// New commits landing: how far from there the tree still shows.
    landing: motion::Landing,
    /// Whether it had uncommitted changes when last heard.
    dirty: Option<bool>,
}

/// How a strip or a column gets to where it goes.
#[derive(Clone, Copy)]
enum Scroll {
    /// As the wheel or a drag let go sent it: on from its own speed.
    Rolling(Spring),
    /// From a place, since then, over that long: the way home before a
    /// flip, which is planned to the ms.
    Timed(f32, Instant, Duration),
}

/// Nearer to its place than this, a column's top row is at it: a quarter
/// px, in rows.
const ROW_EPS: f32 = motion::PLACE_EPS / column::ROW;

/// Where a scroll to `to` is at `now`, and whether it is still going.
fn scrolled(to: f32, on: Option<Scroll>, eps: f32, now: Instant) -> (f32, bool) {
    match on {
        Some(Scroll::Rolling(spring)) => spring.shown(now, eps),
        Some(Scroll::Timed(from, start, over)) => glided(to, Some((from, start, over)), now),
        None => (to, false),
    }
}

/// The spring that takes a scroll from where it shows now, at the speed it
/// has, to `to`.
fn rolled(
    to: f32,
    was: (f32, Option<Scroll>),
    eps: f32,
    step: motion::Step,
    now: Instant,
) -> Option<Scroll> {
    let mut spring = match was.1 {
        Some(Scroll::Rolling(spring)) => spring,
        on => Spring::at_rest(scrolled(was.0, on, eps, now).0),
    };
    spring.go(to, step.settle(), eps, now);
    Some(Scroll::Rolling(spring))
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
        scrolled(self.scroll, self.glide, motion::PLACE_EPS, now)
    }

    /// Moves the scroll to `to`, on from wherever it shows now and however
    /// fast it goes.
    fn glide_to(&mut self, to: f32, step: motion::Step, now: Instant) {
        let was = (self.scroll, self.glide);
        self.glide = rolled(to, was, motion::PLACE_EPS, step, now);
        self.scroll = to;
    }

    /// Moves the scroll to `to` over `over`, gliding from wherever it
    /// shows now.
    fn glide_over(&mut self, to: f32, now: Instant, over: Duration) {
        let (shown, _) = self.shown_scroll(now);
        self.glide = Some(Scroll::Timed(shown, now, over));
        self.scroll = to;
    }

    /// The column's top row to draw at `now`, and whether it is gliding.
    fn shown_top(&self, now: Instant) -> (f32, bool) {
        scrolled(self.top, self.top_glide, ROW_EPS, now)
    }

    /// Moves the column's top to `to`, on from wherever it shows now and
    /// however fast it goes.
    fn glide_top_to(&mut self, to: f32, step: motion::Step, now: Instant) {
        self.top_glide = rolled(to, (self.top, self.top_glide), ROW_EPS, step, now);
        self.top = to;
    }

    /// The column carries on to `to` from the `speed` (rows a second) a
    /// drag let it go at.
    fn coast_top_to(&mut self, to: f32, speed: f32, now: Instant) {
        // Too near to go anywhere: it is there.
        self.top_glide = ((to - self.top).abs() >= ROW_EPS)
            .then(|| Scroll::Rolling(Spring::coast(self.top, to, speed, now)));
        self.top = to;
    }

    /// The column, rolling, stays where it shows now.
    fn hold_top(&mut self, now: Instant) {
        if let Some(Scroll::Rolling(_)) = self.top_glide {
            self.top = self.shown_top(now).0;
            self.top_glide = None;
        }
    }

    /// A drag let go has the column still going.
    fn coasting(&self) -> bool {
        matches!(self.top_glide, Some(Scroll::Rolling(s)) if s.coasting())
    }

    fn glide_top_over(&mut self, to: f32, now: Instant, over: Duration) {
        let (shown, _) = self.shown_top(now);
        self.top_glide = Some(Scroll::Timed(shown, now, over));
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
/// the ones the mouse left down.
#[derive(Clone, Default)]
struct Grow {
    dots: Vec<(Dot, f32)>,
    going: bool,
    /// The new commits' dots, by row, as far as they have come.
    born: Vec<(usize, motion::Size)>,
    halos: alive::Halos,
}

impl Grow {
    /// 0 at rest, 1 at full hover size.
    fn of(&self, dot: Dot) -> f32 {
        self.dots
            .iter()
            .find(|(d, _)| *d == dot)
            .map_or(0.0, |(_, k)| *k)
    }

    fn going(&self) -> bool {
        self.going
    }

    /// The radius of a dot between `rest` and `hover`.
    fn radius(&self, dot: Dot, rest: f32, hover: f32) -> f32 {
        rest + (hover - rest) * self.of(dot)
    }
}

/// A dot that has been under the mouse: how far it has grown, on its way
/// up while the mouse is on it and back down once it isn't.
struct Grown {
    repo: PathBuf,
    dot: Dot,
    /// The hover's `dirty`: another state of the tree, another dot.
    dirty: bool,
    /// The mouse is, or was, on its row in the table: that lights too.
    row: bool,
    size: Spring,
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

/// What a load read.
enum Loaded {
    Graph(Option<Box<RepoGraph>>),
    Page(More),
}

pub struct Timelines {
    state: Entity<AppState>,
    slots: HashMap<PathBuf, Slot>,
    /// Loads waiting for one of the free places, so a panel of many repos
    /// doesn't tie up every background thread, nor a Shift+wheel paging
    /// them all at once.
    queue: VecDeque<(PathBuf, Load)>,
    free: Places,
    /// Each repo's place in the panel: the queue goes by it.
    order: HashMap<PathBuf, usize>,
    /// Only ever grows, so a load for a slot since dropped and made again
    /// can't pass for the new slot's.
    generation: u64,
    hover: Option<Hover>,
    /// The dots growing under the mouse, and shrinking back after it.
    grown: Vec<Grown>,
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
    /// The commits that came since the last look; a flip has the next
    /// reading of them wait.
    unseen: alive::Unseen,
    unseen_waits: bool,
    /// The commit to glide to once its history is read.
    seek_commit: Option<alive::Seek>,
    /// A repo whose column big mode should bring into view.
    focus: Option<PathBuf>,
    /// Each repo's GitHub PRs by branch, given to its graph as it lands.
    prs: HashMap<PathBuf, Arc<PrColors>>,
    /// Big mode columns whose header was clicked open: the column shows
    /// the repo's health in place of its commits. Whether it is open, and
    /// the fade there: from how far, since when, over how long.
    expanded: HashMap<PathBuf, (bool, f32, Instant, Duration)>,
    /// How far each repo's health is scrolled, since it was opened.
    health_scrolls: std::cell::RefCell<HashMap<PathBuf, Rolling>>,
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
    /// The floating view's strips' width.
    float_width: f32,
    /// The rows the ruler still lays out while the last of them close.
    chrono_leaving: Vec<PathBuf>,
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
    /// The newest month there has been on the table's ruler: it opened by
    /// itself.
    table_month: Option<i64>,
    /// The panel's open slots of stacks, as the table's.
    panel_stacks: HashSet<(chrono::Level, i64)>,
    panel_stacks_gen: u64,
    panel_month: Option<i64>,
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

/// Who draws a strip's or a column's tree.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum TreeBy {
    /// The strip or column itself.
    Itself,
    /// The flip, which draws the tree itself: the strip or column draws
    /// only its rows' lines and words, and a strip its tag and stash
    /// marks.
    Flip,
}

/// Which window a strip is in.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum StripIn {
    Panel,
    /// The floating view: that window is no bigger than the view, so the
    /// strip says what the mouse rests on itself, and a click opens the
    /// big window through the panel.
    Float,
}

/// The time of day, or the day and time when that isn't today: `14:05`.
pub fn clock(time: i64) -> String {
    let here = |t: i64| t + chrono::offset_at(t as f64);
    history::clock(here(time), here(crate::state::unix_now()))
}

/// A repo's strip in the panel ([`Timelines::strip`]).
pub struct Strip {
    /// Its tree, as big as the row's graph box.
    pub graph: AnyElement,
    /// Where the mouse finds its label, as big as that.
    pub label: AnyElement,
    pub words: StripWords,
}

/// What a row says of its repo, and how tall that makes it: told without
/// making its strip ([`Timelines::strip_words`]).
pub struct StripWords {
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
            free: Places {
                local: crate::git::MAX_PARALLEL,
                remote: MAX_REMOTE,
            },
            order: HashMap::new(),
            generation: 0,
            hover: None,
            grown: Vec::new(),
            card: false,
            card_shown: 0,
            hover_generation: 0,
            letting_go: false,
            copied: None,
            copied_generation: 0,
            stats: HashMap::new(),
            stats_pending: HashSet::new(),
            unseen: Default::default(),
            unseen_waits: false,
            seek_commit: None,
            focus: None,
            prs: HashMap::new(),
            expanded: HashMap::new(),
            health_scrolls: std::cell::RefCell::default(),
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
            float_width: 0.0,
            chrono_leaving: Vec::new(),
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
            table_month: None,
            panel_stacks: HashSet::new(),
            panel_stacks_gen: 0,
            panel_month: None,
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
        let now = motion::now();
        let (from, _) = self.health_shown(path, now);
        if open && from == 0.0 {
            // It opens at its top.
            self.health_scrolls.borrow_mut().remove(path);
        }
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

    /// How `status`'s repo stands, in words: first that its default branch's
    /// checks fail, when they do.
    fn standing(&self, status: &RepoStatus, cx: &App) -> String {
        let label = status.label();
        match self.state.read(cx).fleet.main_failing.get(&status.path) {
            Some(red) => red.label(&label, status.is_synced()),
            None => label,
        }
    }

    /// The same at length, for its tooltip.
    fn main_failing(&self, status: &RepoStatus, cx: &App) -> Option<String> {
        let red = self.state.read(cx).fleet.main_failing.get(&status.path)?;
        Some(red.detail(crate::state::unix_now()))
    }

    /// The page of the agent's session that made the commit checked out in `path`.
    pub fn session(&self, path: &Path) -> Option<String> {
        let g = self.slots.get(path)?.graph.as_ref()?;
        g.commits.get(g.head_row?)?.session.clone()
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
        // Its open row goes too, and with the last one the ruler.
        self.chrono.retain(|p, _| listed.contains(p.as_path()));
        self.chrono_parked.retain(|p| listed.contains(p.as_path()));
        self.expanded.retain(|p, _| listed.contains(p.as_path()));
        self.health_scrolls
            .borrow_mut()
            .retain(|p, _| listed.contains(p.as_path()));
        self.maxed.take_if(|m| !listed.contains(m.path.as_path()));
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
        self.order = wanted.iter().cloned().zip(0..).collect();
        for path in wanted {
            self.shown(&path, cx);
        }
        self.note_dirty(&state.read(cx).statuses, cx);
        self.read_unseen(state, cx);
    }

    /// Takes in the trees as the last run left them (snapshot.rs). A repo's
    /// first check has its tree compared with the repo.
    pub fn restore(&mut self, trees: Vec<(PathBuf, Arc<RepoGraph>)>) {
        for (path, graph) in trees {
            let slot = Slot {
                graph: Some(graph),
                checks: Some(0),
                ..Default::default()
            };
            self.slots.insert(path, slot);
        }
    }

    /// `path`'s tree for the snapshot: one from GitHub only while it is what
    /// the last push left, as nothing compares it with GitHub later.
    pub fn graph_to_save(&self, path: &Path, cx: &App) -> Option<Arc<RepoGraph>> {
        let slot = self.slots.get(path)?;
        let current = || {
            let checks = self.state.read(cx).checks(path);
            !slot.loading && !slot.failed && slot.checks == Some(checks)
        };
        let good = crate::github::remote_slug(path).is_none() || current();
        slot.graph.clone().filter(|_| good)
    }

    /// `path`'s strip is on screen: loads it if it never was, or reloads it
    /// if the repo was checked since.
    fn shown(&mut self, path: &Path, cx: &mut Context<Self>) {
        let checks = self.state.read(cx).checks(path);
        let slot = self.slots.entry(path.to_path_buf()).or_default();
        // Its first check comes first, and leaves the refs it read.
        let unchecked = checks == 0 && crate::github::remote_slug(path).is_none();
        // A load under way finishes first; its redraw comes back here.
        if slot.loading || unchecked || slot.checks == Some(checks) {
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
        while let Some(at) = next_load(&self.queue, &self.order, self.free) {
            let Some((path, load)) = self.queue.remove(at) else {
                return;
            };
            let Some(slot) = self.slots.get_mut(&path) else {
                continue;
            };
            let generation = slot.generation;
            let prev = slot.graph.clone();
            let repo = path.clone();
            let remote = crate::github::remote_slug(&repo).is_some();
            let task = match (load, prev) {
                // A GitHub repo with no clone: its history comes from GitHub,
                // all of it at once.
                (Load::Reload, _) if remote => cx.background_spawn(async move {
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
            *self.places(remote) -= 1;
            cx.spawn(async move |this, cx| {
                let result = task.await;
                this.update(cx, |this, cx| {
                    *this.places(remote) += 1;
                    this.start_loads(cx);
                })
                .ok();
                // Never under a flip, or the glide home before one: the
                // trees it turns stay as it planned them, and the new ones
                // land after.
                Self::land(this, cx, move |this, cx| {
                    this.landed(path, generation, result, cx)
                });
            })
            .detach();
        }
    }

    fn places(&mut self, remote: bool) -> &mut usize {
        match remote {
            true => &mut self.free.remote,
            false => &mut self.free.local,
        }
    }

    /// Takes in what was read: at once, or once the flip under way is over.
    fn land(
        this: WeakEntity<Self>,
        cx: &mut AsyncApp,
        then: impl FnOnce(&mut Self, &mut Context<Self>) + 'static,
    ) {
        cx.update(|cx| {
            crate::flip::when_still(cx, move |cx| {
                this.update(cx, then).ok();
            })
        })
        .ok();
    }

    fn landed(
        &mut self,
        path: PathBuf,
        generation: u64,
        result: Result<Loaded, String>,
        cx: &mut Context<Self>,
    ) {
        if self
            .slots
            .get(&path)
            .is_none_or(|s| s.generation != generation)
        {
            return;
        }
        // The rulers the repo is on, as they show: they go on from there.
        // Not one that isn't set yet, nor for a repo first read, which
        // has nothing to glide from.
        let reload = matches!(result, Ok(Loaded::Graph(Some(_))));
        let shown: Vec<(Axis, chrono::Before)> = [Axis::Panel, Axis::Table]
            .into_iter()
            .filter(|&a| match a {
                Axis::Panel => self.chrono_open(&path),
                Axis::Table => self.table_on(),
            })
            .filter(|_| reload)
            .map(|a| (a, self.before(a)))
            .collect();
        if let Ok(Loaded::Graph(Some(g))) = &result {
            self.land_new(&path, g, motion::now());
        }
        let Some(slot) = self.slots.get_mut(&path) else {
            return;
        };
        match result {
            Ok(Loaded::Graph(Some(g))) => {
                slot.loading = false;
                slot.failed = false;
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
                for (a, was) in shown {
                    self.open_month(a, false);
                    self.follow(a, was);
                }
                self.go_on_seeking(&path, cx);
            }
            Ok(Loaded::Graph(None)) => {
                slot.landing.slide((0.0, 0.0), motion::now());
                slot.loading = false;
                slot.failed = false;
                slot.error = None;
                self.go_on_seeking(&path, cx);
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
                self.go_on_seeking(&path, cx);
            }
            Ok(Loaded::Page(More::Reload)) => self.reload(path.clone(), cx),
            // A repo with a graph keeps it, and its status label: a page
            // of older history that failed (or a reload) is no reason to
            // call the whole history unreadable.
            Err(_) if slot.graph.is_some() => {
                slot.landing.slide((0.0, 0.0), motion::now());
                if slot.loading_more && !slot.loading {
                    slot.more_failed = Some(Instant::now());
                }
                slot.failed |= slot.loading;
                slot.loading = false;
                slot.loading_more = false;
                self.stop_seeking(&path);
            }
            Err(e) => {
                slot.loading = false;
                slot.loading_more = false;
                slot.error = Some(e);
                self.stop_seeking(&path);
            }
        }
        // A check that ended during the load has news this one may have
        // missed.
        self.shown(&path, cx);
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
    fn scroll(
        &mut self,
        path: &Path,
        dx: f32,
        (all, step): (bool, motion::Step),
        within: StripIn,
        cx: &mut Context<Self>,
    ) {
        self.seek_commit = None;
        let now = motion::now();
        let mut more = Vec::new();
        let width = match within {
            StripIn::Panel => self.chrono_width,
            StripIn::Float => self.float_width,
        };
        let dirty: HashSet<PathBuf> = {
            let s = self.state.read(cx);
            let repos = s.statuses.iter().filter(|s| s.dirty);
            repos.map(|s| s.path.clone()).collect()
        };
        // Every strip at once: one scroll for all, on from the one under the
        // mouse, as far as the longest goes; each stops at its oldest
        // commit, and the ones stopped grey out.
        if all {
            let own = self.slots.get(path).and_then(|s| {
                let g = s.graph.as_deref()?;
                Some((s.scroll, scroll_max(g, width, dirty.contains(path))))
            });
            if let Some(own) = own {
                self.all_scroll = motion::scrolled_from(self.all_scroll, own, motion::PLACE_EPS);
            }
            let top = self
                .slots
                .iter()
                .filter_map(|(p, s)| Some((p, s.graph.as_deref()?)))
                .map(|(p, g)| scroll_max(g, width, dirty.contains(p)))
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
            let max = scroll_max(g, width, dirty.contains(p));
            let to = if all {
                shared.min(max)
            } else {
                (slot.scroll + dx).clamp(0.0, max)
            };
            if !g.end && rows * STEP - to < PRELOAD {
                more.push(p.clone());
            }
            slot.glide_to(to, step, now);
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
        self.hover = None;
        self.regrow(motion::now());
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
            slot.landing = Default::default();
        }
        self.seek_commit = None;
        self.table_top = 0.0;
        self.all_scroll = 0.0;
        self.open.clear();
        self.maxed = None;
        self.expanded.clear();
        // Rows open into their chronology stay open, as they were left.
        self.chrono_resume();
        self.chrono_press = None;
        self.unhover();
        cx.notify();
    }

    /// Whether any strip or column is gliding now.
    pub fn gliding(&self) -> bool {
        let now = motion::now();
        self.open_moving(now)
            || self.maxed_moving(now)
            || self.chrono_moving(now)
            || self.alive(now)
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
        let now = motion::now();
        self.seek_commit = None;
        let mut moving = false;
        for slot in self.slots.values_mut() {
            slot.landing.hurry(now);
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
        moving |= self.alive(now);
        self.table_top = 0.0;
        self.all_scroll = 0.0;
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
            slot.glide_to(home, motion::Step::Notch, motion::now());
            cx.notify();
        }
    }

    /// The hovered dot grows, from the size it has, and every other shrinks
    /// back from its own.
    fn regrow(&mut self, now: Instant) {
        let eps = motion::STRENGTH_EPS;
        let hover = self.hover.as_ref();
        let hovered = |d: &Grown| {
            hover.is_some_and(|h| d.repo == h.repo && d.dot == h.dot && d.dirty == h.dirty)
        };
        if let Some(h) = hover
            && !self.grown.iter().any(hovered)
        {
            self.grown.push(Grown {
                repo: h.repo.clone(),
                dot: h.dot,
                dirty: h.dirty,
                row: false,
                size: Spring::at_rest(0.0),
            });
        }
        for d in &mut self.grown {
            // Only a strip's dots have a card.
            d.row = match hover.filter(|_| hovered(d)) {
                Some(h) => !h.card,
                None => d.row,
            };
            let to = if hovered(d) { 1.0 } else { 0.0 };
            d.size.go(to, GROW, eps, now);
        }
        self.grown
            .retain(|d| d.size.shown(now, eps) != (0.0, false));
    }

    /// How far `path`'s dots have grown into their hover size at `now`.
    fn grow(&self, path: &Path, dirty: bool, now: Instant) -> Grow {
        let shown: Vec<(Dot, (f32, bool))> = self
            .grown
            .iter()
            .filter(|d| d.repo == path && d.dirty == dirty)
            .map(|d| (d.dot, d.size.shown(now, motion::STRENGTH_EPS)))
            .collect();
        let mut grow = Grow {
            going: shown.iter().any(|(_, (_, moving))| *moving),
            dots: shown.into_iter().map(|(dot, (k, _))| (dot, k)).collect(),
            ..Default::default()
        };
        self.liven(path, &mut grow, now);
        grow
    }

    /// The mouse moved to `pos` over `path`'s strip, onto a dot (`hit`) or
    /// off them.
    fn hover_at(
        &mut self,
        path: &Path,
        pos: Point<Pixels>,
        hit: Option<Hover>,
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
            hit @ Some(_) => hit,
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
                    let held = self.hover_generation;
                    let timer = cx.background_executor().timer(CARD_GRACE);
                    cx.spawn(async move |this, cx| {
                        timer.await;
                        let mut wait = Duration::from_millis(40);
                        loop {
                            let on_card = cx.update(|cx| card_holds_mouse(cx)).unwrap_or(false);
                            let again = this
                                .update(cx, |this, cx| {
                                    if this.hover_generation != held {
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
            // Back on its dot in time: the card stays.
            if self.letting_go {
                self.letting_go = false;
                self.hover_generation += 1;
            }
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
        let now = motion::now();
        self.letting_go = false;
        self.hover = new;
        self.regrow(now);
        self.hover_generation += 1;
        self.card = sliding;
        if sliding {
            self.rested();
        }
        if self.hover.is_some() && !sliding {
            let generation = self.hover_generation;
            let timer = cx.background_executor().timer(CARD_DELAY);
            cx.spawn(async move |this, cx| {
                timer.await;
                this.update(cx, |this, cx| {
                    if this.hover_generation != generation {
                        return;
                    }
                    if this.rested() {
                        cx.notify();
                    }
                    if this.hover.as_ref().is_some_and(|h| h.card) {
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
            Self::land(this, cx, move |this, cx| {
                this.messages_pending.remove(&id);
                if let Ok(message) = result {
                    this.keep_message(id, message.into());
                    cx.notify();
                }
            });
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
            Self::land(this, cx, move |this, cx| {
                this.stats_pending.remove(&id);
                if let Ok(stat) = result {
                    this.keep_stat(id, stat);
                    cx.notify();
                }
            });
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
}

/// One repo's tree as it is drawn: its graph and path, and the colours it
/// is drawn in. What the parts of a strip or column (rows, cells, cards,
/// decks) are all drawn from.
#[derive(Clone, Copy)]
struct Draw<'a> {
    g: &'a RepoGraph,
    path: &'a Path,
    colors: &'a Colors,
    p: &'a Palette,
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
    fn new(p: &Palette) -> Self {
        let c = |v: u32| -> Hsla { rgb(v).into() };
        if p.dark {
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
