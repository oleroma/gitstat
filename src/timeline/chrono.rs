//! The chronology: a panel row double-clicked open grows into a strip
//! laid out in time. Its dots glide from their even steps to where their
//! commits were made on a time ruler that every open row shares, so rows
//! opened together line up by time. The wheel zooms the ruler, a drag
//! pans it, and a double click closes the row the same way back.

use super::{Colors, PAD, PRELOAD, RepoGraph, STEP, Timelines, progress};
use crate::view::Palette;
use gpui::{
    AnyElement, App, Context, ElementId, Entity, InteractiveElement, IntoElement, ParentElement,
    ScrollWheelEvent, StatefulInteractiveElement, Styled, canvas, div, px,
};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Logical px the time ruler takes above an open row's tree.
pub const RULER: f32 = 18.0;
/// How long a row takes to open into its chronology, or close.
const MORPH: Duration = Duration::from_millis(340);
/// A wheel step's zoom glides over this long.
const ZOOM_GLIDE: Duration = Duration::from_millis(160);
/// One wheel notch zooms by this much.
const ZOOM_STEP: f32 = 1.3;
/// The closest and the farthest the ruler zooms: seconds per px.
const MIN_SPP: f32 = 2.0;
const MAX_SPP: f32 = 86_400.0 * 30.0;
/// Opened alone, a row's newest this many commits fill its strip.
const FIT: usize = 20;
/// A commit's card under an open row's tree: its size, with the plates
/// a stack shows behind it.
pub const CARD_W: f32 = 240.0;
pub const CARD_H: f32 = 216.0;
/// How far each plate behind a stack's card shows, and how many.
const PLATE: f32 = 3.0;
const PLATES: f32 = 2.0;
/// Px from the tree's band down to the cards, which their stems cross.
pub const STEM: f32 = 16.0;
/// Px between two cards side by side.
const CARD_GAP: f32 = 8.0;
/// What an open row takes below its tree: the stems, the cards and a
/// margin under them.
pub const BELOW: f32 = STEM + CARD_H + 10.0;
/// Stems drawn into one stack, at most.
pub const STEMS: usize = 8;

/// A row's opening or closing.
#[derive(Clone, Copy)]
pub(super) struct Chrono {
    open: bool,
    /// Where it set off from, 0 closed to 1 open, along a straight time
    /// line; and when.
    from: f32,
    start: Instant,
    /// How long it takes all the way.
    over: Duration,
}

impl Chrono {
    /// How far open it is at `now` along a straight time line.
    fn linear(&self, now: Instant) -> f32 {
        let d = now.saturating_duration_since(self.start).as_secs_f32() / self.over.as_secs_f32();
        if self.open {
            (self.from + d).min(1.0)
        } else {
            (self.from - d).max(0.0)
        }
    }

    /// How far open it shows at `now`, eased the same both ways, and
    /// whether it is on its way.
    pub(super) fn shown(&self, now: Instant) -> (f32, bool) {
        let l = self.linear(now);
        let moving = if self.open { l < 1.0 } else { l > 0.0 };
        (l * l * (3.0 - 2.0 * l), moving)
    }
}

/// The time ruler every open row shares.
#[derive(Clone, Copy)]
pub(super) struct Ruler {
    /// Seconds per logical px.
    spp: f32,
    /// Px the ruler is panned into the past from `anchor`'s place, PAD in
    /// from the strip's right end.
    pan: f32,
    /// The newest commit's time among the open rows: what sits at the
    /// right end, unpanned.
    anchor: f64,
    /// A zoom or an anchor's change glides: from what, since when.
    glide: Option<(f32, f32, f64, Instant, Duration)>,
}

impl Default for Ruler {
    fn default() -> Self {
        Self {
            spp: 3_600.0,
            pan: 0.0,
            anchor: 0.0,
            glide: None,
        }
    }
}

