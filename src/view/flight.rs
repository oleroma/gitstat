//! In flight: every branch and pull request under way in any repo, what
//! needs you first. In the panel the last rows of its list, in the big
//! window a list under the columns.

use super::gliding::{self, Line};
use super::prs::{pr_marks, problem_row, remote_problem_row};
use super::{
    Mode, OnClick, PRS_SCROLL, Palette, Ui, WINDOW_PRS_HEIGHT, fold, folded, glance, settles,
    status_color, tip_by,
};
use crate::clash::{Clash, Sure};
use crate::config::Section;
use crate::flight::{Listed, Row, rest_words};
use crate::git::RepoStatus;
use crate::history::ago;
use crate::motion::{self, STRENGTH_EPS, Spring};
use crate::panel;
use crate::repo_menu::{self, Pick};
use crate::scene::parts::lerp_color;
use crate::scene::text::text;
use crate::state::{AppState, unix_now};
use crate::timeline::ink;
use crate::tray::TrayAction;
use gitstat_core::flight::{LISTED_SECS, Need, State};
use gpui::{
    AnyElement, App, ElementId, Hsla, IntoElement, MouseButton, ParentElement, SharedString,
    Styled, Window, canvas, div, prelude::*, px, relative,
};
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Duration;

/// The least room a row's title keeps, logical px: the rest is cut first.
const TITLE_LEAST: f32 = 72.0;
/// Files a clash names in the tooltip.
const FILES: usize = 6;
/// The ring's side, how thick it is, and the dot it becomes, logical px.
const RING: f32 = 12.0;
const RING_WIDTH: f32 = 2.0;
const DOT: f32 = 8.0;
/// How long the ring takes to a new share.
const FILL: Duration = Duration::from_millis(300);

/// What a row's state is told in.
fn tone(row: &Row, p: &Palette) -> Hsla {
    match row.state {
        State::NeedsYou(Need::ChecksFailed | Need::Conflicts) => p.red,
        State::NeedsYou(Need::Review | Need::ChangesAsked) => p.amber,
        State::NeedsYou(Need::Ready) => p.green,
        State::Working | State::Quiet | State::Older => p.muted,
    }
}

/// The rows `state` lists: the listed repos', and while a filter is typed
/// those it finds.
fn listed(state: &AppState) -> Listed<'_> {
    let filter = state.filter.trim().to_lowercase();
    state.fleet.flight.listed(|row| {
        let says = |s: &str| s.to_lowercase().contains(&filter);
        status(state, row).is_some()
            && (says(&row.repo_name) || says(&row.title) || says(&row.branch))
    })
}

fn status<'a>(state: &'a AppState, row: &Row) -> Option<&'a RepoStatus> {
    state.statuses.iter().find(|s| s.path == row.repo)
}

/// How many rows the block takes in the panel, for its first size.
pub(super) fn count(state: &AppState) -> usize {
    let list = listed(state);
    if list.is_empty() {
        return usize::from(state.github_problem.is_some());
    }
    match folded(state, Section::PullRequests) {
        true => 1,
        false => 1 + list.first.len() + usize::from(!list.rest.is_empty()),
    }
}

/// The block; none when there is nothing to list. The big window's scrolls
/// when there are more rows than it is tall. Not `live`, a flip draws it.
pub(crate) fn block(
    state: &AppState,
    (mode, live): (Mode, bool),
    p: &Palette,
    window: &Window,
    cx: &App,
) -> Option<AnyElement> {
    let lines = lines(state, (mode, live), p, window, cx);
    let empty = lines.is_empty();
    let list = gliding::list(mode, lines, live, p.surface);
    if empty {
        return None;
    }
    let block = div()
        .id("prs")
        .flex()
        .flex_col()
        .flex_none()
        .bg(p.surface)
        .child(list);
    Some(match mode {
        Mode::Panel => block.into_any_element(),
        Mode::Window => {
            let rolling = PRS_SCROLL.with(Clone::clone);
            block
                .max_h(px(WINDOW_PRS_HEIGHT))
                .overflow_y_hidden()
                .track_scroll(&rolling.scroll)
                .on_scroll_wheel(move |e, window, cx| {
                    if !crate::flip::running(cx) {
                        rolling.turned_list(e, window);
                    }
                })
                .into_any_element()
        }
    })
}

