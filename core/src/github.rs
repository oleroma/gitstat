//! What the PC and the phone read from GitHub's GraphQL API, and how they read it: the pull
//! request and commit fields asked for, and their parsing. Each side sends its own queries
//! (the PC through `gh`, the phone over HTTPS) and builds them from these parts, so both read
//! a pull request or a commit the same way. Every query is a read-only `query`.

use crate::commits::Commit;
pub use crate::graph::PrState;
use crate::who::Who;
use serde_json::Value;
use std::collections::HashSet;

/// The head commit's combined checks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Checks {
    Passing,
    Failing,
    Pending,
    /// No checks ran.
    None,
}

impl Checks {
    /// A status rollup's state.
    pub fn of(state: Option<&str>) -> Checks {
        match state {
            Some("SUCCESS") => Checks::Passing,
            Some("FAILURE" | "ERROR") => Checks::Failing,
            Some("PENDING" | "EXPECTED") => Checks::Pending,
            _ => Checks::None,
        }
    }

    /// Its name as the phone stores it.
    pub fn name(self) -> &'static str {
        match self {
            Checks::Passing => "PASSING",
            Checks::Failing => "FAILING",
            Checks::Pending => "PENDING",
            Checks::None => "NONE",
        }
    }
}

/// GitHub's review decision.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Review {
    Approved,
    ChangesRequested,
    Required,
    None,
}