/// The ruler as drawn at a moment: seconds per px, pan and anchor.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Scale {
    pub spp: f32,
    pub pan: f32,
    pub anchor: f64,
}

impl Scale {
    /// Where `time` sits on a strip whose right end is at `right`.
    pub fn x(&self, right: f32, time: f64) -> f32 {
        right - PAD - ((self.anchor - time) / self.spp as f64) as f32 + self.pan
    }

    /// The time at `x` on a strip whose right end is at `right`.
    pub fn time(&self, right: f32, x: f32) -> f64 {
        self.anchor - (right - PAD + self.pan - x) as f64 * self.spp as f64
    }
}

impl Ruler {
    pub(super) fn shown(&self, now: Instant) -> (Scale, bool) {
        let to = Scale {
            spp: self.spp,
            pan: self.pan,
            anchor: self.anchor,
        };
        let Some((spp, pan, anchor, start, over)) = self.glide else {
            return (to, false);
        };
        let t = progress(start, now, over);
        if t >= 1.0 {
            return (to, false);
        }
        // Zoomed in steps of a ratio: glides evenly in its log.
        let spp = (spp.ln() + (to.spp.ln() - spp.ln()) * t).exp();
        (
            Scale {
                spp,
                pan: pan + (to.pan - pan) * t,
                anchor: anchor + (to.anchor - anchor) * t as f64,
            },
            true,
        )
    }

    fn glide_from(&mut self, now: Instant, over: Duration) {
        let (s, _) = self.shown(now);
        self.glide = Some((s.spp, s.pan, s.anchor, now, over));
    }
}

/// A press on an open row: a drag pans the ruler, a press let go where it
/// went down is a click.
pub(super) struct Press {
    pub path: PathBuf,
    pub x: f32,
    pub pan: f32,
    pub moved: bool,
}

/// Px a press may wander and still be a click.
const SLOP: f32 = 4.0;

/// The newest commit's time in `g`: in date order, among its first rows.
fn newest(g: &RepoGraph) -> Option<i64> {
    g.commits.iter().take(32).map(|c| c.time).max()
}

impl Timelines {
    /// How far `path`'s row is open into its chronology at `now`, and
    /// whether it is on its way.
    pub(super) fn chrono_shown(&self, path: &Path, now: Instant) -> (f32, bool) {
        self.chrono.get(path).map_or((0.0, false), |c| c.shown(now))
    }

    pub(super) fn chrono_moving(&self, now: Instant) -> bool {
        self.chrono.values().any(|c| c.shown(now).1) || self.ruler.shown(now).1
    }

    /// The ruler as it shows now.
    pub(super) fn scale(&self, now: Instant) -> (Scale, bool) {
        self.ruler.shown(now)
    }

    /// Whether `path`'s row is open, or opening.
    pub(super) fn chrono_open(&self, path: &Path) -> bool {
        self.chrono.get(path).is_some_and(|c| c.open)
    }

    /// The newest commit among the open rows.
    fn open_newest(&self) -> Option<i64> {
        self.chrono
            .iter()
            .filter(|(_, c)| c.open)
            .filter_map(|(p, _)| self.slots.get(p)?.graph.as_deref().and_then(newest))
            .max()
    }

