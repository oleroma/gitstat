//! The big window, drawn from the scene.
//!
//! `scene::window` says where each part goes, in whole device px from the
//! window's corner; this paints them there. gitstat draws the title bar
//! itself: its colour, icon, name and three buttons, which Windows still
//! works (dragging, snapping, minimising, closing) through the places
//! this marks for it. What it paints itself (the title bar, the top
//! bar's words and bar, the columns' headers and lines) it first lists as
//! a picture (`scene::parts`) and then paints from that list: the list
//! the flip carries to the panel's. A column's tree and rows, a spine's
//! words, the pull requests and the bottom bar are ordinary GPUI
//! elements, the slots, laid out at the device px the layout gives them
//! and painted between the picture's fills and its words.

use super::panel_scene::{BUTTON_RADIUS, centred, count_words, hit, measure, put, width};
use super::{
    Cell, Mode, Palette, StatusView, cell_of, day, digest, filter_key, flight, folded, glance,
    refresh, repo_color, repo_row, rim, rim_width, section_color, section_text, section_tint,
    spine, table_cells, title_bar, titles, tone_counts,
};
use crate::config::Section;
use crate::git::RepoStatus;
use crate::layout::Rect;
use crate::motion::{self, Glow, LitLook, Rolling, Washes};
use crate::scene::paint;
use crate::scene::panel::{HEADLINE as GLYPH, SMALL, TINY};
use crate::scene::parts::{Key, Part, Picture, Sheet, What, lerp_color};
use crate::scene::text::{Look, text};
use crate::scene::window::{
    self as place, CellSpec, HEAD_ICON, HEAD_LINE, HEAD_NAME, HEADLINE, HeadSpec,
};
use crate::state::AppState;
use crate::timeline::{Timelines, TreeBy};
use gpui::{
    AnyElement, App, Bounds, ContentMask, Context, DispatchPhase, Element, ElementId,
    GlobalElementId, Hitbox, HitboxBehavior, Hsla, InspectorElementId, IntoElement, LayoutId,
    MouseButton, MouseDownEvent, MouseExitEvent, MouseMoveEvent, MouseUpEvent, ParentElement,
    Pixels, ScrollWheelEvent, SharedString, Style, Styled, Window, WindowControlArea, div, point,
    prelude::*, px, relative,
};
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

/// The title bar's glyphs' size, logical px, as Windows 11 draws them.
const CAPTION_GLYPH: f32 = 10.0;
/// The top of the title bar left to Windows, logical px: where the mouse
/// sizes the window by its top edge.
const TOP_GRIP: f32 = 4.0;
/// The close button under the mouse.
const CLOSE_HOVER: u32 = 0xc42b1c;
const CLOSE_PRESS: u32 = 0xa32317;

/// The title bar's buttons with the mouse off them all.
pub(super) const UNLIT: [(f32, f32); 3] = [(0.0, 0.0); 3];
/// The radius Windows 11 rounds a window's corners with, logical px.
const RADIUS: f32 = 8.0;

/// The settings gear, in the title bar's font: the gear among the text
/// fonts' symbols is the colour emoji font's, a picture that takes no
/// colour and can't fade.
pub(super) const GEAR: &str = "\u{e713}";
/// The clock with an arrow round it, in the title bar's font: the table
/// laid out in time.
const HISTORY: &str = "\u{e81c}";

/// The font the title bar's glyphs come from: Windows 11's, else Windows
/// 10's.
pub(crate) fn caption_font(cx: &App) -> &'static str {
    static FONT: std::sync::OnceLock<&'static str> = std::sync::OnceLock::new();
    FONT.get_or_init(|| {
        let fluent = "Segoe Fluent Icons";
        if cx
            .text_system()
            .all_font_names()
            .iter()
            .any(|n| n == fluent)
        {
            fluent
        } else {
            "Segoe MDL2 Assets"
        }
    })
}

/// A cell of the table: a section's spine or a repo's column, with what
/// it shows when it is in sight.
enum CellPart {
    /// A section's spine, in its colour.
    Spine(Section, Hsla, Option<AnyElement>),
    Column(Option<Box<ColumnPart>>),
}

/// A repo's column: what its header says, and its slots.
struct ColumnPart {
    repo: Arc<RepoStatus>,
    color: Hsla,
    checkout: SharedString,
    status: SharedString,
    /// Where its rows' lines go, when it draws them.
    lines: Option<Vec<f32>>,
    title: Option<AnyElement>,
    glance: Option<AnyElement>,
    /// None in a flip while it doesn't show.
    body: Option<AnyElement>,
    /// How far its body is laid out in time, 0 to 1.
    time: f32,
}

/// The big window as a flip draws it, in the panel's window.
#[derive(Clone, Copy)]
pub(super) struct Staged {
    /// Where its window is, device px in the panel's.
    pub rect: Rect,
    pub maximized: bool,
    /// What only it shows is drawn.
    pub shows: bool,
}

