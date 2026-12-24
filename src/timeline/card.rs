//! A commit's hover card: its message, change size and refs.

use super::*;

/// Lines of a message body a card shows at most; longer ones end in "…".
pub(super) const BODY_LINES: usize = 24;

/// How far a card's Consolas glyph advances, logical px at its text size
/// (0.55 em of 12 px).
pub(super) const CARD_MONO_ADVANCE: f32 = 6.6;

/// Characters of one body line a card shows at most.
pub(super) const BODY_LINE_CHARS: usize = 400;

/// A message's subject, its first paragraph joined into one line as git
/// does, and its body's lines after the blank line; `capped`, at most
/// `BODY_LINES` of them.
pub(super) fn message_parts(message: &str, capped: bool) -> (String, Vec<String>) {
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
pub(super) fn wip_card(g: &RepoGraph, colors: &Colors, p: &Palette) -> Vec<AnyElement> {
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

/// Which of a commit card's lines show, and how.
#[derive(Clone, Copy)]
pub(super) enum CardText {
    /// The hover card: the id beside the subject, and "Copied" under them
    /// once the id is copied.
    Hover,
    /// An open row's cell, which shows the id on its first line: the
    /// subject alone, and the whole body.
    Cell,
    /// Cut to a card of fixed size: each line one line, cut off with "…",
    /// and at most this many lines of the message's body.
    Short(usize),
}

impl Timelines {
    /// The card for the dot under the mouse, drawn above everything once
    /// the mouse has settled, beside the dot rather than over it.
    pub fn hover_card(&self, p: &Palette, window: Option<isize>, cx: &App) -> Option<AnyElement> {
        let (card, h) = self.card_for(p, window, cx)?;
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
        let colors = Colors::new(p);
        let d = Draw {
            g,
            path: &h.repo,
            colors: &colors,
            p,
        };
        let card = match h.dot {
            Dot::Commit(row) => self.commit_card(d, row, CardText::Hover)?,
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

    /// A commit card's lines, as `text` asks for them.
    pub(super) fn commit_card(
        &self,
        d: Draw,
        row: usize,
        text: CardText,
    ) -> Option<Vec<AnyElement>> {
        let Draw {
            g,
            path: repo,
            colors,
            p,
        } = d;
        // A cell's (and a short card's) row line shows the id, so the card
        // leaves it out.
        let cell = match text {
            CardText::Hover => false,
            CardText::Cell | CardText::Short(_) => true,
        };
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
        let stat = match self.stats.get(&c.id) {
            Some(s) => Some(format!(
                "+{} −{} in {} file{}",
                s.added,
                s.removed,
                s.files,
                if s.files == 1 { "" } else { "s" }
            )),
            // No clone to read it from: it will never come.
            None if crate::github::remote_slug(repo).is_some() => None,
            None => Some("…".to_string()),
        };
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
        if let CardText::Short(n) = text {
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
            out.extend(stat.map(|stat| {
                one(div().text_color(p.muted))
                    .child(stat)
                    .into_any_element()
            }));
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
        lines.push(
            div()
                .text_color(p.muted)
                .child(format!(
                    "{} · {} ago · {} UTC",
                    c.author,
                    history::ago(now, c.time),
                    history::utc(c.time)
                ))
                .into_any_element(),
        );
        lines.extend(stat.map(|stat| div().text_color(p.muted).child(stat).into_any_element()));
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
        lines.extend(
            c.session
                .as_ref()
                .map(|url| session_link(url, &c.id, colors)),
        );
        Some(lines)
    }
}

/// Opens the page of the agent's session a commit was made in.
fn session_link(url: &str, commit: &str, colors: &Colors) -> AnyElement {
    let url = url.to_string();
    div()
        .flex()
        .child(
            div()
                .id(gpui::ElementId::Name(format!("session-{commit}").into()))
                .text_color(colors.trunk)
                .cursor_pointer()
                .hover(|d| d.underline())
                // The row under it doesn't close on a click here.
                .occlude()
                .on_click(move |_, _, cx| cx.open_url(&url))
                .child("Open session ↗"),
        )
        .into_any_element()
}
