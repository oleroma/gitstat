//! A commit opened whole: a right click on a stack's card (a deck in the
//! panel, a cell in the window's side by side) opens the commit on its top
//! over the whole column (in the panel, over the repo's strip), with its
//! whole message and the files it changed, read on with the wheel.
//! Ctrl+wheel still flips the stack under it; a right click closes it.

use super::card::CardText;
use super::chrono::{FLIP_NOTCH, diff_blocks};
use super::column::STATS_RETRY;
use super::{Colors, Draw, Scroll, Timelines, rolled, scrolled};
use crate::history::{self, FileStat};
use crate::motion::{PLACE_EPS, Step, now, step_of};
use crate::view::Palette;
use gpui::{
    AnyElement, App, AppContext, Context, ElementId, Entity, InteractiveElement, IntoElement,
    MouseButton, ParentElement, ScrollWheelEvent, StatefulInteractiveElement, Styled, canvas, div,
    prelude::FluentBuilder, px,
};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// The commit open whole: whose, the stack it is on top of (its commits'
/// ids, newest first; the first leads it), how far it is read down, and
/// how tall it and its view are.
pub(super) struct Maxed {
    pub path: PathBuf,
    pub ids: Vec<String>,
    pub scroll: f32,
    /// How it gets there, while it is on its way.
    pub rolling: Option<Scroll>,
    pub tall: f32,
    pub seen: f32,
}

/// Px the wheel reads a notch.
const NOTCH: f32 = 48.0;

impl Timelines {
    /// A right click on a stack of `path`'s commits (`ids`, newest first):
    /// opens its top commit whole, or closes the one open.
    pub(super) fn toggle_maxed(&mut self, path: &Path, ids: Vec<String>, cx: &mut Context<Self>) {
        if ids.is_empty() || self.maxed.as_ref().is_some_and(|m| m.path == path) {
            self.maxed = None;
        } else {
            self.maxed = Some(Maxed {
                path: path.to_path_buf(),
                ids,
                scroll: 0.0,
                rolling: None,
                tall: 0.0,
                seen: 0.0,
            });
        }
        cx.notify();
    }