/// The big window as one element, as big as its window; or, in a flip,
/// drawn in the flip's window where its own window is on the screen.
pub(super) struct WindowScene {
    p: Palette,
    maximized: bool,
    font: &'static str,
    headline: SharedString,
    headline_color: Hsla,
    subline: SharedString,
    /// The health bar's counts, and whether a check runs.
    health: Option<([usize; 3], bool)>,
    day: Option<day::DayPart>,
    /// Its edges, on their way to other counts.
    shares: Option<[f32; 2]>,
    /// The button that lays the table out in time, and whether it is.
    chrono: Option<AnyElement>,
    chrono_on: bool,
    settings: Option<AnyElement>,
    refresh: Option<AnyElement>,
    refresh_words: SharedString,
    checking: bool,
    cells: Vec<CellPart>,
    /// The time ruler at the table's left: how wide it is now, logical
    /// px, and what draws it.
    ruler: (f32, Option<AnyElement>),
    /// What came in since you looked, under the top bar: how tall it is
    /// now, logical px, and what draws it.
    digest: (f32, Option<AnyElement>),
    /// What shows in the table's place when there is no table.
    body: Option<AnyElement>,
    prs: Option<AnyElement>,
    footer: Option<AnyElement>,
    /// How lit each of the title bar's buttons is.
    caption: [Rc<RefCell<Glow>>; 3],
    scroll: Rolling,
    /// The cell a click asked for, to glide to.
    reveal: Option<usize>,
    /// In a flip: its window's inside in the window that draws the flip,
    /// device px.
    stage: Option<Rect>,
}

/// The window laid out for this frame.
pub(super) struct Laid {
    layout: place::Layout,
    /// Its corner in the window that draws it, device px.
    at: (i32, i32),
    counts: Vec<(SharedString, Hsla)>,
    /// What each shown column says at a glance, the pull requests and
    /// the bottom bar, measured, yet to be put where they go.
    glances: Vec<Option<AnyElement>>,
    prs: Option<AnyElement>,
    footer: Option<AnyElement>,
}

/// The window's slots, laid out where they go.
pub(super) struct Slots {
    top: Vec<AnyElement>,
    cells: Vec<AnyElement>,
    /// With the box they are cut to.
    prs: Option<(AnyElement, Bounds<Pixels>)>,
    footer: Option<AnyElement>,
    table: Bounds<Pixels>,
}

/// What of the window takes the mouse: all of it, for the wheel, and the
/// title bar with its buttons.
pub(super) struct Hits {
    whole: Hitbox,
    drag: Hitbox,
    buttons: [Hitbox; 3],
}

impl WindowScene {
    /// Lays the window out: where each of its parts goes. Its slots are
    /// to be painted at `alpha`.
    pub(super) fn lay(
        &mut self,
        bounds: Bounds<Pixels>,
        alpha: f32,
        window: &mut Window,
        cx: &mut App,
    ) -> Laid {
        let s = window.scale_factor();
        let dev = |v: Pixels| (f32::from(v) * s).round() as i32;
        let (at, (w, h)) = match self.stage {
            Some(r) => ((r.left, r.top), (r.width(), r.height())),
            None => ((0, 0), (dev(bounds.size.width), dev(bounds.size.height))),
        };
        let counts = match self.health {
            Some((n, _)) => count_words(n, &self.p),
            None => Vec::new(),
        };
        let health = (counts.len() == 3).then(|| {
            let cw = |i: usize| width(&counts[i].0, TINY, window);
            [cw(0), cw(1), cw(2)]
        });
        let prs = self
            .prs
            .take()
            .map(|slot| measure(slot, w, s, alpha, window, cx));
        let footer = self
            .footer
            .take()
            .map(|slot| measure(slot, w, s, alpha, window, cx));
        // Each column's header, as tall as what it says at a glance.
        let inner = place::column(
            Rect::new(0, 0, place::px(place::COLUMN, s), i32::MAX / 2),
            &HeadSpec::default(),
            s,
        )
        .title
        .width();
        let mut glances = Vec::new();
        let specs: Vec<CellSpec> = self
            .cells
            .iter_mut()
            .map(|cell| match cell {
                CellPart::Spine(..) => CellSpec::Spine,
                CellPart::Column(None) => CellSpec::Column(HeadSpec::default()),
                CellPart::Column(Some(part)) => {
                    let glance = part
                        .glance
                        .take()
                        .map(|slot| measure(slot, inner, s, alpha, window, cx));
                    let tall = glance.as_ref().map(|(_, tall)| *tall);
                    glances.push(glance.map(|(el, _)| el));
                    crate::repo_marks::want(&part.repo, HEAD_ICON, window, cx);
                    CellSpec::Column(HeadSpec {
                        checkout: width(&part.checkout, HEAD_LINE, window),
                        status: width(&part.status, HEAD_LINE, window),
                        glance: tall,
                    })
                }
            })
            .collect();
        let wanted = dev(-self.scroll.scroll.offset().x);
        let layout = place::layout(&place::Spec {
            scale: s,
            size: (w, h),
            health,
            day: self.day.as_ref().map(|day| day.room(window)),
            digest: self.digest.0,
            refresh: width(&self.refresh_words, SMALL, window),
            cells: specs,
            scroll: wanted,
            ruler: self.ruler.0,
            prs: prs.as_ref().map(|(_, tall)| *tall),
            footer: footer.as_ref().map_or(0, |(_, tall)| *tall),
        });
        // Scrolled past its end (the window grew, a section folded): back
        // to it. The window's own doing: a flip only draws it.
        if layout.scroll != wanted && self.stage.is_none() {
            self.scroll
                .scroll
                .set_offset(point(px(-(layout.scroll as f32) / s), px(0.0)));
        }
        if let Some(i) = self.reveal {
            self.show(i, &layout, s, window);
        }
        Laid {
            layout,
            at,
            counts,
            glances,
            prs: prs.map(|(el, _)| el),
            footer: footer.map(|(el, _)| el),
        }
    }

    /// Scrolls the table, gliding, to the cell `i`.
    fn show(&self, i: usize, layout: &place::Layout, s: f32, window: &Window) {
        let left = layout.table.left;
        let at = (layout.cells[i].left - left, layout.cells[i].right - left);
        if let Some(to) = glance::into_sight(layout.scroll, at, layout.table.width()) {
            let max = layout.max_scroll as f32 / s;
            self.scroll.glide_to(to as f32 / s, max, window);
        }
    }

