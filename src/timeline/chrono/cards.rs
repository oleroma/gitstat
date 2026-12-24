//! The chronology's cards: side by side, and stacks shown as decks.

use super::*;

/// A card under an open row's tree: the commits it holds, newest first
/// (more than one, it is a stack), and where it is, px from the strip's
/// left end: its left edge, and where its stems meet its top.
#[derive(Clone, Debug, PartialEq)]
pub struct Group {
    pub rows: Vec<usize>,
    pub left: f32,
    pub attach: f32,
    /// Which of `rows` its card shows.
    pub shown: usize,
}

/// Where a deck goes, px down and along the strip, how tall it is, and
/// how solid.
#[derive(Clone, Copy)]
pub(super) struct Place {
    pub left: f32,
    pub top: f32,
    pub h: f32,
    pub alpha: f32,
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
            shown: 0,
        });
    }
    out
}

/// The cards along a strip laid out in slots: one for each slot, holding
/// exactly the commits in it (a commit, or a day's, week's, month's or
/// year's), never merged with a neighbour's however near.
pub fn slot_groups(dots: &[(usize, f32)], width: f32) -> Vec<Group> {
    let mut dots: Vec<(usize, f32)> = dots
        .iter()
        .copied()
        .filter(|&(_, x)| x > -CARD_W && x < width + CARD_W)
        .collect();
    dots.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
    let mut out: Vec<Group> = Vec::new();
    for (row, x) in dots {
        if let Some(g) = out.last_mut()
            && (g.attach - x).abs() < 1.0
        {
            g.rows.push(row);
            continue;
        }
        out.push(Group {
            rows: vec![row],
            left: x - CARD_W / 2.0,
            attach: x,
            shown: 0,
        });
    }
    out
}

impl Timelines {
    /// Which of a stack's commits its card shows: the newest until Ctrl+
    /// wheel flips it.
    pub(in crate::timeline) fn picked(&self, g: &RepoGraph, gr: &Group) -> usize {
        gr.rows
            .first()
            .and_then(|&row| g.commits.get(row))
            .and_then(|c| self.chrono_pick.get(&c.id))
            .map_or(0, |&k| k.min(gr.rows.len().saturating_sub(1)))
    }

    /// Puts the `k`th commit of the stack led by `lead` on top.
    pub(in crate::timeline) fn pick(&mut self, lead: &str, k: usize, cx: &mut Context<Self>) {
        if self.chrono_pick.get(lead).copied().unwrap_or(0) != k {
            self.chrono_pick.insert(lead.to_string(), k);
            cx.notify();
        }
    }

    /// Ctrl+wheel on a card: flips its stack by `dy` px of wheel, a
    /// commit a notch, newer up.
    pub(in crate::timeline) fn flip(
        &mut self,
        lead: &str,
        len: usize,
        dy: f32,
        cx: &mut Context<Self>,
    ) {
        self.chrono_flip += dy;
        let steps = (self.chrono_flip / FLIP_NOTCH).trunc();
        if steps == 0.0 {
            return;
        }
        self.chrono_flip -= steps * FLIP_NOTCH;
        let k = self.chrono_pick.get(lead).copied().unwrap_or(0) as i64;
        let to = (k - steps as i64).clamp(0, len.saturating_sub(1) as i64) as usize;
        if to as i64 != k {
            self.chrono_pick.insert(lead.to_string(), to);
            cx.notify();
        }
    }