    /// Reads the files commit `id` of `path` changed, once.
    fn want_files(&mut self, path: &Path, id: &str, cx: &mut Context<Self>) {
        if crate::github::remote_slug(path).is_some()
            || self.files.contains_key(id)
            || !self.files_pending.insert(id.to_string())
        {
            return;
        }
        let (repo, key, id) = (path.to_path_buf(), id.to_string(), id.to_string());
        let task = cx.background_spawn(async move { history::files(&repo, &key) });
        let retry = cx.background_executor().clone();
        cx.spawn(async move |this, cx| {
            let result = task.await;
            // Git failed (busy, timed out): asked again a little later,
            // rather than none for good.
            if result.is_err() {
                retry.timer(STATS_RETRY).await;
            }
            Self::land(this, cx, move |this, cx| {
                this.files_pending.remove(&id);
                if let Ok(files) = result {
                    this.files.insert(id, Arc::new(files));
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The wheel on the open commit: Ctrl flips its stack, else it reads
    /// on down it.
    fn maxed_wheel(&mut self, dy: f32, ctrl: bool, step: Step, cx: &mut Context<Self>) {
        let Some(m) = self.maxed.as_mut() else {
            return;
        };
        if ctrl {
            let (lead, n) = (m.ids[0].clone(), m.ids.len());
            m.scroll = 0.0;
            m.rolling = None;
            self.flip(&lead, n, dy, cx);
            return;
        }
        let max = (m.tall - m.seen).max(0.0);
        let to = (m.scroll - dy * NOTCH / FLIP_NOTCH).clamp(0.0, max);
        if (to - m.scroll).abs() > 0.01 {
            m.rolling = rolled(to, (m.scroll, m.rolling), PLACE_EPS, step, now());
            m.scroll = to;
            cx.notify();
        }
    }

    /// The commit open whole is being scrolled.
    pub(super) fn maxed_moving(&self, now: std::time::Instant) -> bool {
        self.maxed
            .as_ref()
            .is_some_and(|m| scrolled(m.scroll, m.rolling, PLACE_EPS, now).1)
    }

    /// `path`'s commit open whole, filling what holds it, or `None`.
    pub(super) fn maxed_view(&self, this: &Entity<Timelines>, d: Draw) -> Option<AnyElement> {
        let Draw { g, path, colors, p } = d;
        let m = self.maxed.as_ref().filter(|m| m.path == path)?;
        let n = m.ids.len();
        let pick = self
            .chrono_pick
            .get(&m.ids[0])
            .copied()
            .unwrap_or(0)
            .min(n - 1);
        let id = m.ids[pick].clone();
        let row = g.commits.iter().position(|c| c.id == id)?;
        let c = &g.commits[row];
        let color = colors.node(g, row);
        let stat = self.stats.get(&id).copied();
        let mut lines = self.commit_card(d, row, CardText::Cell)?;
        // Where it is in its stack, and its change at a glance.
        let head = div()
            .flex()
            .items_center()
            .gap_2()
            .child(
                div()
                    .font_family("Consolas")
                    .text_color(color)
                    .child(c.short().to_string()),
            )
            .child(diff_blocks(stat, 16, 9.0, colors, p))
            .child(div().flex_1())
            .when(n > 1, |d| {
                d.child(
                    div()
                        .text_color(p.muted)
                        .child(format!("{} of {n} · Ctrl+wheel flips", pick + 1)),
                )
            })
            .child(div().text_color(p.muted).child("right click closes"));
        lines.insert(0, head.into_any_element());
        // The files it changed, each one's lines as a bar beside the
        // biggest change.
        if let Some(files) = self.files.get(&id).filter(|f| !f.is_empty()) {
            let most = files
                .iter()
                .filter_map(|f| f.lines.map(|(a, r)| a + r))
                .max()
                .unwrap_or(0)
                .max(1);
            lines.push(
                div()
                    .pt_2()
                    .text_color(p.muted)
                    .child(format!(
                        "{} file{} changed",
                        files.len(),
                        if files.len() == 1 { "" } else { "s" }
                    ))
                    .into_any_element(),
            );
            lines.extend(files.iter().map(|f| file_line(f, most, colors, p)));
        }
        if let Some(web) = g.info.web.as_deref() {
            let url = format!("{web}/commit/{id}");
            lines.push(
                div()
                    .flex()
                    .pt_2()
                    .child(
                        div()
                            .id(ElementId::Name(format!("maxed-web-{id}").into()))
                            .text_color(colors.trunk)
                            .cursor_pointer()
                            .hover(|d| d.underline())
                            .on_click(move |_, _, cx| cx.open_url(&url))
                            .child(if web.contains("github.com") {
                                "Open on GitHub ↗"
                            } else {
                                "Open in the browser ↗"
                            }),
                    )
                    .into_any_element(),
            );
        }
        let (scroll, _) = scrolled(m.scroll, m.rolling, PLACE_EPS, now());
        let scroll = scroll.clamp(0.0, (m.tall - m.seen).max(0.0));
        let more = m.tall - m.seen - scroll > 0.5;
        let (wheel, closer, measure, wanter) =
            (this.clone(), this.clone(), this.clone(), this.clone());
        let (want_path, want_id) = (path.to_path_buf(), id.clone());
        let body = div()
            .absolute()
            .left_0()
            .right_0()
            .top(px(-scroll))
            .flex()
            .flex_col()
            .gap_1()
            .p_3()
            .text_xs()
            .text_color(p.text)
            .children(lines)
            .child(
                canvas(
                    move |b, _, cx| {
                        let tall = f32::from(b.size.height);
                        measure.update(cx, |t, cx| {
                            if let Some(m) = t.maxed.as_mut()
                                && (m.tall - tall).abs() > 0.5
                            {
                                m.tall = tall;
                                cx.notify();
                            }
                        });
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            );
        let seen = canvas(
            move |b, _, cx| {
                let seen = f32::from(b.size.height);
                wanter.update(cx, |t, cx| {
                    if let Some(m) = t.maxed.as_mut()
                        && (m.seen - seen).abs() > 0.5
                    {
                        m.seen = seen;
                        cx.notify();
                    }
                    t.want_cards(&want_path, &[row], cx);
                    t.want_files(&want_path, &want_id, cx);
                });
            },
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0();
        Some(
            div()
                .id(ElementId::Name(format!("maxed-{}", m.ids[0]).into()))
                .absolute()
                .inset_0()
                .overflow_hidden()
                .rounded_md()
                .border_1()
                .border_color(color.opacity(0.7))
                .bg(p.bg)
                .occlude()
                .on_scroll_wheel(move |e: &ScrollWheelEvent, _, cx: &mut App| {
                    cx.stop_propagation();
                    let dy = f32::from(e.delta.pixel_delta(px(FLIP_NOTCH)).y);
                    let ctrl = e.modifiers.control;
                    let step = step_of(e);
                    wheel.update(cx, |t, cx| t.maxed_wheel(dy, ctrl, step, cx));
                })
                .on_mouse_down(MouseButton::Right, move |_, _, cx| {
                    cx.stop_propagation();
                    closer.update(cx, |t, cx| {
                        t.maxed = None;
                        cx.notify();
                    });
                })
                .child(seen)
                .child(body)
                .when(more, |d| {
                    d.child(
                        div()
                            .absolute()
                            .left_0()
                            .right_0()
                            .bottom_0()
                            .h(px(28.0))
                            .bg(gpui::linear_gradient(
                                180.,
                                gpui::linear_color_stop(p.bg.opacity(0.0), 0.),
                                gpui::linear_color_stop(p.bg, 0.9),
                            )),
                    )
                })
                .into_any_element(),
        )
    }
}

/// One changed file: its lines added and removed as a bar sized against
/// the commit's biggest file, then its path.
fn file_line(f: &FileStat, most: u32, colors: &Colors, p: &Palette) -> AnyElement {
    let bar = match f.lines {
        Some((a, r)) => {
            let w = 60.0;
            let (ga, gr) = (w * a as f32 / most as f32, w * r as f32 / most as f32);
            div()
                .flex()
                .flex_none()
                .w(px(w))
                .h(px(6.0))
                .rounded_full()
                .bg(p.hover)
                .overflow_hidden()
                .child(div().h_full().w(px(ga)).bg(colors.added))
                .child(div().h_full().w(px(gr)).bg(colors.removed))
        }
        None => div()
            .flex_none()
            .w(px(60.0))
            .text_color(p.muted)
            .child("binary"),
    };
    let counts = f
        .lines
        .map_or_else(String::new, |(a, r)| format!("+{a} −{r}"));
    div()
        .flex()
        .items_center()
        .gap_2()
        .child(bar)
        .child(
            div()
                .flex_none()
                .w(px(64.0))
                .text_color(p.muted)
                .child(counts),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .child(f.path.clone()),
        )
        .into_any_element()
}