    /// Everything the window paints itself, device px from the corner of
    /// the window that draws it, in the order it is painted. In a flip,
    /// with the sheet, rim and shadow Windows gives its own window.
    /// `lit` is how lit and how pressed each of the title bar's buttons is.
    pub(super) fn picture(&self, laid: &Laid, s: f32, lit: [(f32, f32); 3]) -> Picture {
        let p = self.p;
        let l = &laid.layout;
        let at = laid.at;
        let sh = |r: Rect| Rect::new(r.left + at.0, r.top + at.1, r.right + at.0, r.bottom + at.1);
        let own = Key::Own;
        let mut parts = Vec::new();
        let whole = Rect::new(0, 0, l.size.0, l.size.1);

        // Its ground: its own in its window, the sheet's in a flip.
        let staged = self.stage.is_some();
        let shaped = staged && !self.maximized;
        let rim_px = if shaped {
            rim_width(s).round() as i32
        } else {
            0
        };
        let radius = if shaped { RADIUS } else { 0.0 };
        let inner = (radius - rim_px as f32 / s).max(0.0);
        if !staged {
            parts.push(Part::fill(own.clone(), whole, p.bg));
        }

        self.caption_parts(&l.caption, at, (s, inner), lit, &mut parts);
        self.header_parts(laid, s, &mut parts);

        // The table.
        parts.push(Part::fill(Key::Body, sh(l.table), p.surface));
        let line = place::px(1.0, s).max(1);
        for ((cell, r), c) in self.cells.iter().zip(&l.cells).zip(&l.columns) {
            match (cell, c) {
                (CellPart::Spine(section, color, _), _) => {
                    parts.push(
                        Part::fill(Key::Tint(*section), sh(*r), section_tint(*color)).clipped(),
                    );
                    let edge = Rect::new(r.right - line, r.top, r.right, r.bottom);
                    parts.push(Part::fill(own.clone(), sh(edge), p.border).clipped());
                }
                (CellPart::Column(Some(part)), Some(c)) => {
                    self.column_parts(part, c, l, (at, s), &mut parts);
                }
                _ => {}
            }
        }
        Picture {
            sheet: staged.then(|| Sheet {
                frame: sh(whole.outset(rim_px)),
                radius,
                rim: rim_px,
                rim_color: rim(self.p.dark),
                bg: p.bg,
                shadow: if shaped { 1.0 } else { 0.0 },
            }),
            body: sh(l.table),
            parts,
        }
    }

    /// The title bar: its ground, the button under the mouse lit, its
    /// icon, title and buttons' glyphs.
    fn caption_parts(
        &self,
        cap: &place::Caption,
        at: (i32, i32),
        (s, inner): (f32, f32),
        lit: [(f32, f32); 3],
        parts: &mut Vec<Part>,
    ) {
        let p = self.p;
        let own = Key::Own;
        let sh = |r: Rect| Rect::new(r.left + at.0, r.top + at.1, r.right + at.0, r.bottom + at.1);
        parts.push(
            Part::fill(Key::Caption, sh(cap.rect), title_bar(self.p.dark))
                .radii([inner, inner, 0.0, 0.0]),
        );
        let glyphs = [
            "\u{e921}",
            if self.maximized {
                "\u{e923}"
            } else {
                "\u{e922}"
            },
            "\u{e8bb}",
        ];
        let mut glyph_parts = Vec::new();
        for (i, (glyph, r)) in glyphs.into_iter().zip(cap.buttons).enumerate() {
            let (hover, press) = lit[i];
            let close = i == 2;
            if hover > 0.0 {
                let (over, pressed): (Hsla, Hsla) = match (close, p.dark) {
                    (true, _) => (gpui::rgb(CLOSE_HOVER).into(), gpui::rgb(CLOSE_PRESS).into()),
                    (_, true) => (gpui::white().opacity(0.06), gpui::white().opacity(0.12)),
                    (_, false) => (gpui::black().opacity(0.04), gpui::black().opacity(0.09)),
                };
                let wash = lerp_color(over, pressed, press).opacity(hover);
                parts.push(Part::fill(own.clone(), sh(r), wash));
            }
            let color = match close {
                true => lerp_color(p.text, gpui::white(), hover),
                false => p.text,
            };
            glyph_parts.push(
                Part::words(
                    own.clone(),
                    sh(centred(r, CAPTION_GLYPH, s)),
                    glyph,
                    Look::new(CAPTION_GLYPH, color).family(self.font),
                )
                .centred(),
            );
        }
        parts.push(Part::new(own.clone(), sh(cap.icon), What::AppIcon));
        parts.push(Part::words(
            own.clone(),
            sh(cap.title),
            "gitstat",
            Look::new(TINY, p.text),
        ));
        parts.extend(glyph_parts);
    }

