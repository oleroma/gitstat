//! The panel, drawn from the scene.
//!
//! `scene::panel` says where each part goes, in whole device px from the
//! panel's corner; this paints them there, wherever in its window the
//! panel is now (`panel::sheet`): at rest, or part way through its slide.
//! What it paints itself (its sheet, the words, icons, bars and washes)
//! it first lists as a picture (`scene::parts`) and then paints from that
//! list: the list the flip carries to the big window's. What only the
//! mouse or the list needs (a row's tree and where its label is clicked,
//! the buttons, what is in flight, the bottom bar) are ordinary GPUI
//! elements, the slots, laid out at the device px the layout gives them
//! and painted between the picture's fills and its words.

use super::{
    Chips, Palette, StatusView, day, digest, filter_key, flight, fold, folded, glance, mode_text,
    refresh, remote_problem_row, repo_color, rim, rim_width, section_color, section_text,
    section_tint, tip, title_bar, titles, tone_counts,
};
use crate::config::Section;
use crate::git::RepoStatus;
use crate::icon::FolderState;
use crate::layout::Rect;
use crate::motion::{self, LitLook, Rolling};
use crate::panel;
use crate::scene::lists::{Frame, Go, ListMotion, RowShown, Shown};
use crate::scene::paint;
use crate::scene::panel::{self as place, HEADLINE, MARK, SMALL, TINY, line_height};
use crate::scene::parts::{Key, Part, Picture, Sheet, What};
use crate::scene::text::{self, Look, text};
use crate::state::AppState;
use crate::timeline::{StripIn, Timelines, TreeBy};
use crate::win;
use gpui::{
    AnyElement, App, AvailableSpace, Bounds, ContentMask, Context, DispatchPhase, Element,
    ElementId, GlobalElementId, Hitbox, HitboxBehavior, Hsla, InspectorElementId, IntoElement,
    LayoutId, ParentElement, Pixels, ScrollWheelEvent, SharedString, Style, Styled, Window, div,
    point, prelude::*, px, relative, size,
};
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;

/// A button on the top bar.
struct Button {
    key: Key,
    glyph: SharedString,
    /// The glyph's font, when not the window's own.
    family: Option<&'static str>,
    /// How far it is turned, of a whole turn: 0 is as it is written.
    turned: f32,
    slot: Option<AnyElement>,
}

/// A section: its heading and, unless folded, its rows.
struct SectionPart {
    section: Section,
    count: usize,
    open: bool,
    color: Hsla,
    words: SharedString,
    slot: Option<AnyElement>,
    rows: Vec<RowPart>,
}

/// The words of how much is in flight, and what takes their clicks.
type Flying = ([(SharedString, Hsla); 2], Option<AnyElement>);

/// Makes a row's tree and its label's hit area.
type BuildStrip = Box<dyn FnOnce(&App) -> (AnyElement, AnyElement)>;

/// A repo's row.
struct RowPart {
    repo: Arc<RepoStatus>,
    color: Hsla,
    /// Its default branch's checks fail.
    red: bool,
    /// Since when it is being checked.
    checking: Option<Instant>,
    checkout: SharedString,
    status: SharedString,
    /// Makes its tree and where the mouse finds its label, once the list
    /// is laid out and the row is in sight.
    strip: Option<BuildStrip>,
    /// Logical px its chronology's ruler takes above its tree, and its
    /// cards below it.
    ruler: f32,
    below: f32,
}

/// The panel as one element, as big as its window: it draws itself where
/// in that window it is to be.
pub(super) struct PanelScene {
    p: Palette,
    headline: SharedString,
    headline_color: Hsla,
    subline: SharedString,
    /// The health bar's counts, and whether a check runs.
    health: Option<([usize; 3], bool)>,
    day: Option<day::DayPart>,
    /// Its edges, on their way to other counts.
    shares: Option<[f32; 2]>,
    /// What moves by itself in the list, and what filters it.
    lists: Rc<RefCell<ListMotion>>,
    filter: String,
    /// The panel draws itself: not a flip.
    live: bool,
    buttons: Vec<Button>,
    sections: Vec<SectionPart>,
    tail: Vec<AnyElement>,
    /// Which of the tail is what is in flight; how many of that need you
    /// and are worked on, in words, and where a click takes the list there.
    flight: Option<usize>,
    flying: Option<Flying>,
    footer: Option<AnyElement>,
    scroll: Rolling,
    /// Its inner edge, which a drag resizes it by, and whether that is
    /// its left one.
    edge: Option<(AnyElement, bool)>,
    /// The edge between its trees and its labels, which a drag moves.
    split: Option<AnyElement>,
    /// The time ruler under its top bar while rows are open into their
    /// chronology: how tall, logical px, and what draws it.
    ruler: (f32, Option<AnyElement>),
    /// What came in since you looked, under its top bar: the same.
    digest: (f32, Option<AnyElement>),
}

/// How strongly a row is washed in its status's colour as that changes.
const WASH: f32 = 0.16;
/// How wide the line of a row being checked is, and the keyboard's mark's,
/// logical px.
const MARK_LINE: f32 = 2.0;

/// How wide the panel's inner edge is held, logical px.
const EDGE_GRIP: f32 = 6.0;

/// The panel laid out for this frame.
pub(super) struct Laid {
    layout: place::Layout,
    /// The panel's corner in the window, device px.
    at: (i32, i32),
    /// The next frame differs: it is sliding.
    moving: bool,
    /// How the list's parts show on their way.
    shown: Shown,
    counts: Vec<(SharedString, Hsla)>,
    /// What follows the rows and the bottom bar, measured, yet to be put
    /// where they go.
    tail: Vec<AnyElement>,
    footer: Option<AnyElement>,
}

