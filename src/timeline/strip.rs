//! One repo's strip in the panel: its tree, painted on a canvas that
//! hit-tests the mouse against the dots it painted, its chronology's cards
//! when it is open, and where the mouse finds its label.

use super::chrono::{self, Group, Scale};
use super::*;
use gpui::prelude::*;
use gpui::{ClipboardItem, Hitbox, MouseDownEvent, MouseUpEvent};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

/// The dots as last painted, window position and dot.
type Dots = Vec<(Point<Pixels>, Dot)>;
/// Each commit in a stack: its stack's newest commit's id, and its place in
/// that stack.
type Picks = Arc<HashMap<usize, (String, usize)>>;
/// A wheel handler shared by the strip's tree and its label.
type Wheel = Rc<dyn Fn(&ScrollWheelEvent, &mut App)>;

/// How far greyed a strip's tree on the surface is, at most.
const GREY_OPACITY: f32 = 0.6;
/// A wheel notch's travel, logical px: the zoom counts in notches of it.
const NOTCH: f32 = STEP * 3.0;
/// How near the end of its scroll a strip counts as at its end, logical px.
const END_SLACK: f32 = 0.5;

impl Timelines {
    /// What `status`'s row says and how tall it is now.
    pub fn strip_words(&self, status: &RepoStatus, within: StripIn, cx: &App) -> StripWords {
        let slot = self.slots.get(&status.path);
        let unread = slot.is_some_and(|s| s.error.is_some()) && status.error.is_none();
        let now = crate::motion::now();
        let open_t = match within {
            StripIn::Float => 0.0,
            StripIn::Panel => self.chrono_shown(&status.path, now).0,
        };
        StripWords {
            checkout: checkout_label(slot.and_then(|s| s.graph.as_deref())),
            status: match unread {
                true => "history unreadable".to_string(),
                false => self.standing(status, cx),
            },
            // The ruler is the panel's own, at its top.
            ruler: 0.0,
            // Side by side, each card is a deck, taller than a card in time.
            below: open_t * chrono::below(self.scale(now).0.slotted()),
        }
    }

