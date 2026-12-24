//! What a pull request says of itself in marks, and why GitHub's can't be
//! read.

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

/// Why the GitHub repo list couldn't be read, when the pull requests
/// aren't already saying it.
pub(super) fn remote_problem_row(problem: &str, p: &Palette) -> AnyElement {
    problem_row(&format!("GitHub repos: {problem}"), p)
}

/// One muted line that says why something doesn't show.
pub(super) fn problem_row(words: &str, p: &Palette) -> AnyElement {
    div()
        .px_4()
        .py(px(6.))
        .border_t_1()
        .border_color(p.border)
        .text_xs()
        .text_color(p.muted)
        .truncate()
        .child(text(words.to_string()))
        .into_any_element()
}