/// The panel's slots, laid out where they go: the top bar's, the list's
/// top to bottom, and the bottom bar.
pub(super) struct Slots {
    top: Vec<AnyElement>,
    listed: Vec<AnyElement>,
    /// The rows passing over the others, bottom to top.
    lifted: Vec<Vec<AnyElement>>,
    footer: Option<AnyElement>,
    list: Hitbox,
    list_bounds: Bounds<Pixels>,
}

/// `slot` in a box of its own, `r` device px from the corner at `at`,
/// laid out and ready to paint, at `alpha` of its strength.
pub(crate) fn put(
    slot: AnyElement,
    r: Rect,
    at: (i32, i32),
    s: f32,
    alpha: f32,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let b = paint::bounds(r, at, s);
    let mut el = div()
        .flex()
        .flex_col()
        .w(b.size.width)
        .h(b.size.height)
        .when(alpha < 1.0, |d| d.opacity(alpha))
        .child(slot)
        .into_any_element();
    el.prepaint_as_root(
        paint::slot_origin(r, at, s),
        size(
            AvailableSpace::Definite(b.size.width),
            AvailableSpace::Definite(b.size.height),
        ),
        window,
        cx,
    );
    el
}

/// `slot` laid out `width` device px wide, and how tall it comes out; to
/// be painted at `alpha` of its strength.
pub(super) fn measure(
    slot: AnyElement,
    width: i32,
    s: f32,
    alpha: f32,
    window: &mut Window,
    cx: &mut App,
) -> (AnyElement, i32) {
    let w = px(width as f32 / s);
    let mut el = div()
        .flex()
        .flex_col()
        .w(w)
        .when(alpha < 1.0, |d| d.opacity(alpha))
        .child(slot)
        .into_any_element();
    let laid = el.layout_as_root(
        size(AvailableSpace::Definite(w), AvailableSpace::MinContent),
        window,
        cx,
    );
    (el, (f32::from(laid.height) * s).round() as i32)
}

/// A text's width, whole device px, never narrower than it runs.
pub(super) fn width(words: &str, size: f32, window: &Window) -> i32 {
    let look = Look::new(size, gpui::black());
    (text::width(words, &look, window) * window.scale_factor()).ceil() as i32
}

fn arrow(open: bool) -> &'static str {
    if open { "▾" } else { "▸" }
}

/// A glyph's line, centred on its button.
pub(super) fn centred(r: Rect, size: f32, s: f32) -> Rect {
    let lh = place::px(line_height(size), s);
    let top = r.top + (r.height() - lh) / 2;
    Rect::new(r.left, top, r.right, top + lh)
}

/// The health bar's counts in words, each in its colour.
pub(super) fn count_words(n: [usize; 3], p: &Palette) -> Vec<(SharedString, Hsla)> {
    [
        (n[0], "✓ ", p.green),
        (n[1], "● ", p.amber),
        (n[2], "! ", p.red),
    ]
    .into_iter()
    .map(|(n, mark, color)| {
        let color = if n > 0 { color } else { p.muted.opacity(0.6) };
        (format!("{mark}{n}").into(), color)
    })
    .collect()
}

impl PanelScene {
    /// Lays the panel out: where it is in its window now, and where each
    /// of its parts goes. Its slots are to be painted at `alpha`.
    pub(super) fn lay(
        &mut self,
        bounds: Bounds<Pixels>,
        alpha: f32,
        window: &mut Window,
        cx: &mut App,
    ) -> Laid {
        let s = window.scale_factor();
        let dev = |v: Pixels| (f32::from(v) * s).round() as i32;
        // As wide and at most as tall as the panel may be; in any other
        // window (there is none), as big as this element.
        let (room_w, room_h) =
            panel::room(cx).unwrap_or((dev(bounds.size.width), dev(bounds.size.height)));

        let counts = match self.health {
            Some((n, _)) => count_words(n, &self.p),
            _ => Vec::new(),
        };
        let health = (counts.len() == 3).then(|| {
            let w = |i: usize| width(&counts[i].0, TINY, window);
            [w(0), w(1), w(2)]
        });
        let sections = self
            .sections
            .iter()
            .map(|sec| place::SectionSpec {
                section: sec.section,
                count: sec.count,
                arrow: width(arrow(sec.open), SMALL, window),
                rows: sec.open.then(|| {
                    sec.rows
                        .iter()
                        .map(|row| place::RowSpec {
                            checkout: width(&row.checkout, TINY, window),
                            status: width(&row.status, TINY, window),
                            edge: row.red || !row.repo.is_synced() && !row.repo.remote_only,
                            ruler: row.ruler,
                            below: row.below,
                        })
                        .collect()
                }),
            })
            .collect();
        let mut tail = Vec::new();
        let mut tail_heights = Vec::new();
        for slot in self.tail.drain(..) {
            let (el, h) = measure(slot, room_w, s, alpha, window, cx);
            tail.push(el);
            tail_heights.push(h);
        }
        let footer = self
            .footer
            .take()
            .map(|slot| measure(slot, room_w, s, alpha, window, cx));
        let wanted = dev(-self.scroll.scroll.offset().y);
        let mut layout = place::layout(&place::Spec {
            scale: s,
            width: room_w,
            max_height: room_h,
            health,
            day: self.day.as_ref().map(|day| day.room(window)),
            flight: self
                .flying
                .as_ref()
                .map(|(words, _)| [0, 1].map(|i| width(&words[i].0, TINY, window))),
            buttons: self.buttons.len(),
            sections,
            tail: tail_heights,
            footer: footer.as_ref().map(|(_, h)| *h),
            scroll: wanted,
            label: panel::label_width(cx),
            digest: self.digest.0,
            ruler: self.ruler.0,
        });
        // Scrolled past its end (rows went, a section folded): back to it.
        if layout.scroll != wanted {
            self.scroll
                .scroll
                .set_offset(point(px(0.0), px(-(layout.scroll as f32) / s)));
        }
        if self.live {
            self.reveal(&layout, s, window);
        }
        let frame = Frame {
            rows: self
                .sections
                .iter()
                .filter(|sec| sec.open)
                .flat_map(|sec| &sec.rows)
                .map(|r| (r.repo.path.as_path(), FolderState::of(&r.repo), r.checking))
                .collect(),
            filter: &self.filter,
            wanted,
            live: self.live,
        };
        let shown = self
            .lists
            .borrow_mut()
            .frame(&mut layout, &frame, motion::now());
        if self.live {
            let settling = shown.settling || self.shares.is_some() || glance::moving();
            super::note_settling(super::Mode::Panel, settling);
        }
        let (at, moving) = match panel::sheet(layout.size.1, window, cx) {
            Some(sheet) => (sheet.at, sheet.moving),
            None => ((dev(bounds.origin.x), dev(bounds.origin.y)), false),
        };
        // The icons its parts show, drawn by the time they are painted.
        for sec in &self.sections {
            for row in sec.rows.iter().filter(|_| sec.open) {
                crate::repo_marks::want(&row.repo, MARK, window, cx);
            }
        }
        Laid {
            layout,
            at,
            moving: moving || shown.moving,
            shown,
            counts,
            tail,
            footer: footer.map(|(el, _)| el),
        }
    }