    /// One repo's strip in the panel: what lies under its row's parts (its
    /// tree, and where the mouse finds its label), and its label's words
    /// for the scene to draw.
    pub fn strip(
        this: &Entity<Timelines>,
        index: usize,
        status: &RepoStatus,
        p: &Palette,
        tree: TreeBy,
        within: StripIn,
        cx: &App,
    ) -> Strip {
        let float = within == StripIn::Float;
        let t = this.read(cx);
        let path = status.path.clone();
        let slot = t.slots.get(&path);
        let graph = slot.and_then(|s| s.graph.clone());
        let now = crate::motion::now();
        let (scroll, gliding) = slot.map_or((0.0, false), |s| s.shown_scroll(now));
        // New commits landing: it shows this far from there.
        let slid = slot.map_or(0.0, |s| s.landing.slid(now).0) * STEP;
        let dirty = status.dirty;
        let grow = t.grow(&path, dirty, now);
        let grow = if float { grow.quiet() } else { grow };
        // Opened into its chronology: how far, and the ruler it is on.
        let (open_t, opening) = if float {
            (0.0, false)
        } else {
            t.chrono_shown(&path, now)
        };
        let (scale, zooming) = t.scale(now);
        let time = (open_t > 0.0).then_some((scale.clone(), open_t));
        let grey = match graph.as_deref().filter(|g| g.end && !float) {
            None => 0.0,
            Some(g) => {
                let width = t.chrono_width;
                let max = scroll_max(g, width, dirty);
                let at_end = slot.is_some_and(|s| s.scroll >= max - END_SLACK);
                // Read only in time: in rows it says nothing.
                let first = (open_t > 0.0)
                    .then(|| g.commits.iter().map(|c| c.time).min())
                    .flatten();
                let first_x = first.map(|f| scale.x(width, f as f64));
                grey_level(at_end, t.all_scroll, max, first_x, open_t)
            }
        };
        let words = t.strip_words(status, within, cx);
        let (ruler, below) = (words.ruler, words.below);
        let width = t.chrono_width;
        let colors = Colors::new(p);
        let cards_top = ruler + STRIP_BAND + chrono::STEM;
        let groups: Arc<Vec<Group>> = Arc::new(match &graph {
            Some(g) if open_t > 0.0 => t.strip_groups(g, &scale, width),
            _ => Vec::new(),
        });
        let draw = |g| Draw {
            g,
            path: &path,
            colors: &colors,
            p,
        };
        let (cards, decks_moving) = match graph.as_deref() {
            Some(g) if open_t > 0.0 => {
                t.chrono_cards(this, draw(g), &groups, cards_top, width, open_t)
            }
            _ => (Vec::new(), false),
        };
        let maxed = graph
            .as_deref()
            .filter(|_| open_t > 0.0)
            .and_then(|g| t.strip_maxed(this, draw(g), &groups, cards_top));
        let wanted: Vec<usize> = groups
            .iter()
            // Only the cards in view.
            .filter(|g| g.left < width && g.left + chrono::CARD_W > 0.0)
            .filter_map(|g| g.rows.get(g.shown).copied())
            .collect();
        let picks: Picks = Arc::new(match &graph {
            Some(g) => stack_picks(&groups, |row| Some(g.commits.get(row)?.id.clone())),
            None => HashMap::new(),
        });
        let leads = graph
            .as_ref()
            .map_or_else(Vec::new, |g| stack_leads(&groups, g));
        let is_open = !float && t.chrono_open(&path);
        let moving = gliding
            || grow.going()
            || opening
            || decks_moving
            || t.focus_moving(now)
            || t.maxed_moving(now)
            || (time.is_some() && zooming);
        let strip_bounds = Rc::new(Cell::new(None::<Bounds<Pixels>>));
        // The dots as last painted, for Ctrl+wheel on one.
        let strip_dots = Rc::new(RefCell::new(Dots::new()));
        let copied = t
            .copied
            .as_ref()
            .filter(|(p, _)| *p == path)
            .map(|&(_, row)| row);
        let web = graph.as_ref().and_then(|g| g.info.web.clone());
        let status_color = crate::view::status_color(status, p);

        let painter = StripPaint {
            graph,
            scroll,
            slid,
            grow,
            copied,
            dirty,
            ink: match tree {
                TreeBy::Itself => Ink::Whole,
                TreeBy::Flip => Ink::Marks,
            },
            time,
            colors,
            surface: p.surface,
            grey,
            ruler,
            below,
            moving,
            groups,
            bounds: strip_bounds.clone(),
            dots: strip_dots.clone(),
            entity: this.clone(),
            path: path.clone(),
            within,
            is_open,
            web,
            picks: picks.clone(),
        }
        .into_canvas(this.clone(), path.clone(), wanted);

        let wheel = strip_wheel(this.clone(), path.clone(), within);
        let on_graph = GraphWheel {
            entity: this.clone(),
            path: path.clone(),
            is_open,
            on_strip: wheel.clone(),
            bounds: strip_bounds,
            dots: strip_dots,
            picks,
            leads,
        };
        let graph_slot = div()
            .id(("strip-graph", index))
            .relative()
            .size_full()
            .on_scroll_wheel(move |e: &ScrollWheelEvent, _, cx| on_graph.wheel(e, cx))
            .child(painter)
            .when(!cards.is_empty(), |d| {
                // Cut to the row as it grows.
                d.child(div().absolute().inset_0().overflow_hidden().children(cards))
            })
            .children(maxed)
            .into_any_element();

        // Its icon and words are the scene's parts, drawn over this: here
        // only where the mouse finds them, and what it says when it rests.
        let mut lines = vec![(status.name.clone(), p.text)];
        if float {
            lines.push((words.checkout.clone(), p.muted));
        }
        lines.push((words.status.clone(), status_color));
        lines.extend(t.main_failing(status, cx).map(|words| (words, p.red)));
        lines.extend(crate::view::status_details(status, p));
        let label = strip_label(this, status, p, within, lines, wheel);
        Strip {
            graph: graph_slot,
            label,
            words,
        }
    }