    /// The top bar: the titles, the health bar and its counts, and the
    /// buttons.
    fn header_parts(&self, laid: &Laid, s: f32, parts: &mut Vec<Part>) {
        let p = self.p;
        let own = Key::Own;
        let at = laid.at;
        let sh = |r: Rect| Rect::new(r.left + at.0, r.top + at.1, r.right + at.0, r.bottom + at.1);
        let h = &laid.layout.header;
        parts.push(Part::words(
            Key::Headline,
            sh(h.headline),
            self.headline.clone(),
            Look::new(HEADLINE, self.headline_color).bold(),
        ));
        parts.push(Part::words(
            Key::Subline,
            sh(h.subline),
            self.subline.clone(),
            Look::new(TINY, p.muted),
        ));
        if let (Some(bar), Some((counts, checking))) = (h.bar, self.health) {
            parts.push(Part::new(
                Key::Health,
                sh(bar),
                What::Health {
                    counts,
                    colors: [p.green, p.amber, p.red],
                    track: p.hover,
                    checking,
                    shown: self.shares,
                },
            ));
            for (i, ((t, color), r)) in laid.counts.iter().zip(h.counts).enumerate() {
                parts.push(Part::words(
                    Key::Count(i as u8),
                    sh(r),
                    t.clone(),
                    Look::new(TINY, *color),
                ));
            }
        }
        if let (Some(day), Some(at)) = (&self.day, &h.day) {
            parts.extend(day.parts(at, sh));
        }
        if self.chrono_on {
            parts.push(Part::fill(own.clone(), sh(h.chrono), p.hover).radii([6.0; 4]));
        }
        parts.push(
            Part::words(
                own.clone(),
                sh(centred(h.chrono, GLYPH, s)),
                HISTORY,
                Look {
                    family: Some(self.font),
                    ..Look::new(GLYPH, if self.chrono_on { p.text } else { p.muted })
                },
            )
            .centred(),
        );
        let dim = |c: Hsla| if self.checking { c.opacity(0.6) } else { c };
        parts.push(Part::fill(own.clone(), sh(h.refresh), dim(p.button)).radii([6.0; 4]));
        parts.push(
            Part::words(
                Key::Settings,
                sh(centred(h.settings, GLYPH, s)),
                GEAR,
                Look {
                    family: Some(self.font),
                    ..Look::new(GLYPH, p.text)
                },
            )
            .centred(),
        );
        parts.push(Part::words(
            own.clone(),
            sh(h.refresh_words),
            self.refresh_words.clone(),
            Look::new(SMALL, dim(p.button_text)),
        ));
        parts.push(Part::fill(Key::HeaderLine, sh(h.line), p.border));
    }

    /// A repo's column: the lines between its rows, its edges, and its
    /// header's icon and words.
    fn column_parts(
        &self,
        part: &ColumnPart,
        c: &place::Column,
        l: &place::Layout,
        (at, s): ((i32, i32), f32),
        parts: &mut Vec<Part>,
    ) {
        let p = self.p;
        let own = Key::Own;
        let line = place::px(1.0, s).max(1);
        let sh = |r: Rect| Rect::new(r.left + at.0, r.top + at.1, r.right + at.0, r.bottom + at.1);
        let path = &part.repo.path;
        if let Some(ys) = &part.lines {
            let tall = c.body.height() as f32 / s;
            // Laid out in time, the body is lifted behind its
            // header ([`Self::slots`]).
            let lift = (c.body.top - l.table.top) as f32 / s * part.time;
            let ys: Vec<f32> = ys.iter().map(|y| y - lift).collect();
            for y in crate::timeline::row_lines(&ys, tall, s) {
                let r = Rect::new(
                    c.body.left,
                    c.body.top + y,
                    c.body.right,
                    c.body.top + y + line,
                );
                parts.push(Part::fill(own.clone(), sh(r), p.border).clipped());
            }
        }
        parts.push(Part::fill(own.clone(), sh(c.line), p.border).clipped());
        parts.push(Part::fill(own.clone(), sh(c.edge), p.border).clipped());
        parts.push(
            Part::new(
                Key::Icon(path.clone()),
                sh(c.icon),
                What::Icon {
                    status: part.repo.clone(),
                    side: HEAD_ICON,
                    dot: part.color,
                    ends: None,
                },
            )
            .clipped(),
        );
        parts.push(
            Part::words(
                Key::Name(path.clone()),
                sh(c.name),
                part.repo.name.clone(),
                Look::new(HEAD_NAME, p.text).bold(),
            )
            .clipped(),
        );
        parts.push(
            Part::words(
                Key::Checkout(path.clone()),
                sh(c.checkout),
                part.checkout.clone(),
                Look::new(HEAD_LINE, p.text),
            )
            .clipped(),
        );
        parts.push(
            Part::words(
                Key::Status(path.clone()),
                sh(c.status),
                part.status.clone(),
                Look::new(HEAD_LINE, part.color),
            )
            .clipped(),
        );
    }

    /// Where each shown repo's tree is drawn: its column's body, device
    /// px from the corner of the window that draws it.
    pub(super) fn bodies(&self, laid: &Laid) -> Vec<(PathBuf, Rect)> {
        let at = laid.at;
        self.cells
            .iter()
            .zip(&laid.layout.columns)
            .filter_map(|(cell, c)| match (cell, c) {
                (CellPart::Column(Some(part)), Some(c)) => {
                    let r = c.body;
                    Some((
                        part.repo.path.clone(),
                        Rect::new(r.left + at.0, r.top + at.1, r.right + at.0, r.bottom + at.1),
                    ))
                }
                _ => None,
            })
            .collect()
    }