fn lines(
    state: &AppState,
    (mode, live): (Mode, bool),
    p: &Palette,
    window: &Window,
    cx: &App,
) -> Vec<(Line, AnyElement)> {
    let mut out = Vec::new();
    let list = listed(state);
    if !list.is_empty() {
        let folded = folded(state, Section::PullRequests);
        out.push((Line::Heading, heading(&list, folded, p)));
        // What is typed is looked for in the older ones too.
        let older = glance::older_open() || state.filtering();
        let now = unix_now();
        let ids = |rows: &[&Row]| rows.iter().map(|r| r.id.clone()).collect::<Vec<_>>();
        let is = [ids(&list.first), ids(&list.rest)];
        let aside = list.rest.iter().filter(|r| r.aside);
        let aside = aside.map(|r| r.id.as_str()).collect();
        let [first, rest] = gliding::order(mode, is, &aside, &state.filter, live, window);
        let by_id: HashMap<&str, &Row> = list
            .first
            .iter()
            .chain(&list.rest)
            .map(|r| (r.id.as_str(), *r))
            .collect();
        let row = |id: String| {
            let row = by_id.get(id.as_str())?;
            let el = flight_row(row, status(state, row)?, state, mode, now, p, cx);
            Some((Line::Row(id), el))
        };
        if !folded {
            out.extend(first.into_iter().filter_map(row));
            if !rest.is_empty() {
                let rest = rest.iter().filter_map(|id| by_id.get(id.as_str()).copied());
                let words = rest_words(&rest.collect::<Vec<_>>());
                out.push((Line::Rest, rest_line(words, older, p)));
            }
            if older {
                out.extend(rest.into_iter().filter_map(row));
            }
        }
    }
    let problem = state.github_problem.as_deref();
    let problem = match problem {
        Some(problem) if state.config.github_prs => {
            Some(problem_row(&format!("Pull requests: {problem}"), p))
        }
        // The panel says it above its rows.
        Some(problem)
            if state.config.github_repos
                && mode == Mode::Window
                && state.remote_statuses.is_empty() =>
        {
            Some(remote_problem_row(problem, p))
        }
        _ => None,
    };
    out.extend(problem.map(|el| (Line::Problem, el)));
    out
}

fn heading(list: &Listed, folded: bool, p: &Palette) -> AnyElement {
    let toggle: OnClick = fold(Section::PullRequests);
    div()
        .id("prs-heading")
        .flex()
        .items_center()
        .gap_2()
        .px_4()
        .pt_3()
        .pb_1()
        .when(folded, |d| d.pb_3())
        .border_t_1()
        .border_color(p.border)
        .text_xs()
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_color(if list.needs_you() > 0 {
            p.amber
        } else {
            p.muted
        })
        .cursor_pointer()
        .child(motion::lit(p.wash(0.0), true))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .child(text(list.heading())),
        )
        .child(div().flex_none().text_color(p.muted).child(text(if folded {
            "▸"
        } else {
            "▾"
        })))
        .on_click(toggle)
        .into_any_element()
}

/// `9 older`: opens the rest of the rows, or folds them again.
fn rest_line(words: String, open: bool, p: &Palette) -> AnyElement {
    div()
        .id("prs-older")
        .flex()
        .items_center()
        .gap_2()
        .px_4()
        .py(px(6.))
        .text_xs()
        .text_color(p.muted)
        .cursor_pointer()
        .child(motion::lit(p.wash(0.0), true))
        .child(div().flex_1().min_w_0().truncate().child(text(words)))
        .child(div().flex_none().child(text(if open { "▾" } else { "▸" })))
        .on_click(|_, window, cx| {
            // A flip under way turns the list as it is.
            if !crate::flip::running(cx) {
                glance::toggle_older();
                window.refresh();
            }
        })
        .into_any_element()
}