    /// Its commits' cards, laid out where their dots will be: in slots, a
    /// card for each slot; in time, the cards that would meet stack.
    fn strip_groups(&self, g: &RepoGraph, scale: &Scale, width: f32) -> Vec<Group> {
        let dots: Vec<(usize, f32)> = (0..g.commits.len())
            .map(|row| (row, scale.x(width, chrono::moment(g, row))))
            .collect();
        let mut groups = if scale.slotted() >= 1.0 {
            chrono::slot_groups(&dots, width)
        } else {
            chrono::groups(&dots, width)
        };
        for gr in &mut groups {
            gr.shown = self.picked(g, gr);
        }
        groups
    }

    /// The commit opened whole, over its stack's card from its top (`top`
    /// down the strip) to the strip's foot, as wide as the card.
    fn strip_maxed(
        &self,
        this: &Entity<Timelines>,
        d: Draw,
        groups: &[Group],
        top: f32,
    ) -> Option<AnyElement> {
        let Draw { g, path, .. } = d;
        let lead = &self.maxed.as_ref().filter(|m| m.path == path)?.ids[0];
        let gr = groups.iter().find(|gr| {
            // New commits may lead its stack since.
            gr.rows
                .iter()
                .any(|&r| g.commits.get(r).is_some_and(|c| &c.id == lead))
        })?;
        let view = self.maxed_view(this, d)?;
        Some(
            div()
                .absolute()
                .left(px(gr.left))
                .w(px(chrono::CARD_W))
                .bottom_0()
                .top(px(top))
                .child(view)
                .into_any_element(),
        )
    }
}

