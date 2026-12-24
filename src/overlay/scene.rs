//! The badge and its view, drawn: one element that lays out and paints the sheet, rows and plate.

use super::*;
use crate::motion;

/// A repo's row in the view.
pub(super) struct RowPart {
    pub(super) repo: Arc<RepoStatus>,
    pub(super) color: Hsla,
    /// Its tree, and where the mouse finds its icon.
    pub(super) graph: Option<AnyElement>,
    pub(super) label: Option<AnyElement>,
    /// How far from its place it is drawn, device px down: on its way to
    /// another, or making room for the one that is.
    pub(super) offset: i32,
}

/// The badge, the view, or the sheet part way between them, as one
/// element as big as its window.
pub(super) struct Scene {
    pub(super) hwnd: Option<isize>,
    pub(super) p: Palette,
    pub(super) fill: Hsla,
    pub(super) text: SharedString,
    pub(super) pose: Pose,
    pub(super) moving: bool,
    /// The badge and the view in this window, device px from its corner.
    pub(super) badge: Rect,
    pub(super) frame: Rect,
    /// The corners' radius, logical px.
    pub(super) radius: f32,
    pub(super) opacity: f32,
    pub(super) health: Option<([usize; 3], bool)>,
    pub(super) rows: Vec<RowPart>,
    pub(super) scroll: i32,
    /// The undo plate, in this window, and how far it has come.
    pub(super) plate: Option<(Rect, f32)>,
    /// The row taken hold of.
    pub(super) dragged: Option<usize>,
    pub(super) spot: Spot,
    pub(super) font: &'static str,
    /// The open pull requests' marks.
    pub(super) prs: Vec<Hsla>,
    /// The view's free side, the one dragged to size it, is its left.
    pub(super) free_left: bool,
}

pub(super) struct Laid {
    pub(super) sheet: Rect,
    pub(super) picture: Picture,
    pub(super) slots: Vec<AnyElement>,
    pub(super) list: Option<Rect>,
    pub(super) spots: Spots,
    /// Where the mouse shows that the view can be made wider.
    pub(super) edge: Option<gpui::Hitbox>,
    /// The undo plate, drawn with its own shadow.
    pub(super) plate: Option<(Rect, f32)>,
    pub(super) max_scroll: i32,
    pub(super) strip: i32,
}

/// What the view's rows lay out besides their parts.
#[derive(Default)]
pub(super) struct Rows {
    pub(super) slots: Vec<AnyElement>,
    pub(super) list: Option<Rect>,
    /// Where the mouse shows that the view can be made wider.
    pub(super) edge: Option<gpui::Hitbox>,
    pub(super) max_scroll: i32,
}

pub(super) fn contains(r: Rect, (x, y): (i32, i32)) -> bool {
    x >= r.left && x < r.right && y >= r.top && y < r.bottom
}

/// A glyph of the title bar's font, in the middle of `r`.
pub(super) fn glyph(r: Rect, glyph: &'static str, color: Hsla, font: &'static str, s: f32) -> Part {
    let lh = place::px(line_height(GLYPH), s);
    let top = r.top + (r.height() - lh) / 2;
    Part::words(
        Key::Own,
        Rect::new(r.left, top, r.right, top + lh),
        glyph,
        Look::new(GLYPH, color).family(font),
    )
    .centred()
}

impl Scene {
    pub(super) fn lay(&mut self, window: &mut Window, cx: &mut App) -> Laid {
        let s = window.scale_factor();
        let p = self.p;
        let k = self.pose.sheet;
        let (b, f) = (self.badge, self.frame);
        let mid = |a: i32, b: i32| (a as f32 + (b - a) as f32 * k).round() as i32;
        let sheet = if k <= 0.0 {
            b
        } else if k >= 1.0 {
            f
        } else {
            Rect::new(
                mid(b.left, f.left),
                mid(b.top, f.top),
                mid(b.right, f.right),
                mid(b.bottom, f.bottom),
            )
        };
        let ring = Hsla {
            l: self.fill.l * 0.75,
            ..self.fill
        };
        let mut parts: Vec<Part> = self.count_part(b, s).into_iter().collect();

        let mut spots = Spots {
            sheet,
            ..Default::default()
        };
        let rows = if self.pose.rows > 0.0 {
            self.lay_rows(&mut parts, &mut spots, window, cx)
        } else {
            Rows::default()
        };
        let plate = self.plate_parts(s, &mut parts, &mut spots);
        let picture = Picture {
            sheet: Some(Sheet {
                frame: sheet,
                radius: self.radius,
                rim: (s.round() as i32).max(1),
                rim_color: lerp_color(ring, p.border, k),
                bg: lerp_color(self.fill, p.bg.opacity(self.opacity), k),
                shadow: 0.0,
            }),
            body: rows.list.unwrap_or(sheet),
            parts,
        };
        picture.want(window, cx);
        Laid {
            sheet,
            picture,
            slots: rows.slots,
            list: rows.list,
            spots,
            edge: rows.edge,
            plate,
            max_scroll: rows.max_scroll,
            strip: place::px(place::STRIP, s),
        }
    }