/// One branch or pull request. A click opens its pull request, or shows its
/// newest commit in the tree.
fn flight_row(
    row: &Row,
    status: &RepoStatus,
    state: &AppState,
    mode: Mode,
    now: i64,
    p: &Palette,
    cx: &App,
) -> AnyElement {
    let color = tone(row, p);
    let needs_you = matches!(row.state, State::NeedsYou(_)) && !row.aside;
    let (url, repo, tip_id) = (row.url.clone(), row.repo.clone(), row.tip.clone());
    let (fleet, id, palette) = (state.fleet.clone(), row.id.clone(), *p);
    // What it knows and what it offers, worked out as they are asked for.
    let known = move || fleet.flight.rows.iter().find(|r| r.id == id).cloned();
    let menu_of = known.clone();
    let details = move |cx: &App| {
        let ui = cx.try_global::<Ui>().zip(known());
        ui.map_or_else(Vec::new, |(ui, row)| {
            details(&row, ui.state.read(cx), &palette)
        })
    };
    div()
        // Its wash goes along with it as the rows change places.
        .id(ElementId::Name(format!("flight-{}", row.id).into()))
        .relative()
        .flex()
        .items_center()
        .gap_2()
        .px_4()
        .py(px(6.))
        .cursor_pointer()
        .child(motion::lit(p.wash(0.0), true))
        .when(needs_you, |d| {
            d.child(
                div()
                    .absolute()
                    .left_0()
                    .top(px(3.0))
                    .bottom(px(3.0))
                    .w(px(3.0))
                    .rounded_r(px(2.0))
                    .bg(color),
            )
        })
        .tooltip(tip_by(details, p))
        .on_click(move |_, window, cx| match &url {
            Some(url) => {
                cx.open_url(url);
                if mode == Mode::Panel {
                    panel::dismiss(window, cx);
                }
            }
            None => {
                let since = now - LISTED_SECS;
                glance::show_commit(&repo, (Some(&tip_id), since), window, cx);
            }
        })
        .on_mouse_down(MouseButton::Right, move |_, window, cx| {
            cx.stop_propagation();
            if let Some(row) = menu_of() {
                repo_menu::popup(menu(&row), crate::win::hwnd(window), cx);
            }
        })
        .child(crate::repo_marks::global_mark(
            status,
            16.0,
            status_color(status, p),
            cx,
        ))
        .child(
            div()
                .min_w_0()
                .max_w(relative(0.2))
                .truncate()
                .text_xs()
                .text_color(p.muted)
                .child(text(row.repo_name.clone())),
        )
        .child(
            div()
                .flex_1()
                .min_w(px(TITLE_LEAST))
                .truncate()
                .text_color(p.text)
                .child(text(row.title.clone())),
        )
        .children(clash_words(row, mode, p))
        .child(mark(row, mode, color, p))
        .child(words(row, mode, color))
        .child(
            div()
                .flex_none()
                .w(px(30.0))
                .text_right()
                .text_xs()
                .text_color(p.muted)
                .child(text(ago(now, row.since))),
        )
        .into_any_element()
}

/// What the row asks of you; a failed job's name opens its page.
fn words(row: &Row, mode: Mode, color: Hsla) -> AnyElement {
    let words = div()
        .flex()
        .min_w_0()
        .max_w(relative(0.34))
        .overflow_hidden()
        .text_xs()
        .text_color(color);
    let failed = row.checks.as_ref().and_then(|c| c.failed.as_ref());
    let job = failed.and_then(|(name, url)| {
        let url = url.as_ref().filter(|url| url.starts_with("https://"))?;
        let before = row.words.strip_suffix(name.as_str())?;
        Some((before.to_string(), name.clone(), url.clone()))
    });
    match job {
        Some((before, name, url)) => words
            .child(div().flex_none().child(text(before)))
            .child(
                div()
                    .id("job")
                    .min_w_0()
                    .truncate()
                    .cursor_pointer()
                    .hover(|d| d.underline())
                    .child(name)
                    .on_click(move |_, window, cx| {
                        cx.stop_propagation();
                        cx.open_url(&url);
                        if mode == Mode::Panel {
                            panel::dismiss(window, cx);
                        }
                    }),
            )
            .into_any_element(),
        None => words
            .child(div().min_w_0().truncate().child(text(row.words.clone())))
            .into_any_element(),
    }
}

/// `⇄ clashes with claude/login`, for the clash that matters most; the
/// panel has room for the other branch's name alone.
fn clash_words(row: &Row, mode: Mode, p: &Palette) -> Option<AnyElement> {
    let of = |sure| row.clashes.iter().find(|c| c.sure == sure);
    let (clash, color) = match (of(Sure::Conflicts), of(Sure::SameFiles)) {
        (Some(clash), _) => (clash, p.amber),
        (None, Some(clash)) => (clash, p.muted),
        (None, None) => return None,
    };
    let words = match mode {
        Mode::Panel => clash.with.clone(),
        Mode::Window => clash.words(),
    };
    Some(
        div()
            .min_w_0()
            .max_w(relative(0.25))
            .truncate()
            .text_xs()
            .text_color(color)
            .child(text(format!("⇄ {words}")))
            .into_any_element(),
    )
}

/// All a row knows, for its tooltip.
fn details(row: &Row, state: &AppState, p: &Palette) -> Vec<(String, Hsla)> {
    let prs = state.prs.get(&row.repo).into_iter().flatten();
    let pr = prs.into_iter().find(|pr| Some(pr.number) == row.number);
    let name = match row.number {
        Some(n) => format!("{} #{n}", row.repo_name),
        None => row.repo_name.clone(),
    };
    let by = match pr {
        Some(pr) => format!("{} by {}", row.branch, pr.author),
        None => row.branch.clone(),
    };
    let aside = if row.aside { " · set aside" } else { "" };
    let mut lines = vec![
        (name, p.text),
        (row.title.clone(), p.text),
        (by, p.muted),
        (format!("{}{aside}", row.words), tone(row, p)),
    ];
    let marks = pr.map(|pr| pr_marks(pr, p)).unwrap_or_default();
    lines.extend(marks.into_iter().map(|(words, c)| (words.to_string(), c)));
    if row.commits > 0 {
        let commits = if row.commits == 1 {
            "commit"
        } else {
            "commits"
        };
        lines.push((format!("{} {commits}", row.commits), p.muted));
    }
    for clash in &row.clashes {
        lines.extend(clash_lines(clash, p));
    }
    if !row.clashes.is_empty() {
        lines.push(("Compares committed work only".into(), p.muted));
    }
    if row.behind > 0 {
        let trunk = status(state, row).and_then(|s| s.trunk.as_deref());
        let trunk = trunk.unwrap_or("the default branch");
        let commits = if row.behind == 1 { "commit" } else { "commits" };
        lines.push((format!("{} {commits} behind {trunk}", row.behind), p.muted));
    }
    let flags = row.flags.iter().map(|f| (f.words().to_string(), p.amber));
    lines.extend(flags);
    lines
}

