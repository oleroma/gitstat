//! What changed in a repo's pull requests since the last read that's worth telling, on the PC
//! and the phone alike.

/// What a notification needs to know about one pull request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PrFacts<'a> {
    pub number: u64,
    /// Open or a draft.
    pub open: bool,
    /// Your review is asked for.
    pub review_requested: bool,
    pub checks_failing: bool,
    /// The head commit, so failing again on the same commit isn't news twice.
    pub head: &'a str,
}

/// Which changes are told.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Wanted {
    pub review: bool,
    pub opened: bool,
    pub checks: bool,
}

/// What to tell about a pull request: at most one thing each, in this order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PrNews {
    ReviewAsked,
    Opened,
    ChecksFailed,
}

impl PrNews {
    pub fn words(self) -> &'static str {
        match self {
            Self::ReviewAsked => "review asked",
            Self::Opened => "new pull request",
            Self::ChecksFailed => "checks failed",
        }
    }
}

/// The open pull requests in `new` with news since `old`, by number. Only the newest open
/// pull requests are read, so one missing from `old` may just have been updated into the list:
/// numbers only grow, so a new one is past every number seen before.
pub fn pr_news(want: Wanted, old: &[PrFacts], new: &[PrFacts]) -> Vec<(u64, PrNews)> {
    let newest = old.iter().map(|b| b.number).max().unwrap_or(0);
    let mut out = Vec::new();
    for pr in new.iter().filter(|p| p.open) {
        let was = old.iter().find(|b| b.number == pr.number);
        let what = if want.review && pr.review_requested && !was.is_some_and(|b| b.review_requested)
        {
            PrNews::ReviewAsked
        } else if want.opened && was.is_none() && pr.number > newest {
            PrNews::Opened
        } else if want.checks
            && (was.is_some() || pr.number > newest)
            && pr.checks_failing
            && !was.is_some_and(|b| b.checks_failing && b.head == pr.head)
        {
            PrNews::ChecksFailed
        } else {
            continue;
        };
        out.push((pr.number, what));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pr(number: u64, review: bool, failing: bool, head: &str) -> PrFacts<'_> {
        PrFacts {
            number,
            open: true,
            review_requested: review,
            checks_failing: failing,
            head,
        }
    }

    const ALL: Wanted = Wanted {
        review: true,
        opened: true,
        checks: true,
    };

    #[test]
    fn an_old_pull_request_updated_into_the_list_isnt_new() {
        let old = [pr(5, false, false, "a")];
        assert_eq!(
            pr_news(
                ALL,
                &old,
                &[pr(3, false, false, "x"), pr(6, false, false, "b")]
            ),
            [(6, PrNews::Opened)]
        );
    }

    #[test]
    fn failing_again_on_the_same_commit_is_told_once() {
        let old = [pr(5, false, true, "a")];
        assert!(pr_news(ALL, &old, &[pr(5, false, true, "a")]).is_empty());
        assert_eq!(
            pr_news(ALL, &old, &[pr(5, false, true, "b")]),
            [(5, PrNews::ChecksFailed)]
        );
    }

    #[test]
    fn a_review_asked_comes_first() {
        assert_eq!(
            pr_news(ALL, &[], &[pr(1, true, true, "a")]),
            [(1, PrNews::ReviewAsked)]
        );
    }
}