    /// Lays the slots out where they go, to be painted at `alpha` of
    /// their strength.
    pub(super) fn slots(
        &mut self,
        laid: &mut Laid,
        alpha: f32,
        window: &mut Window,
        cx: &mut App,
    ) -> Slots {
        let s = window.scale_factor();
        let (layout, at) = (&laid.layout, laid.at);
        // The top bar's.
        let mut top = Vec::new();
        if let Some(slot) = self.chrono.take() {
            top.push(put(slot, layout.header.chrono, at, s, alpha, window, cx));
        }
        if let Some(slot) = self.settings.take() {
            top.push(put(slot, layout.header.settings, at, s, alpha, window, cx));
        }
        if let (Some(day), Some(place)) = (&self.day, &layout.header.day) {
            top.push(put(
                day.slot(place, s),
                place.strip,
                at,
                s,
                alpha,
                window,
                cx,
            ));
        }
        if let (Some(slot), Some(r)) = (self.digest.1.take(), layout.digest) {
            top.push(put(slot, r, at, s, alpha, window, cx));
        }
        if let (Some(slot), Some(r)) = (self.ruler.1.take(), layout.ruler) {
            top.push(put(slot, r, at, s, alpha, window, cx));
        }
        if let Some(slot) = self.refresh.take() {
            top.push(put(slot, layout.header.refresh, at, s, alpha, window, cx));
        }

        // The table's, cut to the table; or what shows in its place.
        let table = paint::bounds(layout.table, at, s);
        let mut cells = Vec::new();
        let mut glances = std::mem::take(&mut laid.glances).into_iter();
        let (left, right) = (0, layout.size.0);
        window.with_content_mask(Some(ContentMask { bounds: table }), |window| {
            if let Some(slot) = self.body.take() {
                cells.push(put(slot, layout.table, at, s, alpha, window, cx));
                return;
            }
            let in_sight = |r: &Rect| r.right > left && r.left < right;
            for ((cell, r), column) in self
                .cells
                .iter_mut()
                .zip(&layout.cells)
                .zip(&layout.columns)
            {
                match (cell, column) {
                    (CellPart::Spine(_, _, slot), _) => {
                        if let Some(slot) = slot.take()
                            && in_sight(r)
                        {
                            cells.push(put(slot, *r, at, s, alpha, window, cx));
                        }
                    }
                    (CellPart::Column(Some(part)), Some(c)) => {
                        // A flip lays every column out; the table cuts
                        // off the ones out of sight.
                        let glance = glances.next().flatten();
                        if !in_sight(r) {
                            continue;
                        }
                        if let Some(slot) = part.body.take() {
                            // Laid out in time, its rows are placed from
                            // the table's top, where the ruler's time
                            // starts: the body is lifted that far behind
                            // its header, which cuts it off, and on the
                            // way there, as far as it has come.
                            let slot = if part.time > 0.0 {
                                let head = (c.body.top - layout.table.top) as f32 / s;
                                div()
                                    .relative()
                                    .size_full()
                                    .overflow_hidden()
                                    .child(
                                        div()
                                            .absolute()
                                            .left_0()
                                            .right_0()
                                            .bottom_0()
                                            .top(px(-head * part.time))
                                            .child(slot),
                                    )
                                    .into_any_element()
                            } else {
                                slot
                            };
                            cells.push(put(slot, c.body, at, s, alpha, window, cx));
                        }
                        if let Some(slot) = part.title.take() {
                            cells.push(put(slot, c.title, at, s, alpha, window, cx));
                        }
                        if let (Some(mut el), Some(g)) = (glance, c.glance) {
                            el.prepaint_at(paint::slot_origin(g, at, s), window, cx);
                            cells.push(el);
                        }
                    }
                    _ => {}
                }
            }
        });
        // Cut to their room, which a short window has less of than they
        // are tall: they never cover the bottom bar.
        let prs = laid.prs.take().zip(layout.prs).map(|(mut el, r)| {
            let bounds = paint::bounds(r, at, s);
            window.with_content_mask(Some(ContentMask { bounds }), |window| {
                el.prepaint_at(paint::slot_origin(r, at, s), window, cx);
            });
            (el, bounds)
        });
        let footer = laid.footer.take().map(|mut el| {
            el.prepaint_at(paint::slot_origin(layout.footer, at, s), window, cx);
            el
        });
        Slots {
            top,
            cells,
            prs,
            footer,
            table,
        }
    }

    pub(super) fn paint_slots(slots: &mut Slots, window: &mut Window, cx: &mut App) {
        window.with_content_mask(
            Some(ContentMask {
                bounds: slots.table,
            }),
            |window| {
                for slot in &mut slots.cells {
                    slot.paint(window, cx);
                }
            },
        );
        for slot in &mut slots.top {
            slot.paint(window, cx);
        }
        if let Some((prs, bounds)) = &mut slots.prs {
            window.with_content_mask(Some(ContentMask { bounds: *bounds }), |window| {
                prs.paint(window, cx);
            });
        }
        if let Some(footer) = &mut slots.footer {
            footer.paint(window, cx);
        }
    }
}

impl IntoElement for WindowScene {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

impl Element for WindowScene {
    type RequestLayoutState = ();
    type PrepaintState = Option<(Laid, Slots, Hits)>;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let mut style = Style::default();
        style.size.width = relative(1.0).into();
        style.size.height = relative(1.0).into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let s = window.scale_factor();
        let mut laid = self.lay(bounds, 1.0, window, cx);
        // The whole window takes the wheel; over it, the title bar: the
        // bar drags the window, its buttons are Windows' own three.
        let whole = window.insert_hitbox(bounds, HitboxBehavior::Normal);
        let grip = if self.maximized {
            0
        } else {
            place::px(TOP_GRIP, s)
        };
        let under_grip =
            |r: Rect| Rect::new(r.left, r.top + grip, r.right, r.bottom.max(r.top + grip));
        let cap = &laid.layout.caption;
        // Over the rest: a press on the bar must reach Windows. The view's
        // root takes focus on a press anywhere under it and marks the
        // press handled, and GPUI then leaves a press on a button or the
        // bar to nobody: maximise and close did nothing.
        let drag = window.insert_hitbox(
            paint::bounds(under_grip(cap.rect), laid.at, s),
            HitboxBehavior::BlockMouse,
        );
        let buttons = cap.buttons.map(|r| {
            window.insert_hitbox(
                paint::bounds(under_grip(r), laid.at, s),
                HitboxBehavior::BlockMouse,
            )
        });
        let slots = self.slots(&mut laid, 1.0, window, cx);
        Some((
            laid,
            slots,
            Hits {
                whole,
                drag,
                buttons,
            },
        ))
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        state: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let Some((laid, slots, hits)) = state else {
            return;
        };
        let s = window.scale_factor();
        let l = &laid.layout;
        // The title bar's buttons light as every other does.
        let (now, washes) = (motion::now(), crate::flip::washes(window, cx));
        let mut lit = UNLIT;
        for ((hitbox, glow), lit) in hits.buttons.iter().zip(&self.caption).zip(&mut lit) {
            let over = hitbox.is_hovered(window);
            let (hover, press, moving) = glow.borrow_mut().drawn(over, washes, now);
            *lit = (hover, press);
            if moving {
                window.request_animation_frame();
            }
            match washes {
                Washes::Live => motion::react(hitbox, over, glow, window),
                Washes::Released if hover > 0.0 => motion::note_wash(),
                Washes::Released | Washes::Held => {}
            }
        }
        let picture = self.picture(laid, s, lit);
        // The ground and the fills; over them the slots; over those the
        // words and pictures.
        picture.paint_under(window, cx);