    /// Scrolls the list, gliding, to what a click asked for.
    fn reveal(&self, layout: &place::Layout, s: f32, window: &Window) {
        let found = match glance::take_reveal(super::Mode::Panel) {
            Some(glance::Reveal::Repo(path)) => {
                let shown = self.sections.iter().filter(|sec| sec.open);
                let mut rows = shown.flat_map(|sec| &sec.rows).zip(&layout.rows);
                let row = rows.find(|(part, _)| part.repo.path == path);
                row.map(|(_, row)| row.rect)
            }
            Some(glance::Reveal::Flight) => self.flight.and_then(|i| layout.tail.get(i)).copied(),
            None => None,
        };
        let Some(r) = found else {
            return;
        };
        let top = layout.list.top;
        let at = (r.top - top, r.bottom - top);
        if let Some(to) = glance::into_sight(layout.scroll, at, layout.list.height()) {
            let max = layout.max_scroll as f32 / s;
            self.scroll.glide_to(to as f32 / s, max, window);
        }
    }

    /// Everything the panel paints itself, device px from its window's
    /// corner: its sheet, and its parts in the order they are painted.
    pub(super) fn picture(&self, laid: &Laid, s: f32) -> Picture {
        let p = self.p;
        let l = &laid.layout;
        let at = laid.at;
        let sh = |r: Rect| Rect::new(r.left + at.0, r.top + at.1, r.right + at.0, r.bottom + at.1);
        let own = Key::Own;
        let mut parts = Vec::new();

        // The rim, Windows' own to the px, goes just outside the sheet.
        let sheet = Rect::new(0, 0, l.size.0, l.size.1);
        let rim_px = rim_width(s).round() as i32;
        let inner = (win::PANEL_RADIUS - rim_px as f32 / s).max(0.0);
        // The big window's title bar, of which the panel has none.
        parts.push(
            Part::fill(
                Key::Caption,
                sh(Rect::new(0, 0, l.size.0, 0)),
                title_bar(self.p.dark),
            )
            .radii([inner, inner, 0.0, 0.0]),
        );

        // The top bar.
        let h = &l.header;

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

        if let (Some(at), Some((words, _))) = (h.flight, &self.flying) {
            for ((words, color), r) in words.iter().zip(at) {
                let look = Look::new(TINY, *color);
                parts.push(Part::words(own.clone(), sh(r), words.clone(), look));
            }
        }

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
        for (button, r) in self.buttons.iter().zip(&h.buttons) {
            let color = p.text;
            let turning = button.glyph.chars().next().filter(|_| button.turned > 0.0);
            if let Some(glyph) = turning {
                let what = What::Turned {
                    glyph,
                    look: Look::new(HEADLINE, color),
                    angle: button.turned,
                };
                let r = sh(centred(*r, HEADLINE, s));
                parts.push(Part::new(button.key.clone(), r, what));
                continue;
            }
            parts.push(
                Part::words(
                    button.key.clone(),
                    sh(centred(*r, HEADLINE, s)),
                    button.glyph.clone(),
                    Look {
                        family: button.family,
                        ..Look::new(HEADLINE, color)
                    },
                )
                .centred(),
            );
        }
        parts.push(Part::fill(Key::HeaderLine, sh(h.line), p.border));

        // The list. With no bottom bar it reaches the sheet's bottom
        // corners, rounded as they are inside the rim.
        let corners = if l.footer.is_some() { 0.0 } else { inner };
        parts
            .push(Part::fill(Key::Body, sh(l.list), p.surface).radii([0.0, 0.0, corners, corners]));
        if let Some((mark, _)) = laid.shown.cursor {
            parts.extend(self.mark(mark, mark, at, s));
        }
        // What comes in shows as the ground over it goes.
        let coming = |r: Rect, strength: f32| {
            let ground = p.surface.opacity(1.0 - strength);
            (strength < 1.0).then(|| Part::fill(Key::Own, sh(r), ground).over().clipped())
        };
        let mut rows = l.rows.iter();
        for ((sec, heading), strength) in self
            .sections
            .iter()
            .zip(&l.headings)
            .zip(&laid.shown.headings)
        {
            parts.push(
                Part::fill(
                    Key::Tint(sec.section),
                    sh(heading.rect),
                    section_tint(sec.color),
                )
                .clipped(),
            );

            parts.push(
                Part::words(
                    own.clone(),
                    sh(heading.label),
                    sec.words.clone(),
                    Look::new(SMALL, sec.color),
                )
                .clipped(),
            );

            parts.push(
                Part::words(
                    own.clone(),
                    sh(heading.arrow),
                    arrow(sec.open),
                    Look::new(SMALL, p.muted),
                )
                .clipped(),
            );
            parts.extend(coming(heading.rect, *strength));
            if !sec.open {
                continue;
            }
            for (part, row) in sec.rows.iter().zip(&mut rows) {
                let shown = laid.shown.rows[row.index];
                if laid.shown.lifted.contains(&row.index) {
                    continue;
                }
                parts.extend(self.row_parts(part, row, shown, at, s));
            }
        }
        let tail = l.tail.iter().zip(&laid.shown.tail);
        parts.extend(tail.filter_map(|(r, k)| coming(*r, *k)));
        Picture {
            sheet: Some(Sheet {
                frame: sh(sheet.outset(rim_px)),
                radius: win::PANEL_RADIUS,
                rim: rim_px,
                rim_color: rim(self.p.dark),
                bg: p.bg,
                shadow: 1.0,
            }),
            body: sh(l.list),
            parts,
        }
    }