    /// Opens `path`'s row into its chronology, or closes it. `width` is
    /// its strip's, logical px: opened alone, its newest commits fill it.
    pub(super) fn toggle_chrono(&mut self, path: &Path, width: f32, cx: &mut Context<Self>) {
        let now = Instant::now();
        self.chrono_width = width;
        let was_alone = !self.chrono.values().any(|c| c.open);
        let open = !self.chrono_open(path);
        let from = self.chrono.get(path).map_or(0.0, |c| c.linear(now));
        self.chrono.insert(
            path.to_path_buf(),
            Chrono {
                open,
                from,
                start: now,
                over: MORPH,
            },
        );
        if open && was_alone {
            // The first open row sets the ruler: its newest commits across
            // its strip, from its newest at the right end.
            if let Some(g) = self.slots.get(path).and_then(|s| s.graph.as_deref())
                && let Some(top) = newest(g)
            {
                let n = g.commits.len().min(FIT);
                let oldest = g.commits[..n].iter().map(|c| c.time).min().unwrap_or(top);
                let room = (width - 2.0 * PAD).max(STEP);
                let span = (top - oldest).max(60) as f32;
                self.ruler = Ruler {
                    spp: (span / room).clamp(MIN_SPP, MAX_SPP),
                    pan: 0.0,
                    anchor: top as f64,
                    glide: None,
                };
            }
        } else if let Some(top) = self.open_newest() {
            // The right end follows the newest open row's newest commit.
            if (top as f64 - self.ruler.anchor).abs() > 0.5 {
                self.ruler.glide_from(now, MORPH);
                self.ruler.anchor = top as f64;
            }
        }
        self.chrono_more(cx);
        self.unhover();
        cx.notify();
    }

    /// The rows left open, and the ones the flip closed, open as the panel
    /// opens: at once, as they were.
    pub(super) fn chrono_resume(&mut self) {
        let now = Instant::now();
        for p in std::mem::take(&mut self.chrono_parked) {
            if let Some(c) = self.chrono.get_mut(&p) {
                c.open = true;
            }
        }
        self.chrono.retain(|_, c| c.open);
        for c in self.chrono.values_mut() {
            c.from = 1.0;
            c.start = now;
        }
        self.ruler.glide = None;
        self.ruler_lit = None;
    }

    /// Every open row closes, the way a double click closes it, all the
    /// way in `over` at most: true when any was open. They open again
    /// when the panel next opens.
    pub(super) fn close_chrono(&mut self, over: Duration) -> bool {
        let now = Instant::now();
        let mut any = false;
        for (p, c) in self.chrono.iter_mut().filter(|(_, c)| c.open) {
            self.chrono_parked.push(p.clone());
            c.from = c.linear(now);
            c.open = false;
            c.start = now;
            c.over = over.min(MORPH);
            any = true;
        }
        any
    }

    /// Zooms the ruler by `notches` of the wheel (up zooms in). With the
    /// newest commit in view it stays put, else the time under `x` does:
    /// px from the left end of a strip `right` px wide.
    pub(super) fn zoom(&mut self, notches: f32, x: f32, right: f32, cx: &mut Context<Self>) {
        let now = Instant::now();
        self.chrono_width = right;
        let to = (self.ruler.spp / ZOOM_STEP.powf(notches)).clamp(MIN_SPP, MAX_SPP);
        let to = snap(self.ruler.spp, to, (right - 2.0 * PAD).max(STEP));
        if (to - self.ruler.spp).abs() < f32::EPSILON {
            return;
        }
        let at = Scale {
            spp: self.ruler.spp,
            pan: self.ruler.pan,
            anchor: self.ruler.anchor,
        };
        // The newest sits at `right - PAD + pan`, whatever the zoom.
        let newest = right - PAD + at.pan;
        let pan = if newest <= right {
            at.pan
        } else {
            let time = at.time(right, x);
            let new = Scale { spp: to, ..at };
            // Keep `time` under `x`.
            at.pan + (x - new.x(right, time))
        };
        self.ruler.glide_from(now, ZOOM_GLIDE);
        self.ruler.spp = to;
        self.ruler.pan = pan.max(0.0);
        self.chrono_more(cx);
        self.unhover();
        cx.notify();
    }

    /// Pans the ruler to `pan` px into the past, at once (a drag).
    pub(super) fn pan_to(&mut self, pan: f32, cx: &mut Context<Self>) {
        let now = Instant::now();
        let (shown, gliding) = self.ruler.shown(now);
        if gliding {
            // Whatever glides finishes where it shows now.
            self.ruler.spp = shown.spp;
            self.ruler.anchor = shown.anchor;
            self.ruler.glide = None;
        }
        self.ruler.pan = pan.max(0.0);
        self.chrono_more(cx);
        self.unhover();
        cx.notify();
    }