    /// The badge's count, while its face shows.
    pub(super) fn count_part(&self, b: Rect, s: f32) -> Option<Part> {
        if self.pose.face <= 0.0 {
            return None;
        }
        // A whole number of device px: DirectWrite hints whole sizes
        // crisply, and a fractional one blurs every stem.
        let side = b.width().min(b.height()) as f32;
        let text_size = (side * text_share(&self.text)).round() / s;
        let lh = place::px(line_height(text_size), s);
        let top = b.top + (b.height() - lh) / 2;
        let mut count = Part::words(
            Key::Own,
            Rect::new(b.left, top, b.right, top + lh),
            self.text.clone(),
            Look {
                weight: 700.0,
                ..Look::new(text_size, gpui::white())
            },
        )
        .centred();
        count.alpha = self.pose.face;
        Some(count)
    }

    /// The view's rows, pull requests and health, while they show: their
    /// parts into `parts`, their places into `spots`.
    pub(super) fn lay_rows(
        &mut self,
        parts: &mut Vec<Part>,
        spots: &mut Spots,
        window: &mut Window,
        cx: &mut App,
    ) -> Rows {
        let s = window.scale_factor();
        let p = self.p;
        let (b, f) = (self.badge, self.frame);
        let mut slots = Vec::new();
        let mut edge = None;
        let alpha = self.pose.rows;
        let at = (f.left, f.top);
        let l = place::layout(&place::Spec {
            scale: s,
            badge: b.width(),
            width: f.width(),
            max_height: f.height(),
            radius: self.radius,
            rows: self.rows.len(),
            health: self.health.is_some(),
            buttons: 0,
            tail: usize::from(!self.prs.is_empty()),
            scroll: self.scroll,
        });
        // Scrolled past its end (rows went): back to it.
        if l.scroll != self.scroll {
            let slot = cx.default_global::<OverlaySlot>();
            slot.scroll = l.scroll;
            slot.rolling = None;
        }
        let sh = |r: Rect| Rect::new(r.left + at.0, r.top + at.1, r.right + at.0, r.bottom + at.1);
        let down = |r: Rect, d: i32| Rect::new(r.left, r.top + d, r.right, r.bottom + d);
        let faded = |mut part: Part| {
            part.alpha = alpha;
            part
        };
        let hover = p.hover;
        // What the mouse is on shows it.
        let lit = |r: Rect| faded(Part::fill(Key::Own, r, hover).radii([4.0; 4]));
        if let (Some(bar), Some((counts, checking))) = (l.bar, self.health) {
            parts.push(faded(Part::new(
                Key::Health,
                sh(bar),
                What::Health {
                    counts,
                    colors: [p.green, p.amber, p.red],
                    track: p.hover,
                    checking,
                    shown: None,
                },
            )));
        }
        if let Some(empty) = l.empty {
            let lh = place::px(line_height(TINY), s);
            let top = empty.top + (empty.height() - lh) / 2;
            parts.push(faded(
                Part::words(
                    Key::Own,
                    sh(Rect::new(empty.left, top, empty.right, top + lh)),
                    "Pin repos from the panel's menu",
                    Look::new(TINY, p.muted),
                )
                .centred(),
            ));
        }
        let in_sight = |r: Rect| r.bottom > l.list.top && r.top < l.list.bottom;
        // The row taken hold of is drawn last, over the others.
        let mut order: Vec<usize> = (0..self.rows.len().min(l.rows.len())).collect();
        if let Some(d) = self.dragged.filter(|d| *d < order.len()) {
            order.remove(d);
            order.push(d);
        }
        for &i in &order {
            let (part, row) = (&self.rows[i], &l.rows[i]);
            let d = part.offset;
            if !in_sight(down(row.rect, d)) {
                continue;
            }
            if self.dragged == Some(i) {
                parts.push(lit(sh(down(row.rect, d))).clipped());
            }
            parts.push(faded(
                Part::new(
                    Key::Icon(part.repo.path.clone()),
                    sh(down(row.icon, d)),
                    What::Icon {
                        status: part.repo.clone(),
                        side: place::MARK,
                        dot: part.color,
                        ends: None,
                    },
                )
                .clipped(),
            ));
        }
        if let Some(tail) = l.tail.first() {
            let (side, step) = (place::px(place::PR_MARK, s), place::px(place::PR_STEP, s));
            let top = tail.top + (tail.height() - side) / 2;
            for (i, color) in self.prs.iter().enumerate() {
                let left = tail.left + i as i32 * step;
                if left + side > tail.right {
                    break;
                }
                parts.push(faded(
                    Part::fill(
                        Key::Own,
                        sh(Rect::new(left, top, left + side, top + side)),
                        *color,
                    )
                    .radii([place::PR_MARK / 2.0; 4]),
                ));
            }
            spots.tail = Some(sh(*tail));
        }
        let list_bounds = paint::bounds(l.list, at, s);
        window.with_content_mask(
            Some(ContentMask {
                bounds: list_bounds,
            }),
            |window| {
                for &i in &order {
                    let (part, row) = (&mut self.rows[i], &l.rows[i]);
                    let d = part.offset;
                    if !in_sight(down(row.rect, d)) {
                        continue;
                    }
                    if let Some(slot) = part.graph.take() {
                        let r = down(row.strip, d);
                        slots.push(view::put(slot, r, at, s, alpha, window, cx));
                    }
                    if let Some(slot) = part.label.take() {
                        let r = down(row.label, d);
                        slots.push(view::put(slot, r, at, s, alpha, window, cx));
                    }
                }
            },
        );
        let shown = sh(l.list);
        let cut = |r: Rect| {
            let top = r.top.max(shown.top);
            Rect::new(r.left, top, r.right, r.bottom.min(shown.bottom).max(top))
        };
        spots.rows = l
            .rows
            .iter()
            .map(|row| (cut(sh(row.rect)), cut(sh(row.label))))
            .collect();
        spots.first_strip = l.rows.first().map(|row| cut(sh(row.strip)));
        spots.list = Some(shown);
        spots.live = self.pose.rows >= 1.0;
        if spots.live {
            // The free side edge, and the clear px beside it: what
            // the view is made wider by.
            let m = place::px(place::inset(self.radius), s);
            let out = place::px(3.0, s);
            let zone = if self.free_left {
                Rect::new(f.left - out, f.top + m, f.left + m, f.bottom - m)
            } else {
                Rect::new(f.right - m, f.top + m, f.right + out, f.bottom - m)
            };
            spots.edge = Some(zone);
            edge = Some(
                window.insert_hitbox(paint::bounds(zone, (0, 0), s), gpui::HitboxBehavior::Normal),
            );
        }
        Rows {
            slots,
            list: Some(shown),
            edge,
            max_scroll: l.max_scroll,
        }
    }