    /// The keyboard's mark at `mark`, as much of it as lies in `within`.
    fn mark(&self, mark: Rect, within: Rect, at: (i32, i32), s: f32) -> [Part; 2] {
        let top = mark.top.max(within.top) + at.1;
        let bottom = (mark.bottom.min(within.bottom) + at.1).max(top);
        let (left, right) = (mark.left + at.0, mark.right + at.0);
        let line = left + place::px(MARK_LINE, s);
        [(right, self.p.press), (line, self.p.button)].map(|(right, color)| {
            Part::fill(Key::Own, Rect::new(left, top, right, bottom), color).clipped()
        })
    }

    /// A row's parts, under and over its slots.
    fn row_parts(
        &self,
        part: &RowPart,
        row: &place::Row,
        shown: RowShown,
        at: (i32, i32),
        s: f32,
    ) -> Vec<Part> {
        let p = self.p;
        let own = Key::Own;
        let sh = |r: Rect| Rect::new(r.left + at.0, r.top + at.1, r.right + at.0, r.bottom + at.1);
        let mut parts = Vec::new();
        // Its room is only opening.
        if shown.strength <= 0.0 {
            return parts;
        }
        let path = &part.repo.path;
        parts.push(
            Part::new(
                Key::Icon(path.clone()),
                sh(row.icon),
                What::Icon {
                    status: part.repo.clone(),
                    side: MARK,
                    dot: part.color,
                    ends: None,
                },
            )
            .clipped(),
        );

        parts.push(
            Part::words(
                Key::Name(path.clone()),
                sh(row.name),
                part.repo.name.clone(),
                Look::new(SMALL, p.text),
            )
            .clipped(),
        );
        parts.push(
            Part::words(
                Key::Checkout(path.clone()),
                sh(row.checkout),
                part.checkout.clone(),
                Look::new(TINY, p.muted),
            )
            .clipped(),
        );
        parts.push(
            Part::words(
                Key::Status(path.clone()),
                sh(row.status),
                part.status.clone(),
                Look::new(TINY, part.color),
            )
            .clipped(),
        );

        if let Some(edge) = row.edge {
            parts.push(
                Part::fill(own.clone(), sh(edge), part.color)
                    .radii([0.0, 2.0, 2.0, 0.0])
                    .over()
                    .clipped(),
            );
        }
        let over = |r: Rect, color: Hsla| Part::fill(Key::Own, sh(r), color).over().clipped();
        if shown.wash > 0.0 {
            parts.push(over(row.rect, part.color.opacity(WASH * shown.wash)));
        }
        if shown.mark > 0.0 {
            let inset = place::px(place::EDGE_INSET, s);
            let r = Rect::new(
                row.rect.right - place::px(MARK_LINE, s),
                row.band.top + inset,
                row.rect.right,
                row.band.bottom - inset,
            );
            parts.push(over(r, p.button.opacity(shown.mark)));
        }
        if shown.strength < 1.0 {
            parts.push(over(row.rect, p.surface.opacity(1.0 - shown.strength)));
        }
        parts
    }

    /// The rows passing over the others, bottom to top: each a picture of
    /// its own, on a ground of its own.
    fn lifted(&self, laid: &Laid, s: f32) -> Vec<Picture> {
        let at = laid.at;
        let sh = |r: Rect| Rect::new(r.left + at.0, r.top + at.1, r.right + at.0, r.bottom + at.1);
        let rows: Vec<&RowPart> = self
            .sections
            .iter()
            .filter(|sec| sec.open)
            .flat_map(|sec| &sec.rows)
            .collect();
        laid.shown
            .lifted
            .iter()
            .map(|&i| {
                let row = &laid.layout.rows[i];
                let ground = Part::fill(Key::Own, sh(row.rect), self.p.surface).clipped();
                // On its row, which would hide it.
                let marked = laid.shown.cursor.filter(|(_, of)| *of == i);
                let mark = marked.map(|(mark, _)| self.mark(mark, row.rect, at, s));
                let own = self.row_parts(rows[i], row, laid.shown.rows[i], at, s);
                Picture {
                    sheet: None,
                    body: sh(laid.layout.list),
                    parts: std::iter::once(ground)
                        .chain(mark.into_iter().flatten())
                        .chain(own)
                        .collect(),
                }
            })
            .collect()
    }