    /// Pans the ruler by `dx` px into the past, gliding (the wheel).
    pub(super) fn pan_by(&mut self, dx: f32, cx: &mut Context<Self>) {
        let now = Instant::now();
        self.ruler.glide_from(now, ZOOM_GLIDE);
        self.ruler.pan = (self.ruler.pan + dx).max(0.0);
        self.chrono_more(cx);
        self.unhover();
        cx.notify();
    }

    /// Loads older history for open rows whose loaded commits end within
    /// reach of the strip's left end.
    fn chrono_more(&mut self, cx: &mut Context<Self>) {
        let s = Scale {
            spp: self.ruler.spp,
            pan: self.ruler.pan,
            anchor: self.ruler.anchor,
        };
        let width = self.chrono_width;
        let more: Vec<PathBuf> = self
            .chrono
            .iter()
            .filter(|(_, c)| c.open)
            .filter_map(|(p, _)| {
                let g = self.slots.get(p)?.graph.as_deref()?;
                let oldest = g.commits.last()?.time as f64;
                // In strip units: the right end at `width`.
                (!g.end && s.x(width, oldest) > -PRELOAD).then(|| p.clone())
            })
            .collect();
        for p in more {
            self.load_more(&p, cx);
        }
    }

    /// A press on an open row at `x`.
    pub(super) fn chrono_press(&mut self, path: &Path, x: f32) {
        self.chrono_press = Some(Press {
            path: path.to_path_buf(),
            x,
            pan: self.ruler.pan,
            moved: false,
        });
    }

    /// The mouse moved to `x` with the button down: past the slop, the
    /// ruler pans with it. True while a drag goes on.
    pub(super) fn chrono_drag(&mut self, x: f32, cx: &mut Context<Self>) -> bool {
        let Some(press) = &mut self.chrono_press else {
            return false;
        };
        if !press.moved && (x - press.x).abs() < SLOP {
            return false;
        }
        press.moved = true;
        let pan = press.pan + (x - press.x);
        self.pan_to(pan, cx);
        true
    }

    /// The button went up: whether the press was a click (it didn't drag).
    pub(super) fn chrono_release(&mut self) -> Option<bool> {
        self.chrono_press.take().map(|p| !p.moved)
    }

    pub(super) fn chrono_dragging(&self) -> bool {
        self.chrono_press.as_ref().is_some_and(|p| p.moved)
    }
}

/// Spans the zoom settles on, seconds: the strip showing a day, a week or
/// a year.
const SNAPS: [f32; 3] = [86_400.0, 7.0 * 86_400.0, 365.25 * 86_400.0];
/// How near a snap a zoom has to land to settle on it, as a ratio.
const SNAP_NEAR: f32 = 1.15;

/// Where a zoom from `from` to `to` seconds per px settles, on a strip
/// whose ruler shows `room` px: on a day, a week or a year across it when
/// it passes one or lands near one, unless it starts there (the next
/// step goes on past it).
fn snap(from: f32, to: f32, room: f32) -> f32 {
    let (lo, hi) = (from.min(to), from.max(to));
    SNAPS
        .iter()
        .map(|span| span / room)
        .filter(|&at| (from / at).ln().abs() > 1e-3)
        .filter(|&at| (lo..=hi).contains(&at) || (to / at).ln().abs() < SNAP_NEAR.ln())
        .min_by(|a, b| (to / a).ln().abs().total_cmp(&(to / b).ln().abs()))
        .unwrap_or(to)
}

/// A card under an open row's tree: the commits it holds, newest first
/// (more than one, it is a stack), and where it is, px from the strip's
/// left end: its left edge, and where its stems meet its top.
#[derive(Clone, Debug, PartialEq)]
pub struct Group {
    pub rows: Vec<usize>,
    pub left: f32,
    pub attach: f32,
}