    /// The undo plate: a small sheet of its own beside the view.
    pub(super) fn plate_parts(
        &self,
        s: f32,
        parts: &mut Vec<Part>,
        spots: &mut Spots,
    ) -> Option<(Rect, f32)> {
        let p = self.p;
        let plate = self.plate.filter(|(_, a)| *a > 0.0);
        if let Some((r, a)) = plate {
            let rim = (s.round() as i32).max(1);
            let pr = place::PLATE_RADIUS;
            let fade = |mut part: Part| {
                part.alpha = a;
                part
            };
            parts.push(fade(
                Part::fill(Key::Own, r, p.border).radii([pr; 4]).over(),
            ));
            let inner = Rect::new(r.left + rim, r.top + rim, r.right - rim, r.bottom - rim);
            let ground = p.bg.opacity(self.opacity.max(0.85));
            parts.push(fade(
                Part::fill(Key::Own, inner, ground)
                    .radii([pr - rim as f32 / s; 4])
                    .over(),
            ));
            if self.spot == Spot::Undo {
                parts.push(fade(
                    Part::fill(Key::Own, inner, p.hover)
                        .radii([pr - rim as f32 / s; 4])
                        .over(),
                ));
            }
            parts.push(fade(glyph(r, GLYPH_UNDO, p.text, self.font, s)));
            if a >= 1.0 {
                spots.undo = Some(r);
            }
        }
        plate
    }
}

impl IntoElement for Scene {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

impl Element for Scene {
    type RequestLayoutState = ();
    type PrepaintState = Option<Laid>;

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
        _: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        Some(self.lay(window, cx))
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
        let Some(laid) = state else {
            return;
        };
        let s = window.scale_factor();
        let dev = move |at: gpui::Point<Pixels>| {
            (
                (f32::from(at.x) * s).floor() as i32,
                (f32::from(at.y) * s).floor() as i32,
            )
        };
        let sheet = laid.sheet;
        let spots = Rc::new(std::mem::take(&mut laid.spots));
        cx.default_global::<OverlaySlot>().first_strip = spots.first_strip;
        let list = laid.list.filter(|_| spots.live);
        let (max_scroll, strip) = (laid.max_scroll, laid.strip);
        if let Some(edge) = &laid.edge {
            window.set_cursor_style(gpui::CursorStyle::ResizeLeftRight, edge);
        }

