//! The pull request rows under the repos, and why GitHub's can't be read.

use super::*;

/// What a pull request's row says on its right, most pressing first:
/// (words, colour).
pub(super) fn pr_marks(pr: &Pr, p: &Palette) -> Vec<(&'static str, Hsla)> {
    let mut marks = Vec::new();
    if pr.review_requested {
        marks.push(("review requested", p.amber));
    }
    match pr.checks {
        Checks::Failing => marks.push(("checks failing", p.red)),
        Checks::Pending => marks.push(("checks running", p.amber)),
        Checks::Passing => marks.push(("checks pass", p.green)),
        Checks::None => {}
    }
    if pr.mergeable == Mergeable::Conflicts {
        marks.push(("conflicts", p.red));
    }
    match pr.review {
        Review::ChangesRequested => marks.push(("changes requested", p.red)),
        Review::Approved => marks.push(("approved", p.green)),
        Review::Required if !pr.review_requested => marks.push(("awaiting review", p.muted)),
        _ => {}
    }
    if pr.state == PrState::Draft {
        marks.push(("draft", p.muted));
    }
    marks
}

/// A pull request as one mark: the colour of what presses most about
/// it, and all of it in words.
pub(crate) fn pr_tone(pr: &Pr, p: &Palette) -> (Hsla, String) {
    let marks = pr_marks(pr, p);
    let color = marks.first().map_or(p.muted, |m| m.1);
    let words: Vec<&str> = marks.iter().map(|m| m.0).collect();
    (color, words.join(", "))
}

/// One open pull request; a click opens it on GitHub (and closes the
/// panel, not the window). Only a browser link: nothing is changed on GitHub.
pub(super) fn pr_row(
    index: usize,
    s: &RepoStatus,
    pr: &Pr,
    p: &Palette,
    mode: Mode,
    cx: &App,
) -> AnyElement {
    let marks = pr_marks(pr, p);
    let url = pr.url.clone();
    let tone = if pr.needs_attention() {
        p.amber
    } else if pr.state == PrState::Draft {
        p.muted
    } else {
        p.green
    };
    let mut lines = vec![
        (format!("{} #{}", s.name, pr.number), p.text),
        (pr.title.clone(), p.text),
        (format!("{} by {}", pr.head_branch, pr.author), p.muted),
    ];
    lines.extend(marks.iter().map(|&(words, c)| (words.to_string(), c)));
    let right = div()
        .flex()
        .flex_none()
        .items_center()
        .gap_2()
        .text_sm()
        .children(
            marks
                .iter()
                .take(2)
                .map(|&(words, c)| div().text_color(c).child(text(words))),
        );
    div()
        .id(("pr", index))
        .flex()
        .items_center()
        .gap(px(10.))
        .px_4()
        .py(px(6.))
        .cursor_pointer()
        .child(motion::lit(p.wash(0.0), true))
        .tooltip(tip(lines, p))
        .on_click(move |_, window, cx| {
            cx.open_url(&url);
            if mode == Mode::Panel {
                panel::dismiss(window, cx);
            }
        })
        .child(crate::repo_marks::global_mark(s, 16.0, tone, cx))
        .child(
            div()
                .flex_none()
                .text_sm()
                .text_color(p.muted)
                .child(text(format!("#{}", pr.number))),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_color(p.text)
                .child(text(pr.title.clone())),
        )
        .child(right)
        .into_any_element()
}

/// The pull requests' heading and rows, or the one GitHub problem line.
pub(super) fn pr_rows(
    open_prs: &[(&RepoStatus, &Pr)],
    problem: Option<&str>,
    p: &Palette,
    mode: Mode,
    // Big mode: whether the list is folded, and what folds or unfolds it.
    fold: Option<(bool, OnClick)>,
    cx: &App,
) -> Vec<AnyElement> {
    let mut out = Vec::new();
    let folded = fold.as_ref().is_some_and(|(f, _)| *f);
    if !open_prs.is_empty() {
        let asked = open_prs
            .iter()
            .filter(|(_, pr)| pr.review_requested)
            .count();
        let mut heading = format!("Pull requests · {} open", open_prs.len());
        if asked > 0 {
            heading.push_str(&format!(" · {asked} for your review"));
        }
        let head = div()
            .id("prs-heading")
            .flex()
            .items_center()
            .gap_2()
            .px_4()
            .pt_3()
            .pb_1()
            .border_t_1()
            .border_color(p.border)
            .text_xs()
            .font_weight(gpui::FontWeight::SEMIBOLD)
            .text_color(if asked > 0 { p.amber } else { p.muted })
            .when(fold.is_some(), |d| d.child(motion::lit(p.wash(0.0), true)))
            .child(div().flex_1().min_w_0().truncate().child(text(heading)));
        let head = match fold {
            Some((folded, toggle)) => head
                .when(folded, |d| d.pb_3())
                .cursor_pointer()
                .child(div().flex_none().text_color(p.muted).child(text(if folded {
                    "▸"
                } else {
                    "▾"
                })))
                .on_click(toggle),
            None => head,
        };
        out.push(head.into_any_element());
        for (i, (s, pr)) in open_prs.iter().enumerate().filter(|_| !folded) {
            out.push(pr_row(i, s, pr, p, mode, cx));
        }
    } else if let Some(problem) = problem {
        out.push(
            div()
                .px_4()
                .py(px(6.))
                .border_t_1()
                .border_color(p.border)
                .text_xs()
                .text_color(p.muted)
                .truncate()
                .child(text(format!("Pull requests: {problem}")))
                .into_any_element(),
        );
    }
    out
}

/// Why the GitHub repo list couldn't be read, when the pull requests
/// aren't already saying it.
pub(super) fn remote_problem_row(problem: &str, p: &Palette) -> AnyElement {
    div()
        .px_4()
        .py(px(6.))
        .border_t_1()
        .border_color(p.border)
        .text_xs()
        .text_color(p.muted)
        .truncate()
        .child(text(format!("GitHub repos: {problem}")))
        .into_any_element()
}

/// The pull requests' block: in the panel the last rows of its list, in
/// the big window the list under the columns, a few rows high and
/// scrolling when there are more. Tagged for the flip, which slides it
/// out of and into the bottom bar. None when there's nothing to list.
pub(crate) fn prs_block(state: &AppState, mode: Mode, p: &Palette, cx: &App) -> Option<AnyElement> {
    let open_prs = state.open_prs();
    let pr_problem = state
        .github_problem
        .as_deref()
        .filter(|_| state.config.github_prs);
    // The pull requests show a GitHub problem; without them, this does.
    let remote_problem = if state.config.github_prs || !state.config.github_repos {
        None
    } else {
        state.github_problem.as_deref()
    };
    let mut rows = pr_rows(
        &open_prs,
        pr_problem,
        p,
        mode,
        Some((
            state.folded(Section::PullRequests),
            fold(Section::PullRequests),
        )),
        cx,
    );
    if mode == Mode::Window
        && state.remote_statuses.is_empty()
        && let Some(problem) = remote_problem
    {
        rows.push(remote_problem_row(problem, p));
    }
    if rows.is_empty() {
        return None;
    }
    let block = div()
        .id("prs")
        .flex()
        .flex_col()
        .flex_none()
        .bg(p.surface)
        .children(rows);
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