/// Lays the cards out along a strip `width` px wide, from the commits'
/// dots `(row, x)`: from the newest, each card centred under its dot
/// (kept inside the strip while its dot is), and every older commit whose
/// card would run into it stacked behind it. Zoomed in, the dots spread
/// and stacks come apart.
pub fn groups(dots: &[(usize, f32)], width: f32) -> Vec<Group> {
    let mut dots: Vec<(usize, f32)> = dots
        .iter()
        .copied()
        .filter(|&(_, x)| x > -CARD_W && x < width + CARD_W)
        .collect();
    // Newest first: right to left, and by row where they meet.
    dots.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
    let mut out: Vec<Group> = Vec::new();
    for (row, x) in dots {
        if let Some(g) = out.last_mut() {
            // Its own card, centred under it, would reach this one's.
            if x + CARD_W / 2.0 + CARD_GAP > g.left {
                g.rows.push(row);
                continue;
            }
        }
        let mut left = x - CARD_W / 2.0;
        if (0.0..=width).contains(&x) && width >= CARD_W {
            left = left.clamp(0.0, width - CARD_W);
        }
        if let Some(g) = out.last() {
            left = left.min(g.left - CARD_GAP - CARD_W);
        }
        let attach = x.clamp(left + 10.0, left + CARD_W - PLATE * PLATES - 10.0);
        out.push(Group {
            rows: vec![row],
            left,
            attach,
        });
    }
    out
}