    /// The cards under `path`'s open row: `top` px down the strip, at
    /// `alpha`. Side by side each is a deck (see [`Timelines::deck_card`]),
    /// growing from a card's height as the layout changes; in time each
    /// shows one commit of its stack, flipped by Ctrl+wheel, and a stack's
    /// count zooms in on it. Also whether a deck glides.
    pub(in crate::timeline) fn chrono_cards(
        &self,
        this: &Entity<Timelines>,
        d: Draw,
        groups: &[Group],
        top: f32,
        width: f32,
        alpha: f32,
    ) -> (Vec<AnyElement>, bool) {
        let Draw { g, colors, p, .. } = d;
        let web = g.info.web.as_deref();
        let w = CARD_W - PLATE * PLATES;
        let h = CARD_H - PLATE * PLATES;
        let mut out = Vec::new();
        let mut moving = false;
        // Side by side, decks, as tall as the layout has come.
        let (scale, _) = self.scale(crate::motion::now());
        if self.ruler.level.is_some()
            && let Some(slots) = scale.slots.clone()
        {
            let tall = CARD_H + (DECK_H - CARD_H) * scale.slotted();
            for gr in groups {
                if gr.left >= width || gr.left + CARD_W <= 0.0 || gr.rows.is_empty() {
                    continue;
                }
                let slot = slots.row_of(moment(g, gr.rows[0])).copied();
                let place = Place {
                    left: gr.left,
                    top,
                    h: tall,
                    alpha,
                };
                let (deck, glides) = self.deck_card(this, d, &gr.rows, slot, place);
                out.push(deck);
                moving |= glides;
            }
            return (out, moving);
        }
        for gr in groups {
            if gr.left >= width || gr.left + CARD_W <= 0.0 {
                continue;
            }
            let (Some(&lead_row), Some(&row)) = (gr.rows.first(), gr.rows.get(gr.shown)) else {
                continue;
            };
            let (Some(lead), Some(c)) = (g.commits.get(lead_row), g.commits.get(row)) else {
                continue;
            };
            let (lead, id) = (lead.id.clone(), c.id.clone());
            let mut lines = self
                .commit_card(d, row, CardText::Short(2))
                .unwrap_or_default();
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
            let left = gr.left;
            let (_, natural) = self.chrono_cards.get(&id).copied().unwrap_or_default();
            let max = (natural - (h - 2.0 * CARD_PAD)).max(0.0);
            let scroll = 0.0;
            let n = gr.rows.len();
            let (measure, scroller, zoomer) = (this.clone(), this.clone(), this.clone());
            let (measured_id, flip_lead) = (id.clone(), lead.clone());
            let attach = gr.attach;
            // The plates behind a stack, farthest first.
            let plates = (1..=(n - 1).min(PLATES as usize)).rev().map(|k| {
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
                .right(px(CARD_PAD + 18.0))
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
                            measure.update(cx, |t, cx| {
                                let e = t.chrono_cards.entry(measured_id.clone()).or_default();
                                if (e.1 - natural).abs() > 0.5 {
                                    e.1 = natural;
                                    cx.notify();
                                }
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
                    let above = (scroll / super::super::FADE).clamp(0.0, 1.0);
                    let below = ((max - scroll) / super::super::FADE).clamp(0.0, 1.0);
                    super::super::fade_ends(bounds, surface, (above, below), true, window);
                },
            )
            .absolute()
            .inset_0();
            // Its corner: its place in its stack.
            let corner = div()
                .absolute()
                .top(px(4.0))
                .right(px(4.0))
                .flex()
                .flex_col()
                .items_end()
                .gap_1()
                .when(n > 1, |d| {
                    d.child(
                        div()
                            .id(ElementId::Name(format!("chrono-stack-{lead}").into()))
                            .px_1()
                            .rounded_sm()
                            .bg(p.hover)
                            .text_xs()
                            .text_color(p.muted)
                            .cursor_pointer()
                            .child(format!("{}/{n}", gr.shown + 1))
                            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| {
                                cx.stop_propagation()
                            })
                            .on_click(move |_, _, cx| {
                                zoomer.update(cx, |t, cx| {
                                    t.zoom(Axis::Panel, 3.0, attach, width, cx)
                                });
                            }),
                    )
                });
            let card = div()
                .id(ElementId::Name(format!("chrono-card-{lead}").into()))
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
                .on_scroll_wheel(move |ev: &ScrollWheelEvent, _, cx: &mut App| {
                    let d = f32::from(ev.delta.pixel_delta(px(FLIP_NOTCH)).y);
                    if ev.modifiers.control {
                        // Flips through the stack.
                        cx.stop_propagation();
                        scroller.update(cx, |t, cx| t.flip(&flip_lead, n, d, cx));
                    }
                })
                .child(content)
                .child(ends)
                .child(corner);
            let el = div()
                .absolute()
                .left(px(left))
                .top(px(top))
                .w(px(w + PLATE * PLATES))
                .h(px(h + PLATE * PLATES))
                .opacity(alpha)
                .children(plates)
                .child(card)
                .into_any_element();
            out.push(el);
        }
        (out, moving)
    }

    /// The cards' commits' messages and line stats, asked for once. Only
    /// for the ones on screen: each message is a git call.
    pub(in crate::timeline) fn want_cards(
        &mut self,
        path: &Path,
        rows: &[usize],
        cx: &mut Context<Self>,
    ) {
        for &row in rows {
            self.request_message(path, row, cx);
        }
        self.want_stats(path, rows, cx);
    }
}

/// A commit's lines added and removed as `n` blocks `size` px square, as
/// GitHub shows them: green for added, red for removed, grey for the rest
/// of a small change.
pub(in crate::timeline) fn diff_blocks(
    stat: Option<Stat>,
    n: u32,
    size: f32,
    colors: &Colors,
    p: &Palette,
) -> AnyElement {
    let (green, red) = match stat {
        Some(s) if s.added + s.removed > 0 => {
            let total = s.added + s.removed;
            // A small change fills only some of the blocks.
            let filled = (n as f32 * (total as f32 / 50.0).min(1.0)).ceil().max(1.0) as u32;
            let green = ((s.added as f32 / total as f32) * filled as f32).round() as u32;
            (green, filled - green)
        }
        _ => (0, 0),
    };
    div()
        .flex()
        .flex_none()
        .gap(px(1.0))
        .children((0..n).map(|i| {
            let color = if i < green {
                colors.added
            } else if i < green + red {
                colors.removed
            } else {
                p.hover
            };
            div().size(px(size)).rounded(px(1.0)).bg(color)
        }))
        .into_any_element()
}

/// The stack view's head line: the repo, the count and ✕.
pub(super) const STACK_HEAD: f32 = 26.0;

/// A folded commit's line in the stack view.
pub(super) const STACK_LINE: f32 = 22.0;

impl Timelines {
    /// A stack's card side by side, as a deck: its slot's name and how
    /// many commits it holds, where in the slot each was made, then the
    /// picked commit open in a frame of fixed height, the three newer
    /// commits' lines over it and the older ones' under it, fading away
    /// from it. Ctrl+wheel flips it, a click on a line picks that commit,
    /// and a click anywhere else on it (not a drag) opens its slot into
    /// the slots under it, right in the timeline. Also whether its deck
    /// glides.
    pub(super) fn deck_card(
        &self,
        this: &Entity<Timelines>,
        d: Draw,
        rows: &[usize],
        slot: Option<SlotRow>,
        Place {
            left,
            top,
            h,
            alpha,
        }: Place,
    ) -> (AnyElement, bool) {
        let Draw { g, path, colors, p } = d;
        let n = rows.len();
        let lead = g.commits[rows[0]].id.clone();
        let pick = self
            .chrono_pick
            .get(&lead)
            .copied()
            .unwrap_or(0)
            .min(n.saturating_sub(1));
        // The stack's biggest change, which each one's size is set beside.
        let biggest = rows
            .iter()
            .filter_map(|&r| self.stats.get(&g.commits[r].id))
            .map(|s| s.added + s.removed)
            .max()
            .unwrap_or(0);
        let items: Vec<AnyElement> = rows
            .iter()
            .enumerate()
            .map(|(k, &row)| {
                if k == pick {
                    self.deck_open(d, row, n, biggest)
                } else {
                    self.deck_line(this, d, row, k, pick, &lead)
                }
            })
            .collect();
        // Where in time each of its commits is, between its oldest and its
        // newest: the one picked lit.
        let times: Vec<(i64, Hsla)> = rows
            .iter()
            .map(|&r| (g.commits[r].time, colors.node(g, r)))
            .collect();
        let span = deck_span(times, pick, p.muted);
        let (body, moving) = self.deck(this, d, &lead, rows, pick, items);
        let opens = slot.filter(SlotRow::opens);
        let head = deck_head(slot, n, p);
        let (opener, scroller, flip_lead) = (this.clone(), this.clone(), lead.clone());
        let (maxer, max_path) = (this.clone(), path.to_path_buf());
        let open_path = path.to_path_buf();
        let ids: Vec<String> = rows.iter().map(|&r| g.commits[r].id.clone()).collect();
        let card = div()
            .id(ElementId::Name(format!("deck-{lead}").into()))
            .absolute()
            .left(px(left))
            .top(px(top))
            .w(px(CARD_W))
            .h(px(h))
            .flex()
            .flex_col()
            .pb(px(CARD_PAD))
            .rounded_md()
            .border_1()
            .border_color(p.border)
            .bg(p.surface)
            .overflow_hidden()
            .opacity(alpha)
            .when(opens.is_some(), |d| d.cursor_pointer())
            .on_scroll_wheel(move |ev: &ScrollWheelEvent, _, cx: &mut App| {
                // Ctrl+wheel flips the deck; the plain wheel is the panel's.
                if ev.modifiers.control {
                    cx.stop_propagation();
                    let d = f32::from(ev.delta.pixel_delta(px(FLIP_NOTCH)).y);
                    scroller.update(cx, |t, cx| t.flip(&flip_lead, n, d, cx));
                }
            })
            // A right click opens its top commit whole, over the strip.
            .on_mouse_down(gpui::MouseButton::Right, move |_, _, cx| {
                cx.stop_propagation();
                maxer.update(cx, |t, cx| t.toggle_maxed(&max_path, ids.clone(), cx));
            })
            // A double click opens its slot, around the commit on top.
            .on_mouse_down(gpui::MouseButton::Left, move |e, _, cx| {
                let Some(r) = slot.filter(|_| e.click_count >= 2) else {
                    return;
                };
                cx.stop_propagation();
                opener.update(cx, |t, cx| {
                    t.stack_double(Axis::Panel, &open_path, r.level, r.start, cx);
                });
            })
            .child(head)
            .child(div().h(px(DECK_SPAN)).px(px(CARD_PAD)).child(span))
            .child(body)
            .into_any_element();
        (card, moving)
    }

