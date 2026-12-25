//! What came in since you looked: one line under the top bar, which opens
//! into a row for each repo. Whether it shows is settled as a view opens
//! ([`glance`]); after that only its counts change.

use super::{Palette, day, glance};
use crate::motion;
use crate::scene::text::text;
use crate::state::AppState;
use crate::timeline::clock;
use gitstat_core::digest::{Counts, Digest, Part, RepoNews};
use gpui::{
    AnyElement, App, Hsla, IntoElement, MouseButton, ParentElement, Styled, Window, div,
    prelude::*, px,
};

/// The line's height and a row's, logical px.
const LINE: f32 = 35.0;
const ROW: f32 = 30.0;
/// The most rows it opens into.
const ROWS: usize = 8;

fn color(part: Part, p: &Palette) -> Hsla {
    match part {
        Part::Commits | Part::Branches => p.text,
        Part::Merged => p.purple,
        Part::Failing => p.red,
    }
}

/// How tall it is now, logical px, and what draws it; 0 and nothing when it
/// doesn't show. Not `live`, a flip draws it.
pub(super) fn part(
    state: &AppState,
    live: bool,
    p: &Palette,
    window: &Window,
    cx: &App,
) -> (f32, Option<AnyElement>) {
    let Some((out, open)) = glance::digest_open(window) else {
        return (0.0, None);
    };
    let digest = state.fleet.digest(glance::since());
    let (unfolded, rows) = glance::digest_rows();
    let shown = if open > 0.0 { rows } else { 0 };
    // Whole device px: what lies under it keeps together as it opens.
    let s = window.scale_factor();
    let height = ((LINE + open * shown as f32 * ROW) * out * s).round() / s;
    // One row says how many there is no room for.
    let named = match digest.repos.len() {
        n if n > shown => shown.saturating_sub(1),
        n => n,
    };
    let mut list: Vec<AnyElement> = digest.repos[..named]
        .iter()
        .enumerate()
        .map(|(i, news)| repo_row(i, news, state, live, p, cx))
        .collect();
    let more = digest.repos.len() - named;
    if shown > 0 && more > 0 {
        let words = match more {
            1 => "1 more repo".to_string(),
            n => format!("{n} more repos"),
        };
        list.push(
            div()
                .flex()
                .items_center()
                .h(px(ROW))
                .px_4()
                .text_xs()
                .text_color(p.muted)
                .child(text(words))
                .into_any_element(),
        );
    }
    let el = div()
        .relative()
        .size_full()
        .overflow_hidden()
        .child(line(digest, unfolded, live, p))
        .child(
            div()
                .absolute()
                .top(px(LINE))
                .left_0()
                .right_0()
                .children(list),
        )
        .child(
            div()
                .absolute()
                .bottom_0()
                .left_0()
                .right_0()
                .h(px(1.0))
                .bg(p.border),
        );
    (height, Some(el.into_any_element()))
}

fn line(digest: &Digest, unfolded: bool, live: bool, p: &Palette) -> AnyElement {
    let since = digest.since;
    let rows = digest.repos.len().min(ROWS);
    div()
        .id("digest")
        .absolute()
        .top_0()
        .left_0()
        .right_0()
        .h(px(LINE))
        .flex()
        .items_center()
        .gap_4()
        .px_4()
        .text_sm()
        .cursor_pointer()
        .child(motion::lit(p.wash(0.0), live))
        .child(
            div()
                .flex_none()
                .text_color(p.muted)
                .child(text(format!("Since {}", clock(since)))),
        )
        .child(div().flex_1().min_w_0().flex().gap_4().children(
            digest.counts.parts().into_iter().map(|(part, words)| {
                div()
                    .min_w_0()
                    .truncate()
                    .text_color(color(part, p))
                    .child(text(words))
            }),
        ))
        .child(
            div()
                .flex_none()
                .text_color(p.muted)
                .child(text(if unfolded { "▾" } else { "▸" })),
        )
        .on_click(move |_, window, cx| {
            if glance::unfold_digest((!unfolded).then_some(rows), cx) {
                window.refresh();
            }
        })
        .on_mouse_down(MouseButton::Right, move |_, window, cx| {
            cx.stop_propagation();
            day::copy_menu(Some(since), window, cx);
        })
        .into_any_element()
}

/// `12 commits on 2 branches`, then what was merged and what fails.
fn said(counts: &Counts) -> Vec<(Part, String)> {
    let mut parts = counts.parts();
    let branches = parts.iter().position(|(part, _)| *part == Part::Branches);
    if let Some(i) = branches {
        let (_, branches) = parts.remove(i);
        if counts.branches > 1
            && let Some((_, commits)) = parts.first_mut()
        {
            commits.push_str(&format!(" on {branches}"));
        }
    }
    parts
}

/// One repo's share: a click glides its tree to the oldest commit you
/// haven't seen.
fn repo_row(
    index: usize,
    news: &RepoNews,
    state: &AppState,
    live: bool,
    p: &Palette,
    cx: &App,
) -> AnyElement {
    let (path, name) = state.fleet.places.get(&news.repo).cloned().unzip();
    let name = name.unwrap_or_else(|| news.repo.clone());
    let status = path
        .as_ref()
        .and_then(|path| state.statuses.iter().find(|s| s.path == *path));
    let (oldest, since) = (
        news.oldest.clone(),
        state.fleet.digest(glance::since()).since,
    );
    div()
        .id(("digest-repo", index))
        .flex()
        .items_center()
        .gap_2()
        .h(px(ROW))
        .px_4()
        .text_sm()
        .cursor_pointer()
        .child(motion::lit(p.wash(0.0), live))
        .child(match status {
            Some(s) => crate::repo_marks::global_mark(s, 16.0, super::status_color(s, p), cx),
            None => div().flex_none().size(px(16.0)).into_any_element(),
        })
        .child(
            div()
                .flex_none()
                .max_w(gpui::relative(0.25))
                .truncate()
                .text_color(p.text)
                .child(text(name)),
        )
        .children(said(&news.counts).into_iter().map(|(part, words)| {
            let color = match part {
                Part::Commits => p.muted,
                part => color(part, p),
            };
            div()
                .min_w_0()
                .truncate()
                .text_color(color)
                .child(text(words))
        }))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_xs()
                .text_color(p.muted)
                .child(text(news.newest.clone())),
        )
        .on_click(move |_, window, cx| {
            if let Some(path) = &path {
                glance::show_commit(path, (oldest.as_deref(), since), window, cx);
            }
        })
        .into_any_element()
}