    /// Where each shown repo's tree is drawn: its row's graph box, device
    /// px from the window's corner.
    pub(super) fn strips(&self, laid: &Laid) -> Vec<(PathBuf, bool, Rect)> {
        let at = laid.at;
        let mut rows = laid.layout.rows.iter();
        let mut out = Vec::new();
        for sec in self.sections.iter().filter(|sec| sec.open) {
            for (part, row) in sec.rows.iter().zip(&mut rows) {
                let r = row.band;
                out.push((
                    part.repo.path.clone(),
                    part.repo.dirty,
                    Rect::new(r.left + at.0, r.top + at.1, r.right + at.0, r.bottom + at.1),
                ));
            }
        }
        out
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
        for (button, r) in self.buttons.iter_mut().zip(&layout.header.buttons) {
            if let Some(slot) = button.slot.take() {
                top.push(put(slot, *r, at, s, alpha, window, cx));
            }
        }
        let flying = self.flying.as_mut().and_then(|(_, slot)| slot.take());
        if let (Some(slot), Some([need, working])) = (flying, layout.header.flight) {
            let r = Rect::new(need.left, need.top, working.right, need.bottom);
            top.push(put(slot, r, at, s, alpha, window, cx));
        }
        if let Some((slot, left)) = self.edge.take() {
            let (w, h) = layout.size;
            let grip = place::px(EDGE_GRIP, s);
            let r = if left {
                Rect::new(0, 0, grip, h)
            } else {
                Rect::new(w - grip, 0, w, h)
            };
            top.push(put(slot, r, at, s, alpha, window, cx));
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
        if let Some(slot) = self.split.take()
            && let Some(row) = layout.rows.first()
        {
            let grip = place::px(EDGE_GRIP, s);
            let x = row.label.left;
            let r = Rect::new(
                x - grip / 2,
                layout.list.top,
                x + grip / 2,
                layout.list.bottom,
            );
            top.push(put(slot, r, at, s, alpha, window, cx));
        }

        // The list's, cut to the list: its own hitbox first, so theirs
        // lie over it.
        let list_bounds = paint::bounds(layout.list, at, s);
        let list = window.insert_hitbox(list_bounds, HitboxBehavior::Normal);
        let bleed = place::px(crate::timeline::BLEED, s) + 1;
        let in_sight =
            |r: Rect| r.bottom + bleed > layout.list.top && r.top - bleed < layout.list.bottom;
        let mut listed = Vec::new();
        let mut above = Vec::new();
        let tail = std::mem::take(&mut laid.tail);
        let shown = &laid.shown;
        window.with_content_mask(
            Some(ContentMask {
                bounds: list_bounds,
            }),
            |window| {
                let mut rows = layout.rows.iter();
                let headings = layout.headings.iter().zip(&shown.headings);
                for (sec, (heading, strength)) in self.sections.iter_mut().zip(headings) {
                    if let Some(slot) = sec
                        .slot
                        .take()
                        .filter(|_| *strength > 0.0)
                        .filter(|_| in_sight(heading.rect))
                    {
                        listed.push(put(slot, heading.rect, at, s, alpha, window, cx));
                    }
                    if !sec.open {
                        continue;
                    }
                    for (part, row) in sec.rows.iter_mut().zip(&mut rows) {
                        if !in_sight(row.rect) || shown.rows[row.index].strength <= 0.0 {
                            continue;
                        }
                        // What passes over the others comes after them.
                        if let Some(i) = shown.lifted.iter().position(|&i| i == row.index) {
                            above.push((i, part.strip.take(), row));
                            continue;
                        }
                        if let Some(build) = part.strip.take() {
                            let (graph, label) = build(cx);
                            listed.push(put(graph, row.strip, at, s, alpha, window, cx));
                            listed.push(put(label, row.label, at, s, alpha, window, cx));
                        }
                    }
                }
                let tail = tail.into_iter().zip(&layout.tail).zip(&shown.tail);
                for ((mut el, r), _) in tail.filter(|(_, k)| **k > 0.0) {
                    el.prepaint_at(paint::slot_origin(*r, at, s), window, cx);
                    listed.push(el);
                }
            },
        );
        let mut lifted: Vec<Vec<AnyElement>> = shown.lifted.iter().map(|_| Vec::new()).collect();
        above.sort_by_key(|(i, ..)| *i);
        window.with_content_mask(
            Some(ContentMask {
                bounds: list_bounds,
            }),
            |window| {
                for (i, build, row) in above {
                    let Some(build) = build else { continue };
                    let (graph, label) = build(cx);
                    lifted[i] = vec![
                        put(graph, row.strip, at, s, alpha, window, cx),
                        put(label, row.label, at, s, alpha, window, cx),
                    ];
                }
            },
        );
        let footer = laid.footer.take().zip(layout.footer).map(|(mut el, r)| {
            el.prepaint_at(paint::slot_origin(r, at, s), window, cx);
            el
        });
        Slots {
            top,
            listed,
            lifted,
            footer,
            list,
            list_bounds,
        }
    }

    /// Paints the slots; with `scroll`, the list's scroll and how far it
    /// goes, the wheel over the list scrolls it.
    pub(super) fn paint_slots(
        slots: &mut Slots,
        scroll: Option<(Rolling, Pixels)>,
        window: &mut Window,
        cx: &mut App,
    ) {
        // Before the slots paint: their own wheel handlers (a strip's
        // sideways scroll) then come first.
        if let Some((scroll, max)) = scroll {
            let hitbox = slots.list.clone();
            window.on_mouse_event(move |e: &ScrollWheelEvent, phase, window, cx| {
                if phase != DispatchPhase::Bubble
                    || !hitbox.should_handle_scroll(window)
                    || crate::flip::running(cx)
                {
                    return;
                }
                let d = e.delta.pixel_delta(window.line_height());
                if scroll.turned(d.y, max, e, window) {
                    cx.stop_propagation();
                }
            });
        }
        window.with_content_mask(
            Some(ContentMask {
                bounds: slots.list_bounds,
            }),
            |window| {
                for slot in &mut slots.listed {
                    slot.paint(window, cx);
                }
            },
        );
        for slot in &mut slots.top {
            slot.paint(window, cx);
        }
        if let Some(footer) = &mut slots.footer {
            footer.paint(window, cx);
        }
    }
}

impl IntoElement for PanelScene {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

impl Element for PanelScene {
    type RequestLayoutState = ();
    type PrepaintState = Option<(Laid, Picture, Vec<Picture>, Slots)>;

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
        let mut laid = self.lay(bounds, 1.0, window, cx);
        let picture = self.picture(&laid, window.scale_factor());
        let lifted = self.lifted(&laid, window.scale_factor());
        let slots = self.slots(&mut laid, 1.0, window, cx);
        Some((laid, picture, lifted, slots))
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
        let Some((laid, picture, lifted, slots)) = state else {
            return;
        };
        let s = window.scale_factor();
        // The sheet with its shadow and the fills; over them the slots;
        // over those the words and pictures, the rows on their way past
        // others, and last the rim.
        picture.paint_under(window, cx);
        let max = px(laid.layout.max_scroll as f32 / s);
        Self::paint_slots(slots, Some((self.scroll.clone(), max)), window, cx);
        picture.paint_layer(window, cx, true);
        for (row, own) in lifted.iter().zip(&mut slots.lifted) {
            row.paint_layer(window, cx, false);
            let bounds = slots.list_bounds;
            window.with_content_mask(Some(ContentMask { bounds }), |window| {
                for slot in own {
                    slot.paint(window, cx);
                }
            });
            row.paint_layer(window, cx, true);
        }
        picture.paint_rim(window);
        if laid.moving {
            window.request_animation_frame();
        }
        crate::flip::painted();
        panel::drew(window, cx);
    }
}

/// How round the wash is of how much is in flight.
const FLYING_RADIUS: f32 = 3.0;
/// How round the top bar's buttons are.
pub(super) const BUTTON_RADIUS: f32 = 6.0;

/// A place on the top bar or in the list that takes the mouse: as big as
/// the box it is put in, with `look`'s wash under the mouse.
pub(super) fn hit(
    id: impl Into<ElementId>,
    live: bool,
    look: LitLook,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .size_full()
        .when(live, |d| d.cursor_pointer())
        .child(motion::lit(look, live))
}

/// The panel's bottom bar: how it watches, what it left out, and the way
/// to its settings file.
fn footer(state: &AppState, p: &Palette) -> AnyElement {
    let config_file = state.config_file.clone();
    let text_color = p.text;
    let capped = state
        .capped
        .as_ref()
        .map(|c| format!("Repo list incomplete: {c}"));
    let skips = state.folder_skips.len();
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
                .flex()
                .flex_col()
                .min_w_0()
                .child(div().truncate().child(text(mode_text(&state.mode))))
                .when_some(capped, |d, capped| {
                    d.child(div().truncate().text_color(p.amber).child(text(capped)))
                })
                .when(skips > 0, |d| {
                    d.child(
                        div()
                            .truncate()
                            .child(text(format!("Folder icons: {skips} skipped"))),
                    )
                }),
        )
        .child(
            div()
                .id("config")
                .flex_none()
                .cursor_pointer()
                .hover(move |s| s.text_color(text_color))
                .child(text("Edit config.json"))
                .on_click(move |_, window, cx| {
                    cx.open_with_system(&config_file);
                    panel::dismiss(window, cx);
                }),
        )
        .into_any_element()
}