    /// A deck's picked commit, open: how big a change it is beside the
    /// stack's biggest, its card's lines and where it is on the web.
    pub(super) fn deck_open(&self, d: Draw, row: usize, n: usize, biggest: u32) -> AnyElement {
        let Draw { g, colors, p, .. } = d;
        let c = &g.commits[row];
        let color = colors.node(g, row);
        let mut lines = self
            .commit_card(d, row, CardText::Short(3))
            .unwrap_or_default();
        if let Some(web) = &g.info.web {
            let url = format!("{web}/commit/{}", c.id);
            lines.push(
                div()
                    .flex()
                    .child(
                        div()
                            .id(ElementId::Name(format!("deck-web-{}", c.id).into()))
                            .text_color(colors.trunk)
                            .cursor_pointer()
                            .hover(|d| d.underline())
                            .on_click(move |_, _, cx| {
                                cx.stop_propagation();
                                cx.open_url(&url);
                            })
                            .child(if web.contains("github.com") {
                                "Open on GitHub ↗"
                            } else {
                                "Open in the browser ↗"
                            }),
                    )
                    .into_any_element(),
            );
        }
        // How big a change it is, at a glance: its lines added and
        // removed as blocks, and its size beside the stack's biggest.
        let stat = self.stats.get(&c.id).copied();
        let changed = stat.map_or(0, |s| s.added + s.removed);
        let share = if biggest > 0 {
            changed as f32 / biggest as f32
        } else {
            0.0
        };
        let graphic = div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(diff_blocks(stat, 10, 8.0, colors, p))
                    .child(div().text_xs().text_color(p.muted).child(
                        stat.map_or_else(String::new, |s| {
                            format!("{} file{}", s.files, if s.files == 1 { "" } else { "s" })
                        }),
                    )),
            )
            .when(n > 1, |d| {
                d.child(
                    div().h(px(3.0)).w_full().rounded_full().bg(p.hover).child(
                        div()
                            .h_full()
                            .rounded_full()
                            .bg(color)
                            .w(gpui::relative(share.clamp(0.02, 1.0))),
                    ),
                )
            });
        div()
            .flex()
            .flex_col()
            .gap_1()
            .p(px(CARD_PAD))
            .child(graphic)
            .children(lines)
            .into_any_element()
    }

