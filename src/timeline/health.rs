//! A big mode column's health: what its header opens in place of its
//! commits. The repo's pull requests first, then its branches by fate,
//! how busy it has been, and how it stands against its remote.

use super::Colors;
use super::column::Glance;
use crate::clash::Sure;
use crate::flight::Pair;
use crate::git::RepoStatus;
use crate::github::{Checks, Mergeable, Pr, PrState, Review};
use crate::history;
use crate::motion::Rolling;
use crate::repo_graph::RepoGraph;
use crate::view::Palette;
use gpui::{AnyElement, Hsla, IntoElement, ParentElement, Styled, div, prelude::*, px};

/// Days the activity chart covers.
use gitstat_core::health::DAYS;
/// The activity chart's height, logical px.
const CHART: f32 = 44.0;
/// Merged pull requests listed under the open ones.
const MERGED: usize = 5;
/// Files named of a clash.
const CLASH_FILES: usize = 6;

/// The health view of `status`'s repo, as tall as its body, scrolling
/// down on its own.
pub(super) fn view(
    index: usize,
    status: &RepoStatus,
    g: Option<&RepoGraph>,
    (prs, clashes): (&[Pr], &[Pair]),
    p: &Palette,
    colors: &Colors,
    scroll: Rolling,
) -> gpui::Stateful<gpui::Div> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    let mut out = div()
        .id(("column-health", index))
        .absolute()
        .inset_0()
        // Scrolled by `scroll`, not by GPUI: it glides.
        .overflow_y_hidden()
        .track_scroll(&scroll.scroll)
        .on_scroll_wheel(move |e, window, cx| {
            // Sideways it turns the table, as over the commits.
            let d = e.delta.pixel_delta(window.line_height());
            if e.modifiers.shift || d.x.abs() > d.y.abs() {
                return;
            }
            cx.stop_propagation();
            scroll.turned_list(e, window);
        })
        .bg(p.surface)
        .text_xs()
        .text_color(p.text)
        .px(px(14.))
        .py(px(10.))
        .flex()
        .flex_col()
        .gap(px(14.));
    out = out.child(pull_requests(index, prs, p, colors, now));
    if !clashes.is_empty() {
        let pairs = div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .children(clashes.iter().map(|pair| clash(pair, p)));
        out = out.child(section("Branches that clash", pairs.into_any_element(), p));
    }
    if let Some(g) = g {
        out = out.child(section(
            "Branches",
            Glance::new(g).details(p, colors).into_any_element(),
            p,
        ));
        out = out.child(section("Activity", activity(g, status, p, colors, now), p));
    }
    out.child(section("Sync", sync(status, g, p, colors), p))
}

/// A heading and what it heads.
fn section(title: &'static str, body: AnyElement, p: &Palette) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap(px(6.))
        .child(
            div()
                .text_color(p.muted)
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .child(title.to_uppercase()),
        )
        .child(body)
        .into_any_element()
}

/// Two branches that touch the same files, and which: amber when merging
/// them conflicts.
fn clash(pair: &Pair, p: &Palette) -> AnyElement {
    let clash = pair.clash;
    let color = match clash.sure {
        Sure::Conflicts => p.amber,
        Sure::Clean | Sure::SameFiles => p.text,
    };
    let named = clash.files.iter().take(CLASH_FILES);
    let mut files: Vec<&str> = named.map(String::as_str).collect();
    let more = format!("and {} more", clash.files.len() - files.len());
    if clash.files.len() > files.len() {
        files.push(&more);
    }
    div()
        .flex()
        .flex_col()
        .child(
            div()
                .truncate()
                .text_color(color)
                .child(format!("{} ⇄ {}", pair.branch, clash.with)),
        )
        .children(
            files
                .into_iter()
                .map(|f| div().truncate().text_color(p.muted).child(f.to_string())),
        )
        .into_any_element()
}

/// The open pull requests, newest first, each with its review, checks and
/// age; under them the last few merged. A click opens one on GitHub.
fn pull_requests(index: usize, prs: &[Pr], p: &Palette, colors: &Colors, now: i64) -> AnyElement {
    let mut open: Vec<&Pr> = prs.iter().filter(|pr| pr.is_open()).collect();
    open.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
    let mut merged: Vec<&Pr> = prs
        .iter()
        .filter(|pr| pr.state == PrState::Merged)
        .collect();
    merged.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
    let mut list = div().flex().flex_col().gap(px(8.));
    if open.is_empty() && merged.is_empty() {
        list = list.child(div().text_color(p.muted).child("No pull requests"));
    }
    for (i, pr) in open.iter().enumerate() {
        list = list.child(pr_card(index, i, pr, p, colors, now));
    }
    if !merged.is_empty() {
        let mut done = div().flex().flex_col().gap(px(3.)).child(
            div()
                .text_color(p.muted)
                .child(format!("Recently merged ({})", merged.len())),
        );
        for (i, pr) in merged.iter().take(MERGED).enumerate() {
            let url = pr.url.clone();
            done = done.child(
                div()
                    .id(("health-merged", index * 1000 + i))
                    .flex()
                    .gap(px(6.))
                    .cursor_pointer()
                    .hover(|d| d.text_color(p.text))
                    .text_color(p.muted)
                    .on_click(move |_, _, cx| cx.open_url(&url))
                    .child(div().flex_none().text_color(colors.merged).child("●"))
                    .child(div().flex_none().child(format!("#{}", pr.number)))
                    .child(div().flex_1().min_w_0().truncate().child(pr.title.clone()))
                    .child(div().flex_none().child(ago_iso(now, &pr.updated_at))),
            );
        }
        list = list.child(done);
    }
    section("Pull requests", list.into_any_element(), p)
}