        // Before the rows paint: their own handlers (a tree's dots, an
        // icon's menu) then come first, and what they don't take lands
        // here. Window-wide, hit or not: with the mouse captured, moves
        // and the release outside the window land here too.
        let at_down = spots.clone();
        window.on_mouse_event(move |e: &MouseDownEvent, phase, _, cx| {
            if phase != DispatchPhase::Bubble {
                return;
            }
            let spot = at_down.at(dev(e.position));
            hush(cx);
            match (e.button, spot) {
                (MouseButton::Left, _) => down(spot, cx),
                // An icon: its folder; anywhere else on it, the badge.
                (MouseButton::Right, Spot::Icon(row)) => open_row(row, false, cx),
                (MouseButton::Right, Spot::Off | Spot::Edge | Spot::Undo) => {}
                (MouseButton::Right, _) => toggle(cx),
                (MouseButton::Middle, Spot::Icon(row)) => ask_take_out(row, cx),
                _ => {}
            }
        });
        if !window.is_window_hovered() && cx.default_global::<OverlaySlot>().mouse_in {
            cx.defer(left);
        }
        let at_move = spots.clone();
        window.on_mouse_event(move |e: &MouseMoveEvent, phase, window, cx| {
            if phase != DispatchPhase::Bubble {
                return;
            }
            moved(e.pressed_button == Some(MouseButton::Left), cx);
            // Over its tooltip or card, the mouse is on them, not on what
            // they cover.
            if e.pressed_button.is_none() && crate::float_tip::holds_event(e.position, window, cx) {
                return;
            }
            hover(at_move.at(dev(e.position)), cx);
        });
        let at_up = spots.clone();
        window.on_mouse_event(move |e: &MouseUpEvent, phase, _, cx| {
            if phase == DispatchPhase::Bubble && e.button == MouseButton::Left {
                up(at_up.at(dev(e.position)), Some(e.click_count), cx);
            }
        });
        if let Some(list) = list.filter(|_| max_scroll > 0) {
            window.on_mouse_event(move |e: &ScrollWheelEvent, phase, window, cx| {
                if phase != DispatchPhase::Bubble || !contains(list, dev(e.position)) {
                    return;
                }
                // A row at a time: whole rows show.
                let d = f32::from(e.delta.pixel_delta(window.line_height()).y);
                if d == 0.0 {
                    return;
                }
                let slot = cx.default_global::<OverlaySlot>();
                let step = if d < 0.0 { strip } else { -strip };
                let to = (slot.scroll + step).clamp(0, max_scroll);
                if to != slot.scroll {
                    slot.roll(to, motion::step_of(e).settle(), motion::now());
                    window.refresh();
                    cx.stop_propagation();
                }
            });
        }

        // The sheet with its soft shadow; over it the rows' trees and
        // where the mouse finds their icons; over those the count or the
        // icons, and last the rim.
        let bounds = paint::bounds(sheet, (0, 0), s);
        window.paint_shadows(
            bounds,
            gpui::Corners::all(px(self.radius)),
            &[BoxShadow {
                color: gpui::hsla(0., 0., 0., 0.35),
                offset: point(px(0.), px(0.5)),
                blur_radius: px(0.75),
                spread_radius: px(0.),
            }],
        );
        if let Some((r, a)) = laid.plate {
            window.paint_shadows(
                paint::bounds(r, (0, 0), s),
                gpui::Corners::all(px(place::PLATE_RADIUS)),
                &[BoxShadow {
                    color: gpui::hsla(0., 0., 0., 0.35 * a),
                    offset: point(px(0.), px(0.5)),
                    blur_radius: px(0.75),
                    spread_radius: px(0.),
                }],
            );
        }
        laid.picture.paint_under(window, cx);
        if let Some(list) = laid.list {
            window.with_content_mask(
                Some(ContentMask {
                    bounds: paint::bounds(list, (0, 0), s),
                }),
                |window| {
                    for slot in &mut laid.slots {
                        slot.paint(window, cx);
                    }
                },
            );
        }
        laid.picture.paint_over(window, cx);
        if self.moving {
            window.request_animation_frame();
        }
        drew(self.hwnd, window, cx);
    }
}