impl Timelines {
    /// The cards under `path`'s open row: `top` px down the strip, at
    /// `alpha`, each the commit's whole card with its message scrolled
    /// by Ctrl+wheel. A stack's count zooms in on it when clicked.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn chrono_cards(
        &self,
        this: &Entity<Timelines>,
        g: &RepoGraph,
        path: &Path,
        groups: &[Group],
        (top, width, alpha): (f32, f32, f32),
        web: Option<&str>,
        colors: &Colors,
        p: &Palette,
    ) -> Vec<AnyElement> {
        let w = CARD_W - PLATE * PLATES;
        let h = CARD_H - PLATE * PLATES;
        groups
            .iter()
            .filter(|gr| gr.left < width && gr.left + CARD_W > 0.0)
            .filter_map(|gr| {
                let row = *gr.rows.first()?;
                let id = g.commits.get(row)?.id.clone();
                let mut lines = self.commit_card(g, row, path, colors, p, true)?;
                if let Some(web) = web {
                    let url = format!("{web}/commit/{id}");
                    let words = if web.contains("github.com") {
                        "Open on GitHub ↗"
                    } else {
                        "Open in the browser ↗"
                    };
                    lines.push(
                        div()
                            .flex()
                            .child(
                                div()
                                    .id(ElementId::Name(format!("chrono-web-{id}").into()))
                                    .text_color(colors.trunk)
                                    .cursor_pointer()
                                    .hover(|d| d.underline())
                                    .on_click(move |_, _, cx| cx.open_url(&url))
                                    .child(words),
                            )
                            .into_any_element(),
                    );
                }
                let (scroll, natural) = self.chrono_cards.get(&id).copied().unwrap_or_default();
                let max = (natural - (h - 2.0 * CARD_PAD)).max(0.0);
                let scroll = scroll.min(max);
                let stacked = gr.rows.len() - 1;
                let (measure, scroller, zoomer) = (this.clone(), this.clone(), this.clone());
                let (measured_id, scrolled_id) = (id.clone(), id.clone());
                let attach = gr.attach;
                // The plates behind a stack, farthest first.
                let plates = (1..=stacked.min(PLATES as usize)).rev().map(|k| {
                    let off = PLATE * k as f32;
                    div()
                        .absolute()
                        .left(px(off))
                        .top(px(off))
                        .w(px(w))
                        .h(px(h))
                        .rounded_md()
                        .border_1()
                        .border_color(p.border)
                        .bg(p.surface)
                        .into_any_element()
                });
                let content = div()
                    .absolute()
                    .left(px(CARD_PAD))
                    .right(px(CARD_PAD))
                    .top(px(CARD_PAD - scroll))
                    .flex()
                    .flex_col()
                    .gap_1()
                    .text_xs()
                    .text_color(p.text)
                    .children(lines)
                    .child(
                        canvas(
                            move |b, _, cx| {
                                let natural = f32::from(b.size.height);
                                measure.update(cx, |t, _| {
                                    let e = t.chrono_cards.entry(measured_id.clone()).or_default();
                                    e.1 = natural;
                                });
                            },
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .inset_0(),
                    );
                // Fades where the message runs on past the card.
                let surface = p.bg;
                let ends = canvas(
                    |_, _, _| (),
                    move |bounds, _, window, _| {
                        if max < 0.5 {
                            return;
                        }
                        let above = (scroll / super::FADE).clamp(0.0, 1.0);
                        let below = ((max - scroll) / super::FADE).clamp(0.0, 1.0);
                        super::fade_ends(bounds, surface, (above, below), true, window);
                    },
                )
                .absolute()
                .inset_0();
                let badge = (stacked > 0).then(|| {
                    div()
                        .id(ElementId::Name(format!("chrono-stack-{id}").into()))
                        .absolute()
                        .top(px(4.0))
                        .right(px(4.0))
                        .px_1()
                        .rounded_sm()
                        .bg(p.hover)
                        .text_xs()
                        .text_color(p.muted)
                        .cursor_pointer()
                        .child(format!("+{stacked}"))
                        .on_click(move |_, _, cx| {
                            zoomer.update(cx, |t, cx| t.zoom(3.0, attach, width, cx));
                        })
                });
                let card = div()
                    .id(ElementId::Name(format!("chrono-card-{id}").into()))
                    .absolute()
                    .left_0()
                    .top_0()
                    .w(px(w))
                    .h(px(h))
                    .rounded_md()
                    .border_1()
                    .border_color(p.border)
                    .bg(p.bg)
                    .overflow_hidden()
                    .on_scroll_wheel(move |e: &ScrollWheelEvent, _, cx: &mut App| {
                        if !e.modifiers.control {
                            return;
                        }
                        cx.stop_propagation();
                        let d = f32::from(e.delta.pixel_delta(px(20.0)).y);
                        scroller.update(cx, |t, cx| {
                            let entry = t.chrono_cards.entry(scrolled_id.clone()).or_default();
                            let to = (entry.0 - d).clamp(0.0, max);
                            if (to - entry.0).abs() > 0.01 {
                                entry.0 = to;
                                cx.notify();
                            }
                        });
                    })
                    .child(content)
                    .child(ends)
                    .children(badge);
                Some(
                    div()
                        .absolute()
                        .left(px(gr.left))
                        .top(px(top))
                        .w(px(CARD_W))
                        .h(px(CARD_H))
                        .opacity(alpha)
                        .children(plates)
                        .child(card)
                        .into_any_element(),
                )
            })
            .collect()
    }

    /// The cards' commits' messages and line stats, asked for once.
    pub(super) fn want_cards(&mut self, path: &Path, rows: &[usize], cx: &mut Context<Self>) {
        for &row in rows {
            self.request_message(path, row, cx);
            self.request_stat(path, row, cx);
        }
    }
}

/// Px inside a card's edge.
const CARD_PAD: f32 = 8.0;

/// A tick's step on the ruler, seconds, and how its labels read.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Unit {
    Minutes(i64),
    Hours(i64),
    Days(i64),
    Months(i64),
    Years(i64),
}