        // The title bar. Windows asks which of its parts the mouse is on:
        // the three buttons first, then the bar that drags the window.
        for (area, hitbox) in [
            WindowControlArea::Min,
            WindowControlArea::Max,
            WindowControlArea::Close,
        ]
        .into_iter()
        .zip(&hits.buttons)
        {
            window.insert_window_control_hitbox(area, hitbox.clone());
        }
        window.insert_window_control_hitbox(WindowControlArea::Drag, hits.drag.clone());
        for hitbox in &hits.buttons {
            // GPUI keeps the mouse where it last was when it leaves the
            // window, and the button lit: tell it where the mouse is now.
            let over = hitbox.clone();
            window.on_mouse_event(move |_: &MouseExitEvent, _, window, _| {
                if over.is_hovered(window)
                    && let Some(h) = crate::win::hwnd(window)
                    && let Some(frame) = crate::win::window_rect(h)
                {
                    // Only once it is off the window altogether: over
                    // the button it has left the window's inside alone.
                    let (x, y) = crate::win::cursor_pos();
                    if !(frame.left..frame.right).contains(&x)
                        || !(frame.top..frame.bottom).contains(&y)
                    {
                        crate::win::tell_mouse(h, x, y);
                    }
                }
            });
        }

        // The wheel anywhere scrolls the table sideways, unless what is
        // under the mouse takes it first (a column's commits, the pull
        // requests): registered before the slots paint, it comes last.
        let (scroll, whole, max) = (
            self.scroll.clone(),
            hits.whole.clone(),
            px(l.max_scroll as f32 / s),
        );
        let prs_bounds = l.prs.map(|r| paint::bounds(r, laid.at, s));
        window.on_mouse_event(move |e: &ScrollWheelEvent, phase, window, cx| {
            if phase != DispatchPhase::Bubble
                || !whole.should_handle_scroll(window)
                || prs_bounds.is_some_and(|r| r.contains(&e.position))
                || crate::flip::running(cx)
            {
                return;
            }
            let d = e.delta.pixel_delta(window.line_height());
            let dx = if d.x.abs() > d.y.abs() { d.x } else { d.y };
            if scroll.turned(dx, max, e, window) {
                cx.stop_propagation();
            }
        });
        // A press on a column that moves drags the table: sideways here,
        // the columns up and down in the timelines. Let go unmoved, it was
        // a click on the row.
        if let Some(t) = cx
            .try_global::<crate::view::Ui>()
            .map(|ui| ui.timelines.clone())
        {
            let (scroll, max) = (self.scroll.clone(), px(l.max_scroll as f32 / s));
            let moved = t.clone();
            window.on_mouse_event(move |e: &MouseMoveEvent, phase, window, cx| {
                if phase != DispatchPhase::Bubble {
                    return;
                }
                if e.pressed_button != Some(MouseButton::Left) {
                    // The button went up off the window.
                    moved.update(cx, |t, _| t.forget_press());
                    return;
                }
                let Some(dx) = moved.update(cx, |t, cx| t.drag(e.position, cx)) else {
                    return;
                };
                scroll.dragged(px(dx), max, window);
            });
            // Let go, the table and the columns carry on, until the next
            // press anywhere.
            let (scroll, stopper) = (self.scroll.clone(), t.clone());
            let rolling = scroll.clone();
            window.on_mouse_event(move |_: &MouseDownEvent, phase, _, cx| {
                if phase == DispatchPhase::Capture {
                    rolling.pressed();
                    stopper.update(cx, |t, cx| t.stop_coasting(cx));
                }
            });
            window.on_mouse_event(move |e: &MouseUpEvent, phase, window, cx| {
                if phase == DispatchPhase::Bubble
                    && e.button == MouseButton::Left
                    && let Some(speed) = t.update(cx, |t, cx| t.release(cx))
                {
                    scroll.let_go(speed, max, window);
                }
            });
        }
        // A double click on the health bar takes every column back to its
        // newest commits.
        if let Some(bar) = laid.layout.header.bar.map(|r| paint::bounds(r, laid.at, s)) {
            let whole = hits.whole.clone();
            window.on_mouse_event(move |e: &MouseDownEvent, phase, window, cx| {
                if phase != DispatchPhase::Bubble
                    || e.button != MouseButton::Left
                    || e.click_count != 2
                    || !bar.contains(&e.position)
                    || !whole.is_hovered(window)
                {
                    return;
                }
                if let Some(t) = cx
                    .try_global::<crate::view::Ui>()
                    .map(|ui| ui.timelines.clone())
                {
                    t.update(cx, |t, cx| t.columns_home(cx));
                }
            });
        }
        Self::paint_slots(slots, window, cx);
        picture.paint_over(window, cx);
        crate::flip::painted();
        crate::flip::window_drew();
    }
}