/// How greyed a strip is, 0 to 1, once it has no older commits where the
/// others still go: scrolled together past its first commit (`at_end`, by
/// how far `all_scroll` goes past its own `max`), or on the ruler with its
/// first commit at `first_x`, right of the strip's left end. `open_t` blends
/// the two as the row opens into its chronology.
fn grey_level(at_end: bool, all_scroll: f32, max: f32, first_x: Option<f32>, open_t: f32) -> f32 {
    let plain = if at_end {
        ((all_scroll - max) / STEP).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let timed = first_x.map_or(0.0, |x| ((x - PAD - STEP) / FADE).clamp(0.0, 1.0));
    (plain * (1.0 - open_t)).max(timed * open_t)
}

/// Each commit in a stack: its stack's newest commit's id (`id` of its
/// row), and its place in that stack, for a click on its dot to put it on
/// top.
fn stack_picks(
    groups: &[Group],
    id: impl Fn(usize) -> Option<String>,
) -> HashMap<usize, (String, usize)> {
    groups
        .iter()
        .filter_map(|gr| {
            let lead = id(*gr.rows.first()?)?;
            Some(
                gr.rows
                    .iter()
                    .enumerate()
                    .map(move |(k, &r)| (r, (lead.clone(), k))),
            )
        })
        .flatten()
        .collect()
}

/// Where each stack's card meets its stem, and the moment of the commit it
/// shows.
fn stack_leads(groups: &[Group], g: &RepoGraph) -> Vec<(f32, f64)> {
    groups
        .iter()
        .filter_map(|gr| {
            let row = *gr.rows.get(gr.shown)?;
            Some((gr.attach, chrono::moment(g, row)))
        })
        .collect()
}

/// The dot nearest `pos` within reach, and where it is.
fn nearest_dot(dots: &[(Point<Pixels>, Dot)], pos: Point<Pixels>) -> Option<(Dot, Point<Pixels>)> {
    dots.iter()
        .map(|&(at, dot)| {
            let d = f32::from(at.x - pos.x).hypot(f32::from(at.y - pos.y));
            (dot, at, d)
        })
        .filter(|&(_, _, d)| d <= HIT)
        .min_by(|a, b| a.2.total_cmp(&b.2))
        .map(|(dot, at, _)| (dot, at))
}

/// The label's second line: the branch checked out, or the detached commit.
fn checkout_label(graph: Option<&RepoGraph>) -> String {
    match graph.map(|g| &g.info.checkout) {
        Some(crate::repo_info::Checkout::Branch(b) | crate::repo_info::Checkout::Unborn(b)) => {
            b.clone()
        }
        Some(crate::repo_info::Checkout::Detached(h)) => format!("@{h}"),
        None => String::new(),
    }
}

/// What a strip's canvas paints, and what its mouse handlers need.
struct StripPaint {
    graph: Option<Arc<RepoGraph>>,
    scroll: f32,
    /// How much further it shows, on its way there: its fades don't move.
    slid: f32,
    grow: Grow,
    copied: Option<usize>,
    dirty: bool,
    ink: Ink,
    time: Option<(Scale, f32)>,
    colors: Colors,
    surface: Hsla,
    grey: f32,
    ruler: f32,
    below: f32,
    moving: bool,
    groups: Arc<Vec<Group>>,
    /// Where it was last painted, and its dots then, for the wheel.
    bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    dots: Rc<RefCell<Dots>>,
    entity: Entity<Timelines>,
    path: PathBuf,
    within: StripIn,
    is_open: bool,
    web: Option<String>,
    picks: Picks,
}

impl StripPaint {
    /// The stems from an open row's dots down to their cards, whose tops are
    /// at `top`: a stack's dots all lead to its one card.
    fn paint_stems(
        &self,
        g: &RepoGraph,
        bounds: Bounds<Pixels>,
        top: f32,
        dots: &[(Point<Pixels>, Dot)],
        window: &mut Window,
    ) {
        let Some((_, t)) = self.time else {
            return;
        };
        let colors = &self.colors;
        let left = f32::from(bounds.left());
        let s = window.scale_factor();
        for gr in self.groups.iter() {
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

    /// The canvas that paints it; while it shows, the row's commits and
    /// the `wanted` cards load.
    fn into_canvas(
        self,
        shown: Entity<Timelines>,
        path: PathBuf,
        wanted: Vec<usize>,
    ) -> AnyElement {
        let within = self.within;
        canvas(
            // Only strips inside the list's scrolled viewport load.
            move |bounds, window, cx| {
                if window.content_mask().bounds.intersects(&bounds) {
                    shown.update(cx, |t, cx| {
                        t.shown(&path, cx);
                        // The cards follow the strip as the panel's width
                        // changes; its title opens rows at that width too.
                        // Each window's strips are as wide as it is.
                        let width = f32::from(bounds.size.width);
                        match within {
                            StripIn::Panel => t.chrono_width = width,
                            StripIn::Float => t.float_width = width,
                        }
                        if !wanted.is_empty() {
                            t.want_cards(&path, &wanted, cx);
                        }
                    });
                }
                // The mouse handlers act only while this hitbox is hovered,
                // so the hover card, which occludes it, keeps its clicks.
                window.insert_hitbox(bounds, HitboxBehavior::Normal)
            },
            move |bounds, hitbox, window, _cx| self.paint(bounds, hitbox, window),
        )
        .size_full()
        .into_any_element()
    }

    fn paint(self, bounds: Bounds<Pixels>, hitbox: Hitbox, window: &mut Window) {
        self.bounds.set(Some(bounds));
        let Some(g) = self.graph.clone() else { return };
        if self.moving {
            window.request_animation_frame();
        }
        let mask = Bounds::new(
            point(bounds.left(), bounds.top() - px(BLEED)),
            size(bounds.size.width, bounds.size.height + px(2.0 * BLEED)),
        );
        // The tree's band: under the ruler, over the cards. Shut, exactly
        // the strip, as the flip draws it.
        let band = Bounds::new(
            point(bounds.left(), bounds.top() + px(self.ruler)),
            size(
                bounds.size.width,
                bounds.size.height - px(self.ruler) - px(self.below),
            ),
        );
        let time = self.time.as_ref().map(|(s, t)| (s, *t));
        let dots = window.with_content_mask(Some(ContentMask { bounds: mask }), |window| {
            let pose = StripPose {
                scroll: self.scroll + self.slid,
                grow: self.grow.clone(),
                copied: self.copied,
                dirty: self.dirty,
                ink: self.ink,
                time,
            };
            paint_strip(band, &g, pose, &self.colors, window)
        });
        let ends = strip_hidden(band, &g, self.scroll, self.dirty, time, window);
        fade(bounds, self.surface, ends, window);
        if self.grey > 0.0 {
            window.paint_quad(fill(bounds, self.surface.opacity(GREY_OPACITY * self.grey)));
        }
        if self.time.is_some() {
            let top = f32::from(band.bottom()) + chrono::STEM;
            window.with_content_mask(Some(ContentMask { bounds }), |window| {
                self.paint_stems(&g, bounds, top, &dots, window);
            });
        }
        if let Ink::Marks = self.ink {
            return;
        }
        // Only dots that show can be hovered: not ones past the strip's
        // ends, nor ones the list clips away.
        let shown = window.content_mask().bounds.intersect(&mask);
        let dots: Dots = dots
            .into_iter()
            .filter(|(at, _)| shown.contains(at))
            .collect();
        self.dots.borrow_mut().clone_from(&dots);
        let pointer = Rc::new(Pointer {
            entity: self.entity,
            path: self.path,
            dots,
            hitbox,
            left: f32::from(bounds.left()),
            width: f32::from(bounds.size.width),
            dirty: self.dirty,
            within: self.within,
            is_open: self.is_open,
            web: self.web,
            picks: self.picks,
        });
        let on_move = pointer.clone();
        window.on_mouse_event(move |e: &MouseMoveEvent, phase, window, cx| {
            if phase == DispatchPhase::Bubble {
                on_move.moved(e, window, cx);
            }
        });
        let on_down = pointer.clone();
        window.on_mouse_event(move |e: &MouseDownEvent, phase, window, cx| {
            if phase == DispatchPhase::Bubble && e.button == MouseButton::Left {
                on_down.pressed(e, window, cx);
            }
        });
        window.on_mouse_event(move |e: &MouseUpEvent, phase, _, cx| {
            if phase == DispatchPhase::Bubble && e.button == MouseButton::Left {
                pointer.released(e, cx);
            }
        });
    }
}

/// A painted strip's mouse handlers.
struct Pointer {
    entity: Entity<Timelines>,
    path: PathBuf,
    /// The dots that show, as painted.
    dots: Dots,
    hitbox: Hitbox,
    /// The strip's left end and width, window px.
    left: f32,
    width: f32,
    dirty: bool,
    within: StripIn,
    is_open: bool,
    web: Option<String>,
    picks: Picks,
}

impl Pointer {
    /// Drags an open row's ruler while pressed; else hovers the dot under
    /// the mouse.
    fn moved(&self, e: &MouseMoveEvent, window: &mut Window, cx: &mut App) {
        // A press on an open row drags its ruler.
        let pressed = e.pressed_button == Some(MouseButton::Left);
        let dragging = self.entity.update(cx, |t, cx| {
            if t.chrono_press.as_ref().is_none_or(|p| p.path != self.path) {
                return false;
            }
            if !pressed {
                t.chrono_press = None;
                return false;
            }
            t.chrono_drag(f32::from(e.position.x) - self.left, cx);
            t.chrono_dragging()
        });
        if dragging {
            window.refresh();
            return;
        }
        // Not while the panel slides away under the mouse.
        let win = crate::win::hwnd(window);
        let found = (self.hitbox.is_hovered(window) && !crate::panel::is_leaving(cx))
            .then(|| nearest_dot(&self.dots, e.position))
            .flatten()
            .map(|(dot, at)| Hover {
                repo: self.path.clone(),
                dot,
                at,
                above: at.y > window.viewport_size().height / 2.0,
                dirty: self.dirty,
                window: win,
                card: !self.is_open,
            });
        // On the floating view's card, over the tree: the card holds.
        if crate::float_tip::holds_event(e.position, window, cx) {
            return;
        }
        self.entity
            .update(cx, |t, cx| t.hover_at(&self.path, e.position, found, cx));
    }

    /// A left press on the strip.
    fn pressed(&self, e: &MouseDownEvent, window: &mut Window, cx: &mut App) {
        if !self.hitbox.is_hovered(window) {
            return;
        }
        let double = e.click_count >= 2;
        let on_commit = match nearest_dot(&self.dots, e.position) {
            Some((Dot::Commit(row), _)) => Some(row),
            _ => None,
        };
        let path = &self.path;
        match on_commit {
            // A double click on a commit's dot opens the row down to that
            // commit, alone at its finest level.
            Some(row) if double && self.within == StripIn::Panel => {
                let x = f32::from(e.position.x) - self.left;
                let width = self.width;
                self.entity
                    .update(cx, |t, cx| t.dive_to(path, row, x, width, cx));
            }
            // Elsewhere it opens the row into its chronology; open, only
            // its title closes it.
            _ if double && (self.within == StripIn::Float || !self.is_open) => {
                let (within, width) = (self.within, self.width);
                self.entity.update(cx, |t, cx| match within {
                    StripIn::Float => t.scroll_home(path, cx),
                    StripIn::Panel => {
                        t.chrono_press = None;
                        t.toggle_chrono(path, width, cx);
                    }
                });
            }
            // A drag pans the ruler; let go where it went down, it is a
            // click.
            _ if self.is_open => {
                let x = f32::from(e.position.x) - self.left;
                self.entity.update(cx, |t, _| t.chrono_press(path, x));
            }
            Some(row) => self.click(row, e.modifiers.control, cx),
            None => {}
        }
    }

    /// A left release: a click on an open row, where it went down.
    fn released(&self, e: &MouseUpEvent, cx: &mut App) {
        let clicked = self.entity.update(cx, |t, _| {
            if t.chrono_press.as_ref().is_none_or(|p| p.path != self.path) {
                return None;
            }
            t.chrono_release()
        });
        if clicked != Some(true) {
            return;
        }
        let Some((Dot::Commit(row), _)) = nearest_dot(&self.dots, e.position) else {
            return;
        };
        // A click on an open row's dot puts its commit on top of its stack;
        // Ctrl+click opens it on GitHub.
        if !e.modifiers.control
            && let Some((lead, k)) = self.picks.get(&row)
        {
            self.entity.update(cx, |t, cx| t.pick(lead, *k, cx));
            return;
        }
        self.click(row, e.modifiers.control, cx);
    }

    /// A click on a dot copies its commit's id; with Ctrl, opens it on
    /// GitHub.
    fn click(&self, row: usize, ctrl: bool, cx: &mut App) {
        let Some(id) = self.entity.read(cx).commit_id(&self.path, row) else {
            return;
        };
        match (&self.web, ctrl) {
            (Some(web), true) => cx.open_url(&format!("{web}/commit/{id}")),
            _ => {
                cx.write_to_clipboard(ClipboardItem::new_string(id));
                self.entity
                    .update(cx, |t, cx| t.flash_copied(&self.path, row, cx));
            }
        }
    }
}

/// The wheel on a strip. A plain wheel scrolls the panel's list, anywhere
/// on the strip. Shift+wheel, which Windows sends sideways, scrolls every
/// strip through time; a sideways swipe or tilt scrolls this one. Up or
/// left goes back in time.
fn strip_wheel(entity: Entity<Timelines>, path: PathBuf, within: StripIn) -> Wheel {
    Rc::new(move |e: &ScrollWheelEvent, cx: &mut App| {
        let d = e.delta.pixel_delta(px(NOTCH));
        let (x, y) = (f32::from(d.x), f32::from(d.y));
        let (dx, all) = if e.modifiers.shift {
            (if x != 0.0 { x } else { y }, true)
        } else if x.abs() > y.abs() {
            (x, false)
        } else if within == StripIn::Float {
            // The floating view's trees each go their own way, with the
            // plain wheel too.
            (y, false)
        } else {
            // The strips move under the mouse, and no mouse move follows
            // to say so: the hover and its card go.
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
        let step = crate::motion::step_of(e);
        entity.update(cx, |t, cx| t.scroll(&path, dx, (all, step), within, cx));
    })
}

/// The wheel on a strip's tree. On a row open into its chronology it
/// scrolls its commits through time; with Ctrl it zooms the ruler about
/// the commit shown nearest the mouse, which stays put. Shut, it is the
/// strip's wheel.
struct GraphWheel {
    entity: Entity<Timelines>,
    path: PathBuf,
    is_open: bool,
    on_strip: Wheel,
    bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    dots: Rc<RefCell<Dots>>,
    picks: Picks,
    /// Each stack's card's attach point and the moment it shows.
    leads: Vec<(f32, f64)>,
}

impl GraphWheel {
    fn wheel(&self, e: &ScrollWheelEvent, cx: &mut App) {
        if !self.is_open {
            (self.on_strip)(e, cx);
            return;
        }
        let d = e.delta.pixel_delta(px(NOTCH));
        let (x, y) = (f32::from(d.x), f32::from(d.y));
        cx.stop_propagation();
        let at = self
            .bounds
            .get()
            .map(|b| f32::from(e.position.x - b.left()));
        self.entity.update(cx, |t, cx| match at {
            Some(at) if e.modifiers.control && y != 0.0 => {
                self.zoom(t, e.position, y / NOTCH, at, cx);
            }
            _ => t.pan_by(Axis::Panel, if x.abs() > y.abs() { x } else { y }, cx),
        });
    }

    /// Ctrl+wheel by `notches` with the mouse at `pos`, `at` px into the
    /// strip.
    fn zoom(
        &self,
        t: &mut Timelines,
        pos: Point<Pixels>,
        notches: f32,
        at: f32,
        cx: &mut Context<Timelines>,
    ) {
        // On a dot: its commit goes on top of its stack, and the zoom is
        // about it exactly.
        let on_dot = nearest_dot(&self.dots.borrow(), pos).map(|(d, _)| d);
        if let Some(Dot::Commit(row)) = on_dot
            && let Some((lead, k)) = self.picks.get(&row)
        {
            let time = t
                .slots
                .get(&self.path)
                .and_then(|s| s.graph.as_deref())
                .map(|g| chrono::moment(g, row));
            t.pick(lead, *k, cx);
            if let Some(time) = time {
                t.zoom_on(notches, time, cx);
            }
            return;
        }
        // The stack whose card is nearest the mouse.
        let near = self
            .leads
            .iter()
            .min_by(|a, b| (a.0 - at).abs().total_cmp(&(b.0 - at).abs()));
        match near {
            Some(&(home, time)) => t.zoom_about(notches, time, home, cx),
            None => {
                let width = t.chrono_width;
                t.zoom(Axis::Panel, notches, at, width, cx);
            }
        }
    }
}

/// Where the mouse finds a strip's label. In the floating view the view
/// itself handles an icon's clicks (it is dragged by it too) and the wheel
/// over it, which scrolls its rows.
fn strip_label(
    this: &Entity<Timelines>,
    status: &RepoStatus,
    p: &Palette,
    within: StripIn,
    lines: Vec<(String, Hsla)>,
    wheel: Wheel,
) -> AnyElement {
    let this = this.clone();
    let path = status.path.clone();
    div()
        // Its wash goes along with it as the rows change places.
        .id(gpui::ElementId::Path(path.as_path().into()))
        .size_full()
        .cursor_pointer()
        .child(crate::motion::lit(p.wash(0.0), true))
        .when(within == StripIn::Panel, |d| {
            let status = status.clone();
            d.on_scroll_wheel(move |e: &ScrollWheelEvent, _, cx| wheel(e, cx))
                .on_mouse_down(gpui::MouseButton::Right, move |_, window, cx| {
                    cx.stop_propagation();
                    crate::repo_menu::show(&status, window, cx);
                })
                // A double click opens or closes its chronology; the big
                // window opens from the panel's own button only.
                .on_mouse_down(gpui::MouseButton::Left, move |e, _, cx| {
                    if e.click_count < 2 {
                        return;
                    }
                    this.update(cx, |t, cx| {
                        let width = t.chrono_width;
                        t.chrono_press = None;
                        t.toggle_chrono(&path, width, cx);
                    });
                })
        })
        .when(within == StripIn::Panel, |d| {
            d.tooltip(crate::view::tip(lines, p))
        })
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn group(rows: &[usize]) -> Group {
        Group {
            rows: rows.to_vec(),
            left: 0.0,
            attach: 0.0,
            shown: 0,
        }
    }

    #[test]
    fn grey_is_none_before_the_strip_runs_out() {
        assert_eq!(grey_level(false, 500.0, 100.0, None, 0.0), 0.0);
    }

    #[test]
    fn grey_grows_a_step_past_the_end_when_scrolled_together() {
        let half = grey_level(true, 100.0 + STEP / 2.0, 100.0, None, 0.0);
        assert!((half - 0.5).abs() < 1e-6);
        assert_eq!(grey_level(true, 100.0 + 3.0 * STEP, 100.0, None, 0.0), 1.0);
        assert_eq!(grey_level(true, 50.0, 100.0, None, 0.0), 0.0);
    }

    #[test]
    fn grey_on_the_ruler_fades_in_as_the_first_commit_moves_right() {
        let start = PAD + STEP;
        assert_eq!(grey_level(false, 0.0, 0.0, Some(start), 1.0), 0.0);
        let half = grey_level(false, 0.0, 0.0, Some(start + FADE / 2.0), 1.0);
        assert!((half - 0.5).abs() < 1e-6);
        assert_eq!(
            grey_level(false, 0.0, 0.0, Some(start + 2.0 * FADE), 1.0),
            1.0
        );
    }

    #[test]
    fn grey_blends_plain_and_timed_as_the_row_opens() {
        // Fully grey scrolled together, not at all on the ruler: halfway
        // open it is half grey.
        let half = grey_level(true, 100.0 + STEP, 100.0, Some(0.0), 0.5);
        assert!((half - 0.5).abs() < 1e-6);
    }

    #[test]
    fn picks_name_each_commit_by_its_stacks_newest_and_its_place() {
        let groups = [group(&[3, 4, 5]), group(&[7])];
        let picks = stack_picks(&groups, |row| Some(format!("c{row}")));
        assert_eq!(picks.len(), 4);
        assert_eq!(picks[&3], ("c3".to_string(), 0));
        assert_eq!(picks[&5], ("c3".to_string(), 2));
        assert_eq!(picks[&7], ("c7".to_string(), 0));
    }

    #[test]
    fn picks_skip_a_stack_whose_newest_commit_is_unknown() {
        let groups = [group(&[1, 2]), group(&[])];
        let picks = stack_picks(&groups, |_| None);
        assert!(picks.is_empty());
    }

    #[test]
    fn nearest_dot_takes_the_closest_within_reach() {
        let dots = vec![
            (point(px(10.0), px(10.0)), Dot::Commit(0)),
            (point(px(14.0), px(10.0)), Dot::Commit(1)),
            (point(px(100.0), px(10.0)), Dot::Wip),
        ];
        let found = nearest_dot(&dots, point(px(13.0), px(10.0)));
        assert_eq!(found.map(|(d, _)| d), Some(Dot::Commit(1)));
        assert_eq!(nearest_dot(&dots, point(px(50.0), px(10.0))), None);
        let edge = nearest_dot(&dots, point(px(100.0 + HIT), px(10.0)));
        assert_eq!(edge.map(|(d, _)| d), Some(Dot::Wip));
    }
}