/// The finest step whose ticks are at least `min_px` apart at `spp`.
pub(super) fn unit(spp: f32, min_px: f32) -> Unit {
    let secs = spp as f64 * min_px as f64;
    const STEPS: [Unit; 17] = [
        Unit::Minutes(1),
        Unit::Minutes(5),
        Unit::Minutes(15),
        Unit::Minutes(30),
        Unit::Hours(1),
        Unit::Hours(3),
        Unit::Hours(6),
        Unit::Hours(12),
        Unit::Days(1),
        Unit::Days(2),
        Unit::Days(7),
        Unit::Months(1),
        Unit::Months(3),
        Unit::Months(6),
        Unit::Years(1),
        Unit::Years(5),
        Unit::Years(10),
    ];
    STEPS
        .into_iter()
        .find(|u| u.approx_secs() >= secs)
        .unwrap_or(Unit::Years(10))
}

impl Unit {
    fn approx_secs(self) -> f64 {
        match self {
            Unit::Minutes(n) => n as f64 * 60.0,
            Unit::Hours(n) => n as f64 * 3_600.0,
            Unit::Days(n) => n as f64 * 86_400.0,
            Unit::Months(n) => n as f64 * 30.44 * 86_400.0,
            Unit::Years(n) => n as f64 * 365.25 * 86_400.0,
        }
    }
}