    /// One of a deck's other commits, as a line: a click picks it.
    pub(super) fn deck_line(
        &self,
        this: &Entity<Timelines>,
        d: Draw,
        row: usize,
        k: usize,
        pick: usize,
        lead: &str,
    ) -> AnyElement {
        let Draw { g, colors, p, .. } = d;
        let unix_now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs() as i64);
        let c = &g.commits[row];
        let color = colors.node(g, row);
        let picker = this.clone();
        let lead = lead.to_string();
        // Set back behind the frame: further in and fainter the
        // farther it is from it, its words still readable.
        let far = (k as i64 - pick as i64).unsigned_abs() as f32;
        let (inset, fade) = ((far * 4.0).min(16.0), (1.0 - 0.18 * far).max(0.35));
        div()
            .id(ElementId::Name(format!("deck-line-{}", c.id).into()))
            .h(px(STACK_LINE))
            .mx(px(inset))
            .flex()
            .items_center()
            .gap_2()
            .px(px(CARD_PAD))
            .rounded_md()
            .border_1()
            .border_color(p.border)
            .bg(p.bg)
            .opacity(fade)
            .cursor_pointer()
            .hover(|d| d.opacity(1.0))
            .child(crate::motion::lit(p.wash(5.0), true))
            .child(div().size(px(7.0)).rounded_full().bg(color).flex_none())
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .text_xs()
                    .text_color(p.text)
                    .child(c.subject.clone()),
            )
            .child(diff_blocks(
                self.stats.get(&c.id).copied(),
                5,
                5.0,
                colors,
                p,
            ))
            .child(
                div()
                    .flex_none()
                    .text_xs()
                    .text_color(p.muted)
                    .child(crate::history::ago(unix_now, c.time)),
            )
            .on_click(move |_, _, cx| {
                cx.stop_propagation();
                picker.update(cx, |t, cx| {
                    if !t.chrono_was_drag() {
                        t.pick(&lead, k, cx);
                    }
                });
            })
            .into_any_element()
    }

    /// A deck: the picked commit open in a frame of fixed height whose top
    /// never moves, three lines down under the three newer commits'
    /// lines, the older ones' lines under it. A flip only swaps what the
    /// frame shows; the lines glide to their new places, under the frame
    /// where they cross it. The commit shows cut to the frame, each line
    /// ended with "…": the wheel is the panel's, and a right click opens
    /// the commit whole.
    pub(super) fn deck(
        &self,
        this: &Entity<Timelines>,
        d: Draw,
        lead: &str,
        rows: &[usize],
        pick: usize,
        items: Vec<AnyElement>,
    ) -> (AnyElement, bool) {
        let Draw {
            path, colors, p, ..
        } = d;
        let now = crate::motion::now();
        let row = STACK_LINE + DECK_GAP;
        let top = DECK_AROUND * row;
        let height = DECK_FRAME;
        let body = top + height + DECK_GAP + DECK_AROUND * row;
        let (shown, moving) = {
            let mut glides = self.chrono_glides.borrow_mut();
            let gl = glides.entry(lead.to_string()).or_insert(Glide {
                from: pick as f32,
                to: pick,
                start: now,
            });
            if gl.to != pick {
                gl.from = gl.pick(now).0;
                gl.to = pick;
                gl.start = now;
            }
            gl.pick(now)
        };
        let mut lines = Vec::new();
        let mut card = None;
        for (k, item) in items.into_iter().enumerate() {
            if k == pick {
                card = Some(item);
                continue;
            }
            // Newer above the frame, a line apart; older under it. Those
            // crossing it pass under it.
            let d = k as f32 - shown;
            let y = if d <= 0.0 {
                top + d * row
            } else {
                top + height + DECK_GAP + (d - 1.0) * row
            };
            if y + STACK_LINE < 0.0 || y > body {
                continue;
            }
            lines.push(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .top(px(y))
                    .child(item)
                    .into_any_element(),
            );
        }
        let edge = rows
            .get(pick)
            .and_then(|&r| Some(colors.node(self.slots.get(path)?.graph.as_ref()?, r)))
            .unwrap_or(p.border);
        let glow = rows
            .get(pick)
            .and_then(|&r| {
                Some(
                    self.slots
                        .get(path)?
                        .graph
                        .as_ref()?
                        .commits
                        .get(r)?
                        .id
                        .clone(),
                )
            })
            .map_or(0.0, |id| self.focus_glow(&id, now));
        // The picked commit's card and those a flip away; the lines around
        // it show only their stats.
        let near = |by: usize| {
            let from = pick.saturating_sub(by);
            rows[from.min(rows.len())..(pick + by + 1).min(rows.len())].to_vec()
        };
        let (wanted, lined) = (near(1), near(DECK_AROUND as usize + 1));
        let (wanter, want_path) = (this.clone(), path.to_path_buf());
        let frame = card.map(|card| {
            div()
                .id(ElementId::Name(format!("deck-frame-{lead}").into()))
                .absolute()
                .left_0()
                .right_0()
                .top(px(top))
                .h(px(height))
                .overflow_hidden()
                .rounded_md()
                .border_1()
                .border_color(edge.opacity(0.7))
                .bg(p.bg)
                .shadow_md()
                .child(card)
                // Opened around it: a ring that fades.
                .when(glow > 0.0, |d| {
                    d.child(
                        div()
                            .absolute()
                            .inset_0()
                            .rounded_md()
                            .border_2()
                            .border_color(edge.opacity(glow)),
                    )
                })
        });
        let deck = div()
            .relative()
            .h(px(body))
            .overflow_hidden()
            .children(lines)
            .children(frame)
            .child(
                canvas(
                    move |_, _, cx| {
                        wanter.update(cx, |t, cx| {
                            t.want_cards(&want_path, &wanted, cx);
                            t.want_stats(&want_path, &lined, cx);
                        });
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            )
            .into_any_element();
        (deck, moving)
    }
}

/// A deck's heading: named by its slot, with how many commits it holds;
/// one that opens says so.
pub(super) fn deck_head(slot: Option<SlotRow>, n: usize, p: &Palette) -> gpui::Div {
    let opens = slot.filter(SlotRow::opens);
    let title = match slot {
        Some(r) => {
            let (words, _, span) = slot_words(r.level, r.start, offset_at(r.start));
            if span.is_empty() {
                words
            } else {
                format!("{words} · {span}")
            }
        }
        None => String::new(),
    };
    div()
        .h(px(STACK_HEAD))
        .flex()
        .items_center()
        .gap_2()
        .px(px(CARD_PAD))
        .text_xs()
        .text_color(p.muted)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .child(title),
        )
        .child(
            div()
                .flex_none()
                .child(format!("{n} commit{}", if n == 1 { "" } else { "s" })),
        )
        .when(opens.is_some(), |d| d.child(div().flex_none().child("▸")))
}