/// The window's bottom bar: what a click and the wheel do, or what the
/// repo list left out, and the way to the settings file.
fn footer(state: &AppState, p: &Palette) -> AnyElement {
    let config_file = state.config_file.clone();
    let text_color = p.text;
    let capped = state
        .capped
        .as_ref()
        .map(|c| format!("Repo list incomplete: {c}"));
    let amber = capped.is_some();
    let words = capped.unwrap_or_else(|| {
        match state.config.repo_click {
            crate::config::RepoClick::Folder => {
                "Click a repo's name to open its folder. Wheel over the commits scrolls them, \
                 anywhere else the table."
            }
            crate::config::RepoClick::Github => {
                "Click a repo's name to open it on GitHub. Wheel over the commits scrolls them, \
                 anywhere else the table."
            }
        }
        .into()
    });
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap_3()
        .px_4()
        .py_2()
        .border_t_1()
        .border_color(p.border)
        .text_xs()
        .text_color(p.muted)
        .child(
            div()
                .min_w_0()
                .truncate()
                .when(amber, |d| d.text_color(p.amber))
                .child(text(words)),
        )
        .child(
            div()
                .id("config")
                .flex_none()
                .cursor_pointer()
                .hover(move |s| s.text_color(text_color))
                .child(text("Edit config.json"))
                .on_click(move |_, _, cx| cx.open_with_system(&config_file)),
        )
        .into_any_element()
}

/// The cell of the repo that a click asked for. What is in flight lies under
/// the table, always in sight.
fn revealed(all: &[Cell]) -> Option<usize> {
    match glance::take_reveal(Mode::Window)? {
        glance::Reveal::Repo(path) => cell_of(all, &path),
        glance::Reveal::Flight => None,
    }
}