/// Days from 1970-01-01 to `y-m-d` (Howard Hinnant's days_from_civil).
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// `(y, m, d)` of day `days` from 1970-01-01.
fn civil(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// The ticks of `unit` from `from` to `to` (Unix seconds, local time
/// `offset` seconds ahead of UTC): each one's time and its label.
pub(super) fn ticks(unit: Unit, from: f64, to: f64, offset: i64) -> Vec<(i64, String)> {
    let mut out = Vec::new();
    let (from, to) = (from.floor() as i64 + offset, to.ceil() as i64 + offset);
    let label_day = |t: i64| {
        let (_, m, d) = civil(t.div_euclid(86_400));
        format!("{} {d}", MONTHS[(m - 1) as usize])
    };
    match unit {
        Unit::Minutes(_) | Unit::Hours(_) | Unit::Days(_) => {
            let step = unit.approx_secs() as i64;
            // Days and weeks from midnight; a week from a Monday.
            let base = match unit {
                Unit::Days(7) => 4 * 86_400,
                _ => 0,
            };
            let mut t = (from - base).div_euclid(step) * step + base;
            while t <= to && out.len() < 400 {
                if t >= from {
                    let secs = t.rem_euclid(86_400);
                    let label = if secs == 0 {
                        label_day(t)
                    } else {
                        format!("{:02}:{:02}", secs / 3_600, secs % 3_600 / 60)
                    };
                    out.push((t - offset, label));
                }
                t += step;
            }
        }
        Unit::Months(n) | Unit::Years(n) => {
            let months = if let Unit::Years(_) = unit { n * 12 } else { n };
            let (y0, m0, _) = civil(from.div_euclid(86_400));
            let mut k = (y0 * 12 + m0 - 1).div_euclid(months) * months;
            loop {
                let (y, m) = (k.div_euclid(12), k.rem_euclid(12) + 1);
                let t = days_from_civil(y, m, 1) * 86_400;
                if t > to || out.len() >= 400 {
                    break;
                }
                if t >= from {
                    let label = if m == 1 {
                        y.to_string()
                    } else {
                        MONTHS[(m - 1) as usize].to_string()
                    };
                    out.push((t - offset, label));
                }
                k += months;
            }
        }
    }
    out
}

/// Seconds local time is ahead of UTC now.
#[cfg(windows)]
pub(super) fn local_offset() -> i64 {
    use windows_sys::Win32::System::SystemInformation::{GetLocalTime, GetSystemTime};
    let mut l = unsafe { std::mem::zeroed() };
    let mut u = unsafe { std::mem::zeroed() };
    unsafe {
        GetLocalTime(&mut l);
        GetSystemTime(&mut u);
    }
    let secs = |t: &windows_sys::Win32::Foundation::SYSTEMTIME| {
        days_from_civil(t.wYear as i64, t.wMonth as i64, t.wDay as i64) * 86_400
            + t.wHour as i64 * 3_600
            + t.wMinute as i64 * 60
    };
    // To the quarter hour, which every zone keeps to.
    ((secs(&l) - secs(&u)) as f64 / 900.0).round() as i64 * 900
}

#[cfg(not(windows))]
pub(super) fn local_offset() -> i64 {
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cards_stack_until_they_fit_side_by_side() {
        // Three commits close together, one far older.
        let g = groups(&[(0, 600.0), (1, 560.0), (2, 500.0), (3, 100.0)], 640.0);
        assert_eq!(g.len(), 2);
        assert_eq!(g[0].rows, vec![0, 1, 2]);
        assert_eq!(g[1].rows, vec![3]);
        // The newest card stays inside the strip, the older clear of it.
        assert!(g[0].left + CARD_W <= 640.0);
        assert!(g[1].left + CARD_W + CARD_GAP <= g[0].left + 0.01);
        // Spread apart, each has its own.
        let g = groups(&[(0, 900.0), (1, 600.0), (2, 300.0)], 1000.0);
        assert_eq!(g.len(), 3);
    }

    #[test]
    fn zoom_settles_on_a_day_then_goes_on_past_it() {
        let room = 300.0;
        let day = 86_400.0 / room;
        // Zooming out across a day stops on it.
        assert_eq!(snap(day / 1.5, day * 1.2, room), day);
        // Landing near one settles on it.
        assert_eq!(snap(day * 1.4, day * 1.1, room), day);
        // From it, the next step leaves it.
        assert_eq!(snap(day, day * 1.3, room), day * 1.3);
        // Far from any, nothing changes.
        assert_eq!(snap(day * 2.0, day * 2.6, room), day * 2.6);
    }

    #[test]
    fn civil_round_trips() {
        for days in [-1000, 0, 1, 59, 365, 10_957, 20_000, 20_789] {
            let (y, m, d) = civil(days);
            assert_eq!(days_from_civil(y, m, d), days);
        }
        assert_eq!(civil(0), (1970, 1, 1));
    }

    #[test]
    fn scale_maps_time_both_ways() {
        let s = Scale {
            spp: 60.0,
            pan: 30.0,
            anchor: 1_000_000.0,
        };
        let x = s.x(400.0, 994_000.0);
        assert!((s.time(400.0, x) - 994_000.0).abs() < 1e-3);
        assert!((s.x(400.0, 1_000_000.0) - (400.0 - PAD + 30.0)).abs() < 1e-3);
    }

    #[test]
    fn units_grow_with_zoom() {
        assert_eq!(unit(1.0, 60.0), Unit::Minutes(1));
        assert_eq!(unit(60.0, 60.0), Unit::Hours(1));
        assert_eq!(unit(86_400.0, 60.0), Unit::Months(3));
    }

    #[test]
    fn day_ticks_land_on_local_midnight() {
        // 2026-12-01 00:00 UTC, an hour ahead.
        let t0 = days_from_civil(2026, 12, 1) * 86_400;
        let ticks = ticks(Unit::Days(1), t0 as f64, (t0 + 2 * 86_400) as f64, 3_600);
        assert_eq!(ticks[0], (t0 + 86_400 - 3_600, "Dec 2".to_string()));
    }

    #[test]
    fn month_ticks_say_the_year_in_january() {
        let t0 = days_from_civil(2025, 11, 15) * 86_400;
        let t1 = days_from_civil(2026, 2, 15) * 86_400;
        let labels: Vec<String> = ticks(Unit::Months(1), t0 as f64, t1 as f64, 0)
            .into_iter()
            .map(|(_, l)| l)
            .collect();
        assert_eq!(labels, ["Dec", "2026", "Feb"]);
    }
}