/// One open pull request: its number and title, then chips for its state,
/// review, checks and conflicts, and who opened it how long ago.
fn pr_card(index: usize, i: usize, pr: &Pr, p: &Palette, colors: &Colors, now: i64) -> AnyElement {
    let (state, state_color) = match pr.state {
        PrState::Draft => ("Draft", colors.pr_draft),
        _ => ("Open", colors.pr_open),
    };
    let mut chips = vec![chip(state, state_color)];
    match pr.review {
        Review::Approved => chips.push(chip("✓ Approved", colors.pr_open)),
        Review::ChangesRequested => chips.push(chip("✗ Changes asked", colors.removed)),
        Review::Required => chips.push(chip("Review needed", colors.unpushed)),
        Review::None => {}
    }
    if pr.review_requested {
        chips.push(chip("Your review", colors.unpushed));
    }
    match pr.checks {
        Checks::Passing => chips.push(chip("● Checks pass", colors.pr_open)),
        Checks::Failing => chips.push(chip("● Checks fail", colors.removed)),
        Checks::Pending => chips.push(chip("● Checks running", colors.unpushed)),
        Checks::None => {}
    }
    if pr.mergeable == Mergeable::Conflicts {
        chips.push(chip("Conflicts", colors.removed));
    }
    let url = pr.url.clone();
    div()
        .id(("health-pr", index * 1000 + i))
        .flex()
        .flex_col()
        .gap(px(4.))
        .px(px(8.))
        .py(px(6.))
        .rounded_md()
        .border_1()
        .border_color(if pr.needs_attention() {
            colors.unpushed.opacity(0.7)
        } else {
            p.border
        })
        .bg(p.bg)
        .cursor_pointer()
        // Inside its border.
        .child(crate::motion::lit(p.wash(5.0), true))
        .on_click(move |_, _, cx| cx.open_url(&url))
        .child(
            div()
                .flex()
                .gap(px(6.))
                .child(
                    div()
                        .flex_none()
                        .text_color(state_color)
                        .child(format!("#{}", pr.number)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child(pr.title.clone()),
                ),
        )
        .child(div().flex().flex_wrap().gap(px(4.)).children(chips))
        .child(div().text_color(p.muted).child(format!(
            "{} · {} → {} ago",
            pr.author,
            pr.head_branch,
            ago_iso(now, &pr.updated_at)
        )))
        .into_any_element()
}

/// A small rounded label in `color`.
fn chip(text: &'static str, color: Hsla) -> AnyElement {
    div()
        .flex_none()
        .px(px(5.))
        .rounded_sm()
        .bg(color.opacity(0.14))
        .text_color(color)
        .child(text)
        .into_any_element()
}

/// Commits a day over the last `DAYS` days, as bars, newest at the right;
/// under them the totals and when work last happened.
fn activity(
    g: &RepoGraph,
    status: &RepoStatus,
    p: &Palette,
    colors: &Colors,
    now: i64,
) -> AnyElement {
    // History loads a page at a time, every branch's newest first: when the
    // oldest loaded commit is within the chart, older days may be missing.
    let times = || g.commits.iter().map(|c| c.time);
    let stops_at = if g.end { None } else { times().min() };
    let act = gitstat_core::health::Activity::of(times(), now, stops_at);
    let days = act.days;
    let most = days.iter().copied().max().unwrap_or(0).max(1);
    let bars = div()
        .flex()
        .items_end()
        .gap(px(2.))
        .h(px(CHART))
        .children(days.iter().map(|&n| {
            let h = if n == 0 {
                2.0
            } else {
                (n as f32 / most as f32 * CHART).max(4.0)
            };
            div()
                .flex_1()
                .h(px(h))
                .rounded_sm()
                .bg(if n == 0 { p.border } else { colors.trunk })
        }));
    let mut lines = vec![act.words()];
    if status.last_commit > 0 {
        lines.push(format!(
            "Newest commit on any branch {} ago",
            history::ago(now, status.last_commit)
        ));
    }
    if status.last_worked > 0 {
        lines.push(format!(
            "Last worked on here {} ago",
            history::ago(now, status.last_worked)
        ));
    }
    div()
        .flex()
        .flex_col()
        .gap(px(4.))
        .child(bars)
        .child(
            div()
                .flex()
                .justify_between()
                .text_color(p.muted)
                .child(format!("{DAYS}d ago"))
                .child("today"),
        )
        .children(
            lines
                .into_iter()
                .map(|l| div().text_color(p.muted).child(l)),
        )
        .into_any_element()
}

/// How the checkout stands against its remote, and what is lying around:
/// uncommitted changes, an operation left half done, stashes, unpushed
/// branches, worktrees, a failed fetch.
fn sync(status: &RepoStatus, g: Option<&RepoGraph>, p: &Palette, colors: &Colors) -> AnyElement {
    let label = status.label();
    let tone = if status.error.is_some() {
        colors.removed
    } else if status.waiting {
        p.muted
    } else if status.is_synced() {
        colors.pr_open
    } else {
        colors.unpushed
    };
    let big = |n: u32, glyph: &'static str, words: &'static str, c: Hsla| {
        div()
            .flex()
            .flex_col()
            .items_center()
            .flex_1()
            .py(px(6.))
            .rounded_md()
            .bg(p.bg)
            .child(
                div()
                    .text_base()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(if n > 0 { c } else { p.muted })
                    .child(format!("{glyph}{n}")),
            )
            .child(div().text_color(p.muted).child(words))
    };
    let mut out = div().flex().flex_col().gap(px(4.)).child(
        div()
            .flex()
            .items_center()
            .gap(px(6.))
            .child(div().flex_none().size(px(8.)).rounded_full().bg(tone))
            .child(div().text_color(tone).child(label)),
    );
    if !status.remote_only {
        out = out.child(
            div()
                .flex()
                .gap(px(6.))
                .child(big(status.ahead, "⬆", "to push", colors.unpushed))
                .child(big(status.behind, "⬇", "to pull", colors.unpulled))
                .child(big(status.stashes, "", "stashes", colors.stash)),
        );
    }
    let mut lines: Vec<(String, Hsla)> = Vec::new();
    let mut line = |text: String, c: Hsla| lines.push((text, c));
    if status.dirty {
        line("Uncommitted changes".to_string(), colors.unpushed);
    }
    if let Some(op) = &status.operation {
        line(format!("{op}, left half done"), colors.removed);
    }
    if let Some(b) = &status.branch
        && status.off_trunk()
    {
        line(
            format!(
                "Checked out on {b}, not {}",
                status.trunk.as_deref().unwrap_or("the default branch")
            ),
            p.muted,
        );
    }
    for (b, n) in &status.unpushed_branches {
        line(
            format!(
                "{b}: {n} commit{} not pushed",
                if *n == 1 { "" } else { "s" }
            ),
            colors.unpushed,
        );
    }
    if let Some(g) = g {
        for w in &g.others {
            let at = match &w.branch {
                Some(b) => format!("on {b}"),
                None => "detached".to_string(),
            };
            line(format!("Worktree {} {at}", w.path.display()), p.muted);
        }
    }
    if status.fetch_failed
        && let Some(e) = &status.error
    {
        line(
            format!("Fetch failed: {}", e.lines().next().unwrap_or_default()),
            colors.removed,
        );
    }
    out.children(
        lines
            .into_iter()
            .map(|(text, c)| div().text_color(c).child(text)),
    )
    .into_any_element()
}

/// How long ago an ISO 8601 UTC time (`2026-12-02T10:00:00Z`) was, as
/// `history::ago` says it; "?" when it doesn't read.
fn ago_iso(now: i64, iso: &str) -> String {
    iso_secs(iso).map_or_else(|| "?".to_string(), |t| history::ago(now, t))
}

/// Unix seconds of an ISO 8601 UTC time, `2026-12-02T10:00:00Z`.
fn iso_secs(iso: &str) -> Option<i64> {
    let n = |r: std::ops::Range<usize>| iso.get(r)?.parse::<i64>().ok();
    let (y, m, d) = (n(0..4)?, n(5..7)?, n(8..10)?);
    let (hh, mm, ss) = (n(11..13)?, n(14..16)?, n(17..19)?);
    // Days from 1970-01-01 to the date (Howard Hinnant's days_from_civil).
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(days * 86_400 + hh * 3_600 + mm * 60 + ss)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn iso_times_read() {
        assert_eq!(iso_secs("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(iso_secs("2026-12-02T10:00:00Z"), Some(1_796_205_600));
        assert_eq!(iso_secs("2024-02-29T12:30:15Z"), Some(1_709_209_815));
        assert_eq!(iso_secs("nonsense"), None);
    }
}