impl StatusView {
    /// The big window as the scene draws it: in its own window, or, for
    /// a flip, `staged` in the panel's.
    pub(super) fn window_scene(
        &mut self,
        staged: Option<Staged>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> WindowScene {
        let p = Palette::for_appearance(window.appearance());
        let s = window.scale_factor();
        let timelines = self.timelines.clone();
        // A strip's label asked for its repo's column: the window's own
        // to bring into sight, as it first draws.
        let focus = self
            .timelines
            .as_ref()
            .filter(|_| staged.is_none())
            .and_then(|t| t.update(cx, |t, _| t.take_focus()));
        // A flip draws the table where the window itself has it.
        let table = match staged {
            Some(_) => super::SCROLLS
                .with(|s| s.borrow().get(false))
                .unwrap_or_else(|| self.table.clone()),
            None => self.table.clone(),
        };
        let state = self.state.clone();
        let state = state.read(cx);
        let sweeping = state.sweeping;
        let (headline, headline_color, subline) = titles(state, &p);
        let health = (state.has_result && !state.statuses.is_empty())
            .then(|| (tone_counts(&state.statuses), sweeping));

        let live = staged.is_none();
        let shares = health
            .filter(|_| live)
            .and_then(|(counts, _)| self.shares.at(counts, crate::motion::now()));
        if live {
            super::note_settling(Mode::Window, shares.is_some() || glance::moving());
        }
        if shares.is_some() {
            window.request_animation_frame();
        }
        // In a flip, the flip draws the trees.
        let tree = if live { TreeBy::Itself } else { TreeBy::Flip };
        let settings = live.then(|| {
            hit("settings", true, p.wash(BUTTON_RADIUS))
                .on_click(|_, _, cx| crate::settings::show(cx))
                .into_any_element()
        });
        // The table laid out in time: its button, and its ruler (none in
        // a flip, which starts and ends with it in rows).
        let chrono_on = timelines
            .as_ref()
            .is_some_and(|t| t.read(cx).table_chosen());
        let chrono_slot = live.then(|| timelines.clone()).flatten().map(|t| {
            hit("table-time", true, p.wash(BUTTON_RADIUS))
                .on_click(move |_, _, cx| t.update(cx, |t, cx| t.toggle_table(cx)))
                .into_any_element()
        });
        let ruler = match &timelines {
            Some(t) if live => Timelines::table_ruler(t, &p, cx),
            _ => (0.0, None),
        };
        // It lies on the button's own colour.
        let lighter = LitLook {
            hover: gpui::white().opacity(0.1),
            press: gpui::black().opacity(0.12),
            radii: gpui::Corners::all(px(BUTTON_RADIUS)),
        };
        let refresh_slot = live.then(|| {
            hit("refresh", !sweeping, lighter)
                .on_click(move |_, _, cx| {
                    if !sweeping {
                        refresh(cx);
                    }
                })
                .into_any_element()
        });

        // Each section's spine, then its repos' columns unless folded;
        // the GitHub repos with no clone come last. Only the cells in
        // sight are built: scrolling draws the view again.
        let no_local = state.has_result && state.statuses.is_empty() && state.problem().is_none();
        let empty = no_local && state.remote_statuses.is_empty();
        let mut cells = Vec::new();
        let mut body = None;
        let mut reveal = None;
        match &timelines {
            Some(t) if !empty => {
                let all = table_cells(state);
                // Told here, where the columns out of sight are known too.
                reveal = live.then(|| revealed(&all)).flatten();
                let categories = state.config.categories();
                let kinds: Vec<CellSpec> = all
                    .iter()
                    .map(|c| match c {
                        Cell::Spine(..) => CellSpec::Spine,
                        Cell::Repo(_) => CellSpec::Column(HeadSpec::default()),
                    })
                    .collect();
                let edges = place::cell_edges(&kinds, s);
                let view = match staged {
                    Some(staged) => staged.rect.width(),
                    None => (f32::from(window.viewport_size().width) * s).round() as i32,
                } - place::px(ruler.0, s);
                let max = (edges.last().copied().unwrap_or(0) - view).max(0);
                let mut scroll = (-f32::from(table.scroll.offset().x) * s).round() as i32;
                // The asked-for column, wholly in sight.
                if let Some(i) = focus.as_deref().and_then(|f| cell_of(&all, f)) {
                    table.stop();
                    scroll = scroll.max(edges[i + 1] - view).min(edges[i]);
                }
                let scroll = scroll.clamp(0, max);
                if live {
                    table
                        .scroll
                        .set_offset(point(px(-(scroll as f32) / s), px(0.0)));
                }
                for (i, cell) in all.iter().enumerate() {
                    // A flip builds them all: the repos out of sight turn
                    // and travel to their own places with the rest, and
                    // the table cuts them off there. Their bodies show
                    // only at the end, and only in sight.
                    let in_sight = edges[i + 1] > scroll && edges[i] < scroll + view;
                    let seen = staged.is_some() || in_sight;
                    let body = staged.is_none_or(|staged| staged.shows) && in_sight;
                    cells.push(match *cell {
                        Cell::Spine(section, n, chips) => {
                            let color = section_color(section, &categories, &p);
                            CellPart::Spine(
                                section,
                                color,
                                seen.then(|| {
                                    let words = section_text(section, &categories, n, chips);
                                    spine(section, color, words, folded(state, section), &p)
                                }),
                            )
                        }
                        Cell::Repo(repo) => CellPart::Column(seen.then(|| {
                            let c =
                                Timelines::column(t, i, repo, &p, body.then_some(tree), window, cx);
                            Box::new(ColumnPart {
                                repo: Arc::new(repo.clone()),
                                color: repo_color(repo, state, &p),
                                checkout: c.checkout,
                                status: c.status,
                                lines: c.lines,
                                title: live.then_some(c.title),
                                glance: c.glance,
                                body: c.body,
                                time: c.time,
                            })
                        })),
                    });
                }
            }
            _ => {
                // Without timelines (never, once the app is up) a plain
                // list; with no repo at all, why.
                let rows: Vec<AnyElement> = if timelines.is_none() {
                    state
                        .statuses
                        .iter()
                        .map(|st| repo_row(st, &p, Mode::Window, cx))
                        .collect()
                } else {
                    Vec::new()
                };
                let why = match state.config.depth() {
                    1 => "No git repos directly inside this folder. Set \"path\" or \"depth\" in \
                          config.json."
                        .to_string(),
                    depth => format!(
                        "No git repos in this folder, down to {depth} levels below it. Set \
                         \"path\" or \"depth\" in config.json."
                    ),
                };
                body = Some(
                    div()
                        .id("repos")
                        .flex()
                        .flex_col()
                        .size_full()
                        .overflow_y_scroll()
                        .track_scroll(&self.list.scroll)
                        .children(rows)
                        .when(no_local, |list| {
                            list.child(div().p_4().text_sm().text_color(p.muted).child(text(why)))
                        })
                        .into_any_element(),
                );
            }
        }

        WindowScene {
            p,
            maximized: match staged {
                Some(staged) => staged.maximized,
                None => window.is_maximized(),
            },
            font: caption_font(cx),
            headline,
            headline_color,
            subline: subline.into(),
            health,
            day: day::part(state, &p, window),
            shares,
            chrono: chrono_slot,
            chrono_on,
            settings,
            refresh: refresh_slot,
            refresh_words: if sweeping {
                "Checking…"
            } else {
                "Refresh now"
            }
            .into(),
            checking: sweeping,
            cells,
            ruler,
            digest: digest::part(state, live, &p, window, cx),
            body,
            prs: flight::block(state, (Mode::Window, live), &p, window, cx),
            footer: Some(footer(state, &p)),
            caption: self.caption.clone(),
            scroll: table,
            reveal,
            stage: staged.map(|staged| staged.rect),
        }
    }

    /// The big window: one element that draws it, under the root that
    /// takes its keys.
    pub(super) fn render_window(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = Palette::for_appearance(window.appearance());
        let filter_state = self.state.clone();
        let esc_timelines = self.timelines.clone();
        let scene = self.window_scene(None, window, cx);
        div()
            .id("root")
            // Digits of one width, so counts and ⬆⬇ numbers line up.
            .map(|mut d| {
                d.text_style()
                    .get_or_insert_with(Default::default)
                    .font_features = Some(gpui::FontFeatures(std::sync::Arc::new(vec![(
                    "tnum".to_string(),
                    1,
                )])));
                d
            })
            .track_focus(&self.focus)
            .key_context("StatusView")
            .on_key_down(move |event, window, cx| {
                if filter_key(&filter_state, event, Mode::Window, window, cx) {
                    cx.stop_propagation();
                    return;
                }
                if event.keystroke.key == "escape" {
                    if glance::unfold_digest(None, cx) {
                        window.refresh();
                        return;
                    }
                    // Esc first closes the table's levels, one a press.
                    let level = esc_timelines
                        .as_ref()
                        .is_some_and(|t| t.update(cx, |t, cx| t.escape_table(cx)));
                    if !level && !crate::flip::flip_back(window, cx) {
                        window.remove_window();
                    }
                }
            })
            .size_full()
            .text_color(p.text)
            .child(scene)
            .children(
                self.timelines
                    .as_ref()
                    .and_then(|t| t.read(cx).hover_card(&p, crate::win::hwnd(window), cx)),
            )
            .into_any_element()
    }
}