impl StatusView {
    /// The panel: one element that draws it, under the root that takes
    /// its keys.
    pub(super) fn render_panel(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = Palette::for_appearance(window.appearance());
        let filter_state = self.state.clone();
        let esc_timelines = self.timelines.clone();
        let keys = ListKeys {
            state: self.state.clone(),
            timelines: self.timelines.clone(),
            lists: self.lists.clone(),
            scroll: self.list.clone(),
        };
        let timelines = self.timelines.clone();
        let state = self.state.clone();
        let state = state.read(cx);
        let sweeping = state.sweeping;
        let (headline, headline_color, subline) = titles(state, &p);

        // In a flip, the panel's own slots fade with it, and the flip
        // draws the trees.
        let pose = crate::flip::pose(cx);
        let staged = pose.is_some();
        // It turns while a sweep runs; a flip has it stay as it is.
        let now = motion::now();
        let (turned, turning) = self.turn.at(sweeping, !staged, now);
        let buttons = top_buttons((sweeping, turned), state.config.window, &p, cx);

        let health = (state.has_result && !state.statuses.is_empty())
            .then(|| (tone_counts(&state.statuses), sweeping));

        let shares = health
            .filter(|_| !staged)
            .and_then(|(counts, _)| self.shares.at(counts, now));
        if turning || shares.is_some() {
            window.request_animation_frame();
        }

        // In a flip, the flip draws the trees.
        let tree = if staged { TreeBy::Flip } else { TreeBy::Itself };
        let sections = panel_sections(state, timelines.as_ref(), &p, tree, cx);
        let (tail, flight) = panel_tail(state, !staged, &p, window, cx);

        let scene = PanelScene {
            p,
            headline,
            headline_color,
            subline: subline.into(),
            health,
            day: day::part(state, &p, window),
            shares,
            lists: self.lists.clone(),
            filter: state.filter.clone(),
            live: !staged,
            buttons,
            sections,
            tail,
            flight,
            flying: flying(state, &p),
            footer: Some(footer(state, &p)),
            scroll: self.list.clone(),
            edge: (!staged).then(|| {
                (
                    grip("panel-edge", panel::begin_resize).into_any_element(),
                    panel::resizes_left(cx),
                )
            }),
            ruler: match &timelines {
                Some(t) if !staged => Timelines::ruler_bar(t, &p, cx),
                _ => (0.0, None),
            },
            digest: digest::part(state, !staged, &p, window, cx),
            split: (!staged).then(|| {
                let line = LitLook {
                    hover: p.muted.opacity(0.4),
                    press: p.muted.opacity(0.8),
                    ..p.wash(0.0)
                };
                grip("panel-split", panel::begin_split)
                    .child(motion::lit_line(line))
                    .into_any_element()
            }),
        };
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
            // The panel's edge, held, follows the mouse anywhere.
            .on_mouse_move(|e: &gpui::MouseMoveEvent, window, cx| {
                // Let go where this window didn't hear of it: over the
                // taskbar, or on another monitor.
                if e.pressed_button != Some(gpui::MouseButton::Left) {
                    panel::end_resize(cx);
                    panel::end_split(cx);
                    return;
                }
                if panel::resizing(cx) && panel::drag_resize(cx)
                    || panel::splitting(cx) && panel::drag_split(cx)
                {
                    window.refresh();
                }
            })
            .on_mouse_up(gpui::MouseButton::Left, |_, _, cx| {
                panel::end_resize(cx);
                panel::end_split(cx);
            })
            .key_context("StatusView")
            .on_key_down(move |event, window, cx| {
                if keys.press(event, window, cx) {
                    cx.stop_propagation();
                    return;
                }
                if filter_key(&filter_state, event, super::Mode::Panel, window, cx) {
                    cx.stop_propagation();
                    return;
                }
                if event.keystroke.key == "escape" {
                    if glance::unfold_digest(None, cx) {
                        window.refresh();
                        return;
                    }
                    // Esc first closes the chronology's levels, one a press.
                    let level = esc_timelines
                        .as_ref()
                        .is_some_and(|t| t.update(cx, |t, cx| t.escape_panel(cx)));
                    if !level {
                        panel::dismiss(window, cx);
                    }
                }
            })
            .size_full()
            .text_color(p.text)
            .map(|root| match pose {
                // A flip: this window draws all of it.
                Some(pose) => root.child(super::stage::Stage {
                    panel: scene,
                    window: pose.target.map(|(rect, maximized)| {
                        let staged = super::window_scene::Staged {
                            rect,
                            maximized,
                            shows: pose.window > 0.0,
                        };
                        self.window_scene(Some(staged), window, cx)
                    }),
                    pose,
                    p,
                    timelines: self.timelines.clone(),
                    laid_in: std::time::Duration::ZERO,
                }),
                None => root.child(scene).children(
                    self.timelines
                        .as_ref()
                        .and_then(|t| t.read(cx).hover_card(&p, crate::win::hwnd(window), cx)),
                ),
            })
            .into_any_element()
    }
}