/// What a clash is about: the other branch, then its files.
fn clash_lines(clash: &Clash, p: &Palette) -> Vec<(String, Hsla)> {
    if clash.sure == Sure::Clean {
        let words = format!("{}, and merges cleanly", clash.words());
        return vec![(words, p.muted)];
    }
    let color = match clash.sure {
        Sure::Conflicts => p.amber,
        Sure::Clean | Sure::SameFiles => p.muted,
    };
    let mut lines = vec![(format!("⇄ {}", clash.words()), color)];
    let files = clash.files.iter().take(FILES);
    lines.extend(files.map(|f| (format!("    {f}"), p.muted)));
    if clash.files.len() > FILES {
        let more = clash.files.len() - FILES;
        lines.push((format!("    and {more} more"), p.muted));
    }
    lines
}

/// A row's right-click menu.
fn menu(row: &Row) -> repo_menu::Items {
    let item = |pick, words: &str| Some((TrayAction::Pick(pick), words.to_string()));
    let open = |url: &Option<String>, words| {
        let url = url.clone()?;
        Some(item(Pick::Open(url), words))
    };
    let folder: Option<PathBuf> = row.folder.clone();
    let folder = folder.map(|f| item(Pick::Folder(f), "Open folder"));
    let opens = [
        open(&row.url, "Open pull request"),
        open(&row.session, "Open session"),
        folder,
    ];
    let mut items: repo_menu::Items = opens.into_iter().flatten().collect();
    if !items.is_empty() {
        items.push(None);
    }
    let copy = format!("Copy branch name ({})", row.branch);
    items.push(item(Pick::Copy(row.branch.clone()), &copy));
    items.push(None);
    let aside = match row.aside {
        true => "Bring back",
        false => "Set aside until it changes",
    };
    items.push(item(Pick::SetAside(row.id.clone(), !row.aside), aside));
    items
}

/// The dot before a row's words. While its checks run it is a ring, filled
/// as far as they are, gliding to each new share; done, the ring closes and
/// draws in to the dot.
fn mark(row: &Row, mode: Mode, color: Hsla, p: &Palette) -> AnyElement {
    let running = row
        .checks
        .as_ref()
        .filter(|c| c.failed.is_none() && c.done < c.total);
    let ring = if running.is_some() { 1.0 } else { 0.0 };
    let share = running.map_or(1.0, |c| c.share());
    let (amber, rest) = (p.amber, p.border);
    let id: SharedString = format!("ring-{}", row.id).into();
    canvas(
        |_, _, _| {},
        move |b, _, window: &mut Window, _| {
            let now = motion::now();
            let ((ring, a), (share, b_moves)) = window.with_global_id(id.into(), |id, window| {
                window.with_element_state(id, |springs: Option<[Spring; 2]>, _| {
                    let to = [ring, share];
                    let mut springs = springs.unwrap_or(to.map(Spring::at_rest));
                    for (spring, to) in springs.iter_mut().zip(to) {
                        spring.go(to, FILL, STRENGTH_EPS, now);
                    }
                    let [ring, share] = springs.map(|s| s.shown(now, STRENGTH_EPS));
                    ((ring, share), springs)
                })
            });
            if a || b_moves {
                settles(mode);
                window.request_animation_frame();
            }
            // From the dot, solid, to the ring.
            let r = (DOT + (RING - DOT) * ring) / 2.0;
            let width = r + (RING_WIDTH - r) * ring;
            // Its middle on a device px, or between two: the same picture in
            // either window.
            let s = window.scale_factor();
            let on = |v| (f32::from(v) * s * 2.0).round() / 2.0 / s;
            let at = (on(b.center().x), on(b.center().y));
            let (done, rest) = (lerp_color(color, amber, ring), rest.opacity(ring));
            ink::ring(window, at, (r, width), share, done, rest);
        },
    )
    .flex_none()
    .size(px(RING))
    .into_any_element()
}