impl Review {
    /// Its name as the phone stores it.
    pub fn name(self) -> &'static str {
        match self {
            Review::Approved => "APPROVED",
            Review::ChangesRequested => "CHANGES_REQUESTED",
            Review::Required => "REQUIRED",
            Review::None => "NONE",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mergeable {
    Yes,
    Conflicts,
    /// GitHub hasn't worked it out yet.
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pr {
    pub number: u64,
    pub title: String,
    pub url: String,
    pub state: PrState,
    pub author: String,
    /// The head branch's name, as in the head repo (maybe a fork).
    pub head_branch: String,
    pub head_oid: String,
    /// The head branch is in another repo (a fork), so it isn't the
    /// local or origin branch of the same name.
    pub cross_repo: bool,
    pub review: Review,
    /// Who is asked to review it, by login.
    pub reviewers: Vec<String>,
    /// The signed-in user is asked to review it.
    pub review_requested: bool,
    pub checks: Checks,
    pub mergeable: Mergeable,
    /// ISO 8601, so it sorts as text.
    pub updated_at: String,
    /// GitHub's own id, to ask for it again without its repo.
    pub id: String,
    /// When it was merged, ISO 8601, and the commit it was merged as; empty otherwise.
    pub merged_at: String,
    pub merge_oid: String,
}

impl Pr {
    pub fn is_open(&self) -> bool {
        matches!(self.state, PrState::Open | PrState::Draft)
    }

    /// Whether this PR is the one for the branch `name`, given the repo's
    /// branch `tips` (full refname, commit). A fork's PR never is. A merged
    /// or closed one is only while the local or origin branch still points
    /// at its head: a branch name used again later is a new branch.
    pub fn is_for(&self, name: &str, tips: &[(String, String)]) -> bool {
        if self.cross_repo || self.head_branch != name {
            return false;
        }
        if self.is_open() {
            return true;
        }
        let refs = [
            format!("refs/heads/{name}"),
            format!("refs/remotes/origin/{name}"),
        ];
        let mut known = tips.iter().filter(|(r, _)| refs.contains(r)).peekable();
        known.peek().is_none() || known.any(|(_, oid)| *oid == self.head_oid)
    }

    /// Something for the user to act on: a review asked of them, failing
    /// checks, conflicts or requested changes.
    pub fn needs_attention(&self) -> bool {
        self.is_open()
            && (self.review_requested
                || self.checks == Checks::Failing
                || self.mergeable == Mergeable::Conflicts
                || self.review == Review::ChangesRequested)
    }
}

/// The `pr` fragment every pull request is read with: append it to a query that spreads
/// `...pr` on its pull request nodes, and read them with [`pr`].
pub const PR_FRAGMENT: &str = "fragment pr on PullRequest{id number title url state isDraft \
     updatedAt mergedAt mergeCommit{oid} author{login} headRefName headRefOid isCrossRepository reviewDecision mergeable \
     reviewRequests(first:20){nodes{requestedReviewer{...on User{login}}}} \
     commits(last:1){nodes{commit{statusCheckRollup{state}}}}}";

/// A commit's fields, as [`commits_of`] reads them.
pub const COMMIT_FIELDS: &str =
    "oid committedDate message author{name email} parents(first:3){nodes{oid}}";

/// A pull request read with [`PR_FRAGMENT`]; `viewer` is the signed-in login.
pub fn pr(n: &Value, viewer: &str) -> Option<Pr> {
    let s = |v: &Value| v.as_str().unwrap_or("").to_string();
    let state = pr_state(n)?;
    let review = match n["reviewDecision"].as_str() {
        Some("APPROVED") => Review::Approved,
        Some("CHANGES_REQUESTED") => Review::ChangesRequested,
        Some("REVIEW_REQUIRED") => Review::Required,
        _ => Review::None,
    };
    let reviewers: Vec<String> = nodes(&n["reviewRequests"])
        .filter_map(|r| r["requestedReviewer"]["login"].as_str().map(str::to_string))
        .collect();
    Some(Pr {
        number: n["number"].as_u64()?,
        title: s(&n["title"]),
        url: s(&n["url"]),
        state,
        author: s(&n["author"]["login"]),
        head_branch: s(&n["headRefName"]),
        head_oid: s(&n["headRefOid"]),
        cross_repo: n["isCrossRepository"].as_bool().unwrap_or(false),
        review,
        review_requested: !viewer.is_empty() && reviewers.iter().any(|r| r == viewer),
        reviewers,
        checks: Checks::of(
            n["commits"]["nodes"][0]["commit"]["statusCheckRollup"]["state"].as_str(),
        ),
        mergeable: mergeable(&n["mergeable"]),
        updated_at: s(&n["updatedAt"]),
        id: s(&n["id"]),
        merged_at: s(&n["mergedAt"]),
        merge_oid: s(&n["mergeCommit"]["oid"]),
    })
}

/// A pull request's state, from its `state` and `isDraft`.
pub fn pr_state(n: &Value) -> Option<PrState> {
    let draft = n["isDraft"].as_bool().unwrap_or(false);
    Some(match n["state"].as_str()? {
        "OPEN" if draft => PrState::Draft,
        "OPEN" => PrState::Open,
        "MERGED" => PrState::Merged,
        "CLOSED" => PrState::Closed,
        _ => return None,
    })
}

/// A pull request's `mergeable`.
pub fn mergeable(v: &Value) -> Mergeable {
    match v.as_str() {
        Some("MERGEABLE") => Mergeable::Yes,
        Some("CONFLICTING") => Mergeable::Conflicts,
        _ => Mergeable::Unknown,
    }
}

/// A connection's `nodes`, none when it has none.
pub fn nodes(connection: &Value) -> impl Iterator<Item = &Value> {
    connection["nodes"].as_array().into_iter().flatten()
}

/// Adds the commits of `history` (a commit history connection read with [`COMMIT_FIELDS`])
/// not in `seen` to `into`, each with its whole message and its first line as the subject.
/// (GitHub's `messageHeadline` cuts a long first line at about 70 characters with "…".)
pub fn commits_of(history: &Value, seen: &mut HashSet<String>, into: &mut Vec<Commit>) {
    let s = |v: &Value| v.as_str().unwrap_or("").to_string();
    for c in nodes(history) {
        let Some(id) = c["oid"].as_str() else {
            continue;
        };
        if !seen.insert(id.to_string()) {
            continue;
        }
        let message = c["message"].as_str().unwrap_or("").trim();
        let (author, email) = (s(&c["author"]["name"]), s(&c["author"]["email"]));
        let (sessions, coauthors) = crate::who::trailers(message);
        let session = crate::who::first_session(&sessions);
        into.push(Commit {
            id: id.to_string(),
            parents: nodes(&c["parents"])
                .filter_map(|p| p["oid"].as_str().map(str::to_string))
                .collect(),
            who: Who::of(&author, &email, &coauthors, session.as_deref()),
            session,
            author,
            email,
            time: c["committedDate"].as_str().and_then(unix_time).unwrap_or(0),
            subject: subject_of(message).to_string(),
            message: message.to_string(),
        });
    }
}

/// A message's subject: its first line, trimmed.
pub fn subject_of(message: &str) -> &str {
    message.trim().lines().next().unwrap_or("").trim()
}

/// A message's body: what follows its first line, trimmed.
pub fn body_of(message: &str) -> &str {
    message
        .trim()
        .split_once('\n')
        .map_or("", |(_, b)| b.trim())
}

/// A GraphQL string literal: JSON's escaping is GraphQL's.
pub fn quote(s: &str) -> String {
    Value::from(s).to_string()
}

/// `owner/name` of a remote's address on GitHub, in any form git takes: `https://`, with or
/// without a user name in it, `ssh://` or `git@github.com:owner/name`. `None` for any other
/// host, whatever its name holds.
pub fn slug_of_url(url: &str) -> Option<String> {
    let url = url.trim();
    let (authority, path) = match url.split_once("://") {
        Some((_, rest)) => rest.split_once('/')?,
        None => url.split_once(':')?,
    };
    let host = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    let host = host.split_once(':').map_or(host, |(h, _)| h);
    // The last is GitHub's ssh over the https port.
    if !["github.com", "www.github.com", "ssh.github.com"]
        .iter()
        .any(|h| host.eq_ignore_ascii_case(h))
    {
        return None;
    }
    let path = path.trim_matches('/');
    let (owner, name) = path.strip_suffix(".git").unwrap_or(path).split_once('/')?;
    let plain = |s: &str| {
        !s.is_empty()
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    };
    (plain(owner) && plain(name)).then(|| format!("{owner}/{name}"))
}

/// Seconds since 1970 for an ISO 8601 UTC time as GitHub writes it:
/// `2026-11-01T14:05:00Z`.
pub fn unix_time(s: &str) -> Option<i64> {
    let b = s.as_bytes();
    if b.len() < 19 {
        return None;
    }
    let n = |r: std::ops::Range<usize>| s.get(r)?.parse::<i64>().ok();
    let (y, m, d) = (n(0..4)?, n(5..7)?, n(8..10)?);
    let (hh, mm, ss) = (n(11..13)?, n(14..16)?, n(17..19)?);
    // Days from 1970-01-01 to y-m-d, by the civil-from-days algorithm.
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(days * 86_400 + hh * 3_600 + mm * 60 + ss)
}

/// Newest first, with every commit after all of its children (what the
/// graph layout needs, as `git log --date-order` gives): of the commits
/// whose children are all placed, the newest goes next, the first read on a tie.
pub fn date_order(commits: Vec<Commit>) -> Vec<Commit> {
    use std::collections::{BinaryHeap, HashMap};
    let index: HashMap<&str, usize> = commits
        .iter()
        .enumerate()
        .map(|(i, c)| (c.id.as_str(), i))
        .collect();
    let mut children = vec![0usize; commits.len()];
    for c in &commits {
        for p in &c.parents {
            if let Some(&i) = index.get(p.as_str()) {
                children[i] += 1;
            }
        }
    }
    let mut ready: BinaryHeap<(i64, std::cmp::Reverse<usize>)> = children
        .iter()
        .enumerate()
        .filter(|(_, n)| **n == 0)
        .map(|(i, _)| (commits[i].time, std::cmp::Reverse(i)))
        .collect();
    let mut order = Vec::with_capacity(commits.len());
    while let Some((_, std::cmp::Reverse(i))) = ready.pop() {
        order.push(i);
        for p in &commits[i].parents {
            if let Some(&j) = index.get(p.as_str()) {
                children[j] -= 1;
                if children[j] == 0 {
                    ready.push((commits[j].time, std::cmp::Reverse(j)));
                }
            }
        }
    }
    let mut slots: Vec<Option<Commit>> = commits.into_iter().map(Some).collect();
    order.into_iter().filter_map(|i| slots[i].take()).collect()
}

/// An open pull request for tests, here and in the PC app.
pub fn tests_pr() -> Pr {
    Pr {
        number: 1,
        title: "t".into(),
        url: String::new(),
        state: PrState::Open,
        author: "a".into(),
        head_branch: "b".into(),
        head_oid: String::new(),
        cross_repo: false,
        review: Review::None,
        reviewers: Vec::new(),
        review_requested: false,
        checks: Checks::None,
        mergeable: Mergeable::Unknown,
        updated_at: "2026-11-01T00:00:00Z".into(),
        id: String::new(),
        merged_at: String::new(),
        merge_oid: String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// A pull request node as GitHub sends it for [`PR_FRAGMENT`].
    pub fn node(number: u64, state: &str, draft: bool) -> Value {
        json!({
            "number": number, "title": format!("PR {number}"),
            "url": format!("https://github.com/o/r/pull/{number}"),
            "state": state, "isDraft": draft, "updatedAt": format!("2026-11-0{number}T00:00:00Z"),
            "author": {"login": "someone"}, "headRefName": format!("b{number}"),
            "headRefOid": "abc", "reviewDecision": null, "mergeable": "UNKNOWN",
            "reviewRequests": {"nodes": []},
            "commits": {"nodes": [{"commit": {"statusCheckRollup": null}}]}
        })
    }

    #[test]
    fn reads_a_pull_request() {
        let mut n = node(1, "OPEN", false);
        n["reviewDecision"] = json!("CHANGES_REQUESTED");
        n["mergeable"] = json!("CONFLICTING");
        n["reviewRequests"]["nodes"] = json!([
            {"requestedReviewer": {"login": "oleroma"}},
            {"requestedReviewer": {}}
        ]);
        n["commits"]["nodes"][0]["commit"]["statusCheckRollup"] = json!({"state": "FAILURE"});
        let p = pr(&n, "oleroma").unwrap();
        assert_eq!(p.state, PrState::Open);
        assert!(p.review_requested);
        assert_eq!(p.reviewers, ["oleroma"]);
        assert_eq!(p.review, Review::ChangesRequested);
        assert_eq!(p.mergeable, Mergeable::Conflicts);
        assert_eq!(p.checks, Checks::Failing);
        assert!(p.needs_attention());
        assert!(
            !pr(&n, "").unwrap().review_requested,
            "no login asks nothing"
        );
        assert_eq!(
            pr(&node(2, "OPEN", true), "").unwrap().state,
            PrState::Draft
        );
        assert_eq!(
            pr(&node(3, "MERGED", false), "").unwrap().state,
            PrState::Merged
        );
        assert_eq!(pr(&node(4, "ODD", false), ""), None);
    }

    #[test]
    fn the_fragment_is_read_only_and_balanced() {
        for q in [PR_FRAGMENT, COMMIT_FIELDS] {
            assert!(!q.to_lowercase().contains("mutation"));
            assert_eq!(q.matches('{').count(), q.matches('}').count());
        }
    }

    #[test]
    fn a_pr_is_for_its_own_branch_only() {
        let tips = |oid: &str| vec![("refs/heads/b".to_string(), oid.to_string())];
        let mut pr = tests_pr();
        pr.head_oid = "old".into();
        assert!(pr.is_for("b", &tips("new")));
        assert!(!pr.is_for("c", &tips("new")));
        pr.state = PrState::Merged;
        // A merged PR claims the branch only while it still points at its head.
        assert!(pr.is_for("b", &tips("old")));
        assert!(!pr.is_for("b", &tips("new")));
        assert!(pr.is_for("b", &[]));
        // A fork's PR with the same branch name never does.
        pr.cross_repo = true;
        assert!(!pr.is_for("b", &tips("old")));
    }

    #[test]
    fn reads_iso_times() {
        assert_eq!(unix_time("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(unix_time("2026-11-01T14:05:00Z"), Some(1_793_541_900));
        assert_eq!(unix_time("2000-02-29T12:00:00Z"), Some(951_825_600));
        assert_eq!(unix_time("nope"), None);
    }

    #[test]
    fn reads_commits_once_with_whole_subjects() {
        let long = "A subject line well over seventy characters long, which GitHub's headline cuts";
        let history = json!({"nodes": [
            {"oid": "b", "committedDate": "1970-01-01T00:00:10Z",
             "message": format!("  {long}\n\nThe body.\n"), "author": {"name": "A", "email": "a@x"},
             "parents": {"nodes": [{"oid": "a"}]}},
            {"oid": "a", "committedDate": "1970-01-01T00:00:05Z", "message": "Root",
             "author": {"name": "A"}, "parents": {"nodes": []}},
        ]});
        let mut seen = HashSet::from(["a".to_string()]);
        let mut into = Vec::new();
        commits_of(&history, &mut seen, &mut into);
        assert_eq!(into.len(), 1);
        let c = &into[0];
        assert_eq!(
            (c.id.as_str(), c.time, c.parents.as_slice()),
            ("b", 10, ["a".to_string()].as_slice())
        );
        assert_eq!(c.subject, long);
        assert_eq!(body_of(&c.message), "The body.");
        assert_eq!(body_of("One line"), "");
        assert_eq!(quote("a\"b"), "\"a\\\"b\"");
    }

    #[test]
    fn date_order_puts_children_first_then_newest() {
        let c = |id: &str, time: i64, parents: &[&str]| Commit {
            id: id.into(),
            parents: parents.iter().map(|p| p.to_string()).collect(),
            author: String::new(),
            email: String::new(),
            time,
            subject: String::new(),
            ..Default::default()
        };
        // The child f1 has a clock before its parent root, but still comes first.
        let out = date_order(vec![
            c("root", 5, &[]),
            c("m1", 2, &["root"]),
            c("f1", 4, &["root"]),
            c("m2", 3, &["m1"]),
        ]);
        let ids: Vec<&str> = out.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(ids, ["f1", "m2", "m1", "root"]);
    }

    #[test]
    fn knows_githubs_addresses_from_others() {
        for url in [
            "https://github.com/a/b",
            "https://github.com/a/b.git/",
            "https://olex@github.com/a/b.git",
            "https://olex:x@GitHub.com/a/b",
            "ssh://git@github.com/a/b.git",
            "ssh://git@ssh.github.com:443/a/b.git",
            "git@github.com:a/b.git",
            "github.com:/a/b",
            "git://github.com/a/b",
        ] {
            assert_eq!(slug_of_url(url).as_deref(), Some("a/b"), "{url}");
        }
        for url in [
            "https://notgithub.com/a/b",
            "https://github.com.evil.com/a/b",
            "https://github.com@evil.com/a/b",
            "https://evil.com/github.com/a/b",
            "git@gitlab.com:a/b.git",
            "https://github.com/a",
            "https://github.com/a/b/c",
            "https://github.com/a/b?c",
            "/home/x/github.com/a/b",
            "",
        ] {
            assert_eq!(slug_of_url(url), None, "{url}");
        }
    }
}