/// The keys that go through the panel's list: ↑ and ↓ from repo to repo,
/// → and ← open and close the marked one's chronology, Enter opens it.
struct ListKeys {
    state: gpui::Entity<AppState>,
    timelines: Option<gpui::Entity<Timelines>>,
    lists: Rc<RefCell<ListMotion>>,
    scroll: Rolling,
}

impl ListKeys {
    /// True when the key was one of these.
    fn press(&self, event: &gpui::KeyDownEvent, window: &mut Window, cx: &mut App) -> bool {
        if event.keystroke.modifiers.modified() || crate::flip::running(cx) {
            return false;
        }
        let go = match event.keystroke.key.as_str() {
            "up" => Go::Up,
            "down" => Go::Down,
            "right" => return self.unfold(true, cx),
            "left" => return self.unfold(false, cx),
            "enter" => return self.open(window, cx),
            _ => return false,
        };
        let shown = self.lists.borrow_mut().go(go);
        if let Some((to, max)) = shown {
            let s = window.scale_factor();
            self.scroll.go(to as f32 / s, max as f32 / s, window);
            window.refresh();
        }
        true
    }

    fn marked(&self, cx: &App) -> Option<PathBuf> {
        let filter = &self.state.read(cx).filter;
        self.lists.borrow().cursor(filter).cloned()
    }

    /// Opens the marked repo, as a click on it does.
    fn open(&self, window: &mut Window, cx: &mut App) -> bool {
        let Some(path) = self.marked(cx) else {
            return false;
        };
        super::open_repo(&path, cx);
        panel::dismiss(window, cx);
        true
    }

    fn unfold(&self, open: bool, cx: &mut App) -> bool {
        let Some((path, t)) = self.marked(cx).zip(self.timelines.as_ref()) else {
            return false;
        };
        t.update(cx, |t, cx| t.unfold(&path, open, cx));
        true
    }
}

/// The top bar's buttons: refresh, pop out (when the window is on) and
/// settings.
fn top_buttons(
    (sweeping, turned): (bool, f32),
    window: bool,
    p: &Palette,
    cx: &App,
) -> Vec<Button> {
    let mut buttons = vec![Button {
        key: Key::Own,
        glyph: "↻".into(),
        family: None,
        turned,
        slot: Some(
            hit("refresh", !sweeping, p.wash(BUTTON_RADIUS))
                .on_click(move |_, _, cx| {
                    if !sweeping {
                        refresh(cx);
                    }
                })
                .into_any_element(),
        ),
    }];
    if window {
        buttons.push(Button {
            key: Key::Own,
            glyph: "⧉".into(),
            family: None,
            turned: 0.0,
            slot: Some(
                hit("pop-out", true, p.wash(BUTTON_RADIUS))
                    .on_click(|_, window, cx| {
                        crate::flip::open_window(window, None, cx);
                    })
                    .into_any_element(),
            ),
        });
    }
    buttons.push(Button {
        key: Key::Settings,
        glyph: super::window_scene::GEAR.into(),
        family: Some(super::window_scene::caption_font(cx)),
        turned: 0.0,
        slot: Some(
            hit("settings", true, p.wash(BUTTON_RADIUS))
                .on_click(|_, window, cx| {
                    panel::dismiss(window, cx);
                    crate::settings::show(cx);
                })
                .into_any_element(),
        ),
    });
    buttons
}