/// A deck's line of time: where each of its commits is, between its
/// oldest and its newest, the picked one lit.
pub(super) fn deck_span(times: Vec<(i64, Hsla)>, pick: usize, muted: Hsla) -> AnyElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let (lo, hi) = times
                .iter()
                .fold((i64::MAX, i64::MIN), |(lo, hi), &(t, _)| {
                    (lo.min(t), hi.max(t))
                });
            let (l, r) = (
                f32::from(bounds.left()) + 5.0,
                f32::from(bounds.right()) - 5.0,
            );
            let y = f32::from(bounds.center().y);
            let s = window.scale_factor();
            let y = super::super::ink::pos(s, y, 1.0);
            super::super::ink::line(window, (l, y), (r, y), 1.0, muted.opacity(0.35), None);
            for (k, &(time, color)) in times.iter().enumerate() {
                let at = if hi > lo {
                    (hi - time) as f32 / (hi - lo) as f32
                } else {
                    0.0
                };
                // Newest at the right, as on the timeline.
                let x = r - (r - l) * at;
                let rad = if k == pick { 4.0 } else { 2.5 };
                super::super::ink::circle(window, (x, y), rad, Some(color), None);
            }
        },
    )
    .h(px(DECK_SPAN - 4.0))
    .w_full()
    .into_any_element()
}