/// The sections, each with its heading and its rows unless folded; the
/// GitHub repos with no clone come last.
fn panel_sections(
    state: &AppState,
    timelines: Option<&gpui::Entity<Timelines>>,
    p: &Palette,
    tree: TreeBy,
    cx: &App,
) -> Vec<SectionPart> {
    let sorted = state.sorted_for_panel();
    let categories = state.config.categories();
    let grouped = state.categorized(sorted, crate::state::unix_now());
    let remote = state.sorted(&state.remote_statuses);
    let mut sections = Vec::new();
    let mut index = 0;
    let listed = grouped
        .into_iter()
        .enumerate()
        .filter(|(i, _)| categories[*i].panel)
        .map(|(i, repos)| (Section::Category(i as u8), repos))
        .chain([(Section::GithubOnly, remote)]);
    for (section, repos) in listed {
        if repos.is_empty() {
            continue;
        }
        let n = repos.len();
        let color = section_color(section, &categories, p);
        let words = section_text(section, &categories, n, Chips::of(&repos));
        let open = !folded(state, section);
        let tooltip = match section {
            Section::GithubOnly => Some(vec![
                (format!("{n} GitHub repos not cloned here"), p.text),
                ("Their trees come from GitHub".to_string(), p.muted),
            ]),
            _ => None,
        };
        let id: ElementId = match section {
            Section::Category(i) => ("category", i as usize).into(),
            _ => "remote".into(),
        };
        let slot = hit(id, true, p.wash(0.0))
            .when_some(tooltip, |d, lines| d.tooltip(tip(lines, p)))
            .on_click(fold(section))
            .into_any_element();
        let rows = if open {
            repos
                .iter()
                .enumerate()
                .map(|(i, s)| row_part(s, index + i, (state, timelines), p, tree, cx))
                .collect()
        } else {
            Vec::new()
        };
        index += n;
        sections.push(SectionPart {
            section,
            count: n,
            open,
            color,
            words: words.into(),
            slot: Some(slot),
            rows,
        });
    }
    sections
}

/// A repo's row: its strip from the timelines, or before the app is up,
/// the words alone.
fn row_part(
    s: &RepoStatus,
    index: usize,
    (state, timelines): (&AppState, Option<&gpui::Entity<Timelines>>),
    p: &Palette,
    tree: TreeBy,
    cx: &App,
) -> RowPart {
    let color = repo_color(s, state, p);
    let red = state.fleet.main_failing.contains_key(&s.path);
    let checking = state.in_flight.get(&s.path).copied();
    match timelines {
        Some(t) => {
            let words = t.read(cx).strip_words(s, StripIn::Panel, cx);
            let repo = Arc::new(s.clone());
            let (t, status, p) = (t.clone(), repo.clone(), *p);
            RowPart {
                repo,
                color,
                red,
                checking,
                checkout: words.checkout.into(),
                status: words.status.into(),
                strip: Some(Box::new(move |cx| {
                    let strip = Timelines::strip(&t, index, &status, &p, tree, StripIn::Panel, cx);
                    (strip.graph, strip.label)
                })),
                ruler: words.ruler,
                below: words.below,
            }
        }
        None => RowPart {
            repo: Arc::new(s.clone()),
            color,
            red,
            checking,
            checkout: SharedString::default(),
            status: s.label().into(),
            strip: None,
            ruler: 0.0,
            below: 0.0,
        },
    }
}

/// What follows the rows: why GitHub's repos can't be read (what is in
/// flight says it when pull requests are read), what is in flight, and that
/// there is no repo here. And which of them is what is in flight.
fn panel_tail(
    state: &AppState,
    live: bool,
    p: &Palette,
    window: &Window,
    cx: &App,
) -> (Vec<AnyElement>, Option<usize>) {
    let mut tail = Vec::new();
    let remote_problem = if state.config.github_prs || !state.config.github_repos {
        None
    } else {
        state.github_problem.as_deref()
    };
    if let Some(problem) =
        remote_problem.filter(|_| state.sorted(&state.remote_statuses).is_empty())
    {
        tail.push(remote_problem_row(problem, p));
    }
    let block = flight::block(state, (super::Mode::Panel, live), p, window, cx);
    let flight = block.is_some().then_some(tail.len());
    tail.extend(block);
    let problem = state.problem();
    if state.has_result && state.statuses.is_empty() && problem.is_none() {
        let words = match state.config.depth() {
            1 => "No git repos directly inside this folder. Set \"path\" or \"depth\" in \
                  config.json."
                .to_string(),
            depth => format!(
                "No git repos in this folder, down to {depth} levels below it. Set \"path\" \
                 or \"depth\" in config.json."
            ),
        };
        tail.push(
            div()
                .p_4()
                .text_sm()
                .text_color(p.muted)
                .child(text(words))
                .into_any_element(),
        );
    }
    (tail, flight)
}

/// `3 need you · 4 working` in the top bar, for the list further down, which
/// a click glides to. Not while a filter is typed, which that list goes by.
fn flying(state: &AppState, p: &Palette) -> Option<Flying> {
    let flight = &state.fleet.flight;
    let (need, working) = (flight.needs_you, flight.working);
    if need + working == 0 || state.filtering() {
        return None;
    }
    let need_you = match need {
        0 => String::new(),
        1 => "1 needs you".to_string(),
        n => format!("{n} need you"),
    };
    let working = match (need, working) {
        (_, 0) => String::new(),
        (0, n) => format!("{n} working"),
        (_, n) => format!(" · {n} working"),
    };
    let slot = hit("in-flight", true, p.wash(FLYING_RADIUS))
        .on_click(|_, window, cx| glance::show_flight(window, cx))
        .into_any_element();
    let words = [(need_you.into(), p.amber), (working.into(), p.muted)];
    Some((words, Some(slot)))
}

/// A grip the mouse holds to drag the panel's edge or its split.
fn grip(id: &'static str, begin: fn(&mut App)) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .size_full()
        .cursor(gpui::CursorStyle::ResizeLeftRight)
        .on_mouse_down(gpui::MouseButton::Left, move |_, _, cx| {
            cx.stop_propagation();
            begin(cx);
        })
}
