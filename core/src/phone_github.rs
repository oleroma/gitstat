//! The phone's GitHub reader: the queries it sends and how it reads the answers, JSON in and
//! out for the native library. The phone only sends them (over HTTPS, with its token) and
//! keeps the repos it gets back. Pull requests and commits are read as the PC reads them
//! ([`crate::github`]).

use crate::commits::Commit;
use crate::github::{
    COMMIT_FIELDS, Checks, Mergeable, PR_FRAGMENT, PrState, body_of, commits_of, date_order, nodes,
    pr, quote,
};
use serde_json::{Map, Value, json};
use std::collections::HashSet;

/// Branches read per repo with their commits, newest first.
pub const MAX_BRANCHES: usize = 30;
/// Branches a page of the rest of them reads, without their commits.
pub const REST_BRANCHES: usize = 50;
/// Commits read from the default branch, and from each other branch, for the trees.
pub const MAIN_DEPTH: usize = 60;
pub const BRANCH_DEPTH: usize = 25;
/// Commits read from the first open end when scrolling asks for more, and from each other one.
pub const MORE_DEPTH: usize = 100;
pub const MORE_OTHER_DEPTH: usize = 30;
pub const MAX_OPEN: usize = 30;
pub const MAX_MERGED: usize = 50;
/// Larger repo icons are left out; the PC refuses ones over 1 MB, but these ride in every read.
pub const MAX_ICON_BYTES: u64 = 64 * 1024;
/// The most of a subject and of a body kept in the snapshot, in characters.
const MAX_SUBJECT: usize = 500;
const MAX_BODY: usize = 4_000;

/// `owner` and `name` of an `owner/name` slug.
fn split(slug: &str) -> (&str, &str) {
    slug.split_once('/').unwrap_or((slug, ""))
}

/// The query reading the repos `[[slug, default branch], ...]`, each under alias `r<i>`: every
/// branch compared with the default branch, recent commits, open pull requests, the heads of
/// merged ones, and the repo's icon.
///
/// Each branch is compared through `Ref.compare(headRef:)`, whose base is the branch and head
/// the default branch: so `behindBy` counts the branch's commits the default branch doesn't
/// have, and `aheadBy` the default branch's commits the branch doesn't have.
pub fn details_query(input: &str) -> Result<String, String> {
    let repos: Vec<(String, String)> = serde_json::from_str(input).map_err(|e| e.to_string())?;
    let mut q = String::from("query{");
    for (i, (slug, default)) in repos.iter().enumerate() {
        let (owner, name) = split(slug);
        q.push_str(&format!(
            "r{i}:repository(owner:{},name:{}){{pushedAt \
             defaultBranchRef{{target{{oid ...on Commit{{statusCheckRollup{{state}} \
             history(first:{MAIN_DEPTH}){{nodes{{{COMMIT_FIELDS}}}}}}}}}}} \
             refs(refPrefix:\"refs/heads/\",first:{MAX_BRANCHES},\
             orderBy:{{field:TAG_COMMIT_DATE,direction:DESC}}){{totalCount pageInfo{{hasNextPage endCursor}} \
             nodes{{name target{{oid ...on Commit{{committedDate \
             history(first:{BRANCH_DEPTH}){{nodes{{{COMMIT_FIELDS}}}}}}}}} \
             compare(headRef:{}){{aheadBy behindBy}}}}}} \
             open:pullRequests(states:OPEN,first:{MAX_OPEN},\
             orderBy:{{field:UPDATED_AT,direction:DESC}}){{nodes{{...pr}}}} \
             merged:pullRequests(states:MERGED,first:{MAX_MERGED},\
             orderBy:{{field:UPDATED_AT,direction:DESC}}){{nodes{{headRefName headRefOid isCrossRepository}}}} \
             icon:object(expression:\"HEAD:.gitstat/icon.svg\"){{...on Blob{{text byteSize isBinary}}}}}} ",
            quote(owner),
            quote(name),
            quote(default),
        ));
    }
    q.push('}');
    q.push_str(PR_FRAGMENT);
    Ok(q)
}

/// What GitHub answered `response`: its `data`, or why there's none (the first GraphQL
/// error, or GitHub's own message).
fn data(response: &str) -> Result<Map<String, Value>, String> {
    let Ok(Value::Object(mut root)) = serde_json::from_str::<Value>(response) else {
        return Err("GitHub sent something that isn't JSON".into());
    };
    if let Some(Value::Object(data)) = root.remove("data") {
        return Ok(data);
    }
    let root = Value::Object(root);
    let error = root["errors"][0]["message"]
        .as_str()
        .or(root["message"].as_str())
        .unwrap_or("GitHub sent no data");
    Err(error.to_string())
}

/// Reads [`details_query`]'s `response` for the repos `[[slug, url, default branch], ...]`.
///
/// Output: `{"error": why}` when GitHub sent nothing to read, else `{"repos": [...]}`, one
/// per repo in order: `{"problem": why}` when GitHub had nothing for it, else its `pushedAt`,
/// `icon`, `defaultTip`, `commits` (newest first, children before parents), `checks`,
/// `branches` (all but the default one, newest first), `branchCount`, `branchesAfter` (where
/// the branches not read start, for [`rest_query`], or null) and `openPrs`, named as the
/// phone's `Repo` names them.
pub fn details_json(repos: &str, response: &str) -> Result<String, String> {
    let repos: Vec<(String, String, String)> =
        serde_json::from_str(repos).map_err(|e| e.to_string())?;
    let data = match data(response) {
        Ok(d) => d,
        Err(e) => return Ok(json!({ "error": e }).to_string()),
    };
    let read: Vec<Value> = repos
        .iter()
        .enumerate()
        .map(|(i, (_, url, default))| match data.get(&format!("r{i}")) {
            Some(o) if o["refs"].is_object() => repo(o, url, default),
            Some(Value::Object(_)) => {
                json!({ "problem": "GitHub didn't say what branches this repo has" })
            }
            _ => json!({ "problem": "GitHub returned nothing for this repo" }),
        })
        .collect();
    Ok(json!({ "repos": read }).to_string())
}

/// One repo of [`details_json`].
fn repo(o: &Value, url: &str, default: &str) -> Value {
    let head = &o["defaultBranchRef"]["target"];
    let open: Vec<Value> = nodes(&o["open"])
        .filter_map(|n| pr(n, ""))
        .filter(|p| p.is_open() && !p.url.is_empty())
        .map(|p| {
            json!({
                "number": p.number, "title": p.title, "url": p.url,
                "draft": p.state == PrState::Draft, "headBranch": p.head_branch,
                "author": p.author, "updatedAt": p.updated_at, "review": p.review.name(),
                "reviewers": p.reviewers, "checks": p.checks.name(),
                "conflicts": p.mergeable == Mergeable::Conflicts, "head": p.head_oid,
                "fork": p.cross_repo,
            })
        })
        .collect();
    let merged: HashSet<(&str, &str)> = nodes(&o["merged"])
        .filter(|p| !p["isCrossRepository"].as_bool().unwrap_or(false))
        .filter_map(|p| {
            Some((
                p["headRefName"].as_str()?,
                p["headRefOid"].as_str().unwrap_or(""),
            ))
        })
        .collect();
    let refs = &o["refs"];
    let branches: Vec<Value> = nodes(refs)
        .filter_map(|b| {
            let mut branch = branch(b, url, default, |name, tip| merged.contains(&(name, tip)))?;
            // A fork's branch can have the same name; it isn't this one.
            let own = |p: &&Value| p["headBranch"] == branch["name"] && p["fork"] == false;
            if let Some(p) = open.iter().find(own) {
                branch["pr"] = p.clone();
            }
            Some(branch)
        })
        .collect();
    let mut seen = HashSet::new();
    let mut commits = Vec::new();
    commits_of(&head["history"], &mut seen, &mut commits);
    for b in nodes(refs) {
        commits_of(&b["target"]["history"], &mut seen, &mut commits);
    }
    let icon = &o["icon"];
    let icon = icon["text"].as_str().filter(|_| {
        !icon["isBinary"].as_bool().unwrap_or(false)
            && icon["byteSize"].as_u64().unwrap_or(0) <= MAX_ICON_BYTES
    });
    let mut out = json!({
        "icon": icon,
        "defaultTip": head["oid"].as_str().unwrap_or(""),
        "commits": commits_json(date_order(commits)),
        "checks": Checks::of(head["statusCheckRollup"]["state"].as_str()).name(),
        "branchCount": refs["totalCount"].as_u64().unwrap_or(branches.len() as u64 + 1),
        "branches": branches,
        "branchesAfter": after(refs),
        "openPrs": open,
    });
    if let Some(at) = o["pushedAt"].as_str() {
        out["pushedAt"] = at.into();
    }
    out
}

/// The branch `b` as the phone's `Branch` holds it, or none for the default one; `merged`
/// says whether a merged pull request took in a branch's tip. `compared` is false when GitHub
/// didn't compare it with the default branch, so nothing tells whether it is merged.
fn branch(
    b: &Value,
    url: &str,
    default: &str,
    merged: impl Fn(&str, &str) -> bool,
) -> Option<Value> {
    let name = b["name"].as_str().filter(|&n| n != default)?;
    let tip = b["target"]["oid"].as_str().unwrap_or("");
    let not_in_main = b["compare"]["behindBy"].as_u64();
    Some(json!({
        "name": name,
        "url": format!("{url}/tree/{}", name.split('/').map(encode).collect::<Vec<_>>().join("/")),
        "notInMain": not_in_main.unwrap_or(0),
        "mainAhead": b["compare"]["aheadBy"].as_u64().unwrap_or(0),
        "compared": not_in_main.is_some(),
        "committedAt": b["target"]["committedDate"].as_str().unwrap_or(""),
        "mergedByPr": !tip.is_empty() && merged(name, tip),
        "tip": tip,
    }))
}

/// Where the page after `refs` starts, when there is one.
fn after(refs: &Value) -> Option<&str> {
    let page = &refs["pageInfo"];
    page["endCursor"]
        .as_str()
        .filter(|_| page["hasNextPage"] == true)
}

/// The query reading a page of the branches a [`details_query`] left out, of `{"slug": slug,
/// "default": default branch, "after": where the page starts}`: each compared with the default
/// branch, with the heads of its own merged pull requests, and without its commits.
pub fn rest_query(input: &str) -> Result<String, String> {
    let v: Value = serde_json::from_str(input).map_err(|e| e.to_string())?;
    let text = |key: &str| v[key].as_str().ok_or_else(|| format!("no {key}"));
    let (owner, name) = split(text("slug")?);
    Ok(format!(
        "query{{repository(owner:{},name:{}){{refs(refPrefix:\"refs/heads/\",first:{REST_BRANCHES},\
         after:{},orderBy:{{field:TAG_COMMIT_DATE,direction:DESC}}){{pageInfo{{hasNextPage endCursor}} \
         nodes{{name target{{oid ...on Commit{{committedDate}}}} \
         compare(headRef:{}){{aheadBy behindBy}} \
         merged:associatedPullRequests(states:MERGED,last:5){{nodes{{headRefOid isCrossRepository}}}}}}}}}}}}",
        quote(owner),
        quote(name),
        quote(text("after")?),
        quote(text("default")?),
    ))
}

/// Reads [`rest_query`]'s `response` for the repo `{"url": url, "default": default branch}`:
/// `{"error": why}`, or `{"branches": [...], "after": where the next page starts or null}`.
pub fn rest_json(input: &str, response: &str) -> Result<String, String> {
    let v: Value = serde_json::from_str(input).map_err(|e| e.to_string())?;
    let text = |key: &str| v[key].as_str().ok_or_else(|| format!("no {key}"));
    let (url, default) = (text("url")?, text("default")?);
    let data = match data(response) {
        Ok(d) => d,
        Err(e) => return Ok(json!({ "error": e }).to_string()),
    };
    let refs = &data.get("repository").unwrap_or(&Value::Null)["refs"];
    let branches: Vec<Value> = nodes(refs)
        .filter_map(|b| {
            let merged = |_: &str, tip: &str| {
                nodes(&b["merged"])
                    .any(|p| p["headRefOid"] == tip && p["isCrossRepository"] != true)
            };
            branch(b, url, default, merged)
        })
        .collect();
    Ok(json!({ "branches": branches, "after": after(refs) }).to_string())
}

/// Commits as the phone's `Commit` holds them.
fn commits_json(commits: Vec<Commit>) -> Vec<Value> {
    commits
        .into_iter()
        .map(|c| {
            json!({
                "id": c.id, "parents": c.parents, "time": c.time, "author": c.author,
                "subject": c.subject.chars().take(MAX_SUBJECT).collect::<String>(),
                "body": body_of(&c.message).chars().take(MAX_BODY).collect::<String>(),
            })
        })
        .collect()
}

/// A path segment percent-encoded as Java's `URLEncoder` does, with spaces as `%20`.
fn encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'*' | b'_') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// The query reading older history of `{"slug": slug, "roots": [commit ids]}`: from each root,
/// the first deeper than the rest, under alias `h<i>`.
pub fn more_query(input: &str) -> Result<String, String> {
    let v: Value = serde_json::from_str(input).map_err(|e| e.to_string())?;
    let (owner, name) = split(v["slug"].as_str().ok_or("no slug")?);
    let mut q = format!(
        "query{{repository(owner:{},name:{}){{",
        quote(owner),
        quote(name)
    );
    for (i, id) in v["roots"].as_array().ok_or("no roots")?.iter().enumerate() {
        let id = id.as_str().ok_or("bad root")?;
        let depth = if i == 0 { MORE_DEPTH } else { MORE_OTHER_DEPTH };
        q.push_str(&format!(
            "h{i}:object(oid:{}){{...on Commit{{history(first:{depth}){{nodes{{{COMMIT_FIELDS}}}}}}}}} ",
            quote(id)
        ));
    }
    q.push_str("}}");
    Ok(q)
}

/// Reads [`more_query`]'s `response` for `count` roots: `{"error": why}`, or `{"commits": [...]}`
/// with each commit once, in the order read (the phone orders them with the ones it has).
pub fn more_json(response: &str, count: usize) -> String {
    let data = match data(response) {
        Ok(d) => d,
        Err(e) => return json!({ "error": e }).to_string(),
    };
    let repo = data.get("repository").unwrap_or(&Value::Null);
    let mut seen = HashSet::new();
    let mut commits = Vec::new();
    for i in 0..count {
        commits_of(&repo[format!("h{i}")]["history"], &mut seen, &mut commits);
    }
    json!({ "commits": commits_json(commits) }).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn balanced(q: &str) {
        let mut depth = 0i32;
        for ch in q.chars() {
            depth += match ch {
                '{' => 1,
                '}' => -1,
                _ => 0,
            };
            assert!(depth >= 0, "{q}");
        }
        assert_eq!(depth, 0, "{q}");
        assert!(q.starts_with("query{") && !q.contains("mutation"));
    }

    #[test]
    fn queries_are_read_only_balanced_and_quoted() {
        let q = details_query(r#"[["o/n\"x", "trunk\""], ["o/b", "dev"]]"#).unwrap();
        balanced(&q);
        assert!(q.contains(r#"compare(headRef:"trunk\""){"#), "{q}");
        assert!(q.contains(r#"name:"n\"x""#), "{q}");
        assert!(q.contains("r1:repository"));
        let q = more_query(r#"{"slug": "o/n", "roots": ["m1", "b1"]}"#).unwrap();
        balanced(&q);
        assert!(q.contains(&format!(
            "h0:object(oid:\"m1\"){{...on Commit{{history(first:{MORE_DEPTH})"
        )));
        assert!(q.contains(&format!("history(first:{MORE_OTHER_DEPTH})")));
    }

    #[test]
    fn reads_branches_prs_and_commits() {
        let response = json!({"data": {
            "r0": {"pushedAt": "2026-11-20T10:00:00Z",
              "defaultBranchRef": {"target": {"oid": "a1", "statusCheckRollup": {"state": "SUCCESS"},
                "history": {"nodes": [
                  {"oid": "a1", "committedDate": "1970-01-01T00:00:20Z", "message": "Two\n\nWhy.",
                   "author": {"name": "A"}, "parents": {"nodes": [{"oid": "a0"}]}},
                  {"oid": "a0", "committedDate": "1970-01-01T00:00:10Z", "message": "One",
                   "author": {"name": "A"}, "parents": {"nodes": []}}]}}},
              "refs": {"totalCount": 3, "nodes": [
                {"name": "main", "target": {"oid": "a1"}, "compare": {"aheadBy": 0, "behindBy": 0}},
                {"name": "wip/phone app", "target": {"oid": "e1", "committedDate": "2026-11-01T10:00:00Z",
                  "history": {"nodes": [
                    {"oid": "e1", "committedDate": "1970-01-01T00:00:15Z", "message": "Wip",
                     "author": {"name": "B"}, "parents": {"nodes": [{"oid": "a0"}]}}]}},
                 "compare": {"aheadBy": 1, "behindBy": 5}},
                {"name": "squashed", "target": {"oid": "c1"}, "compare": {"aheadBy": 3, "behindBy": 4}}]},
              "open": {"nodes": [
                {"number": 7, "title": "Phone app", "url": "https://github.com/o/n/pull/7",
                 "state": "OPEN", "isDraft": true, "headRefName": "wip/phone app", "headRefOid": "e1",
                 "isCrossRepository": false, "reviewDecision": "CHANGES_REQUESTED", "mergeable": "CONFLICTING",
                 "reviewRequests": {"nodes": [{"requestedReviewer": {"login": "ana"}}]},
                 "commits": {"nodes": [{"commit": {"statusCheckRollup": {"state": "FAILURE"}}}]}},
                {"number": 8, "url": "u", "state": "OPEN", "headRefName": "squashed", "isCrossRepository": true}]},
              "merged": {"nodes": [{"headRefName": "squashed", "headRefOid": "c1", "isCrossRepository": false}]},
              "icon": {"text": "<svg/>", "byteSize": 6, "isBinary": false}},
            "r1": null
        }});
        let out: Value = serde_json::from_str(
            &details_json(
                r#"[["o/n", "https://github.com/o/n", "main"], ["o/m", "u", "main"]]"#,
                &response.to_string(),
            )
            .unwrap(),
        )
        .unwrap();
        let r = &out["repos"][0];
        assert_eq!(
            out["repos"][1]["problem"],
            "GitHub returned nothing for this repo"
        );
        assert_eq!(r["checks"], "PASSING");
        assert_eq!(r["icon"], "<svg/>");
        assert_eq!(r["branchCount"], 3);
        let ids: Vec<&str> = r["commits"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["id"].as_str().unwrap())
            .collect();
        assert_eq!(ids, ["a1", "e1", "a0"]);
        assert_eq!(r["commits"][0]["body"], "Why.");
        let wip = &r["branches"][0];
        assert_eq!(wip["url"], "https://github.com/o/n/tree/wip/phone%20app");
        assert_eq!(
            (wip["notInMain"].as_u64(), wip["mainAhead"].as_u64()),
            (Some(5), Some(1))
        );
        assert_eq!(wip["pr"]["number"], 7);
        assert_eq!(wip["pr"]["draft"], true);
        assert_eq!(wip["pr"]["review"], "CHANGES_REQUESTED");
        assert_eq!(wip["pr"]["checks"], "FAILING");
        assert_eq!(wip["pr"]["conflicts"], true);
        assert_eq!(wip["pr"]["reviewers"], json!(["ana"]));
        let squashed = &r["branches"][1];
        assert_eq!(squashed["mergedByPr"], true);
        assert!(
            squashed.get("pr").is_none(),
            "a fork's PR isn't this repo's branch's"
        );
        // It is open all the same, so it is listed.
        let open: Vec<_> = r["openPrs"].as_array().unwrap().iter().collect();
        assert_eq!(open.len(), 2);
        assert_eq!(open[0]["fork"], false);
        assert_eq!(
            (&open[1]["number"], &open[1]["fork"]),
            (&json!(8), &json!(true))
        );
    }

    #[test]
    fn says_when_branches_were_not_read_or_compared() {
        let read = |refs: Value| -> Value {
            let response = json!({"data": {"r0": {"refs": refs}}}).to_string();
            let out = details_json(r#"[["o/n", "u", "main"]]"#, &response).unwrap();
            serde_json::from_str::<Value>(&out).unwrap()["repos"][0].clone()
        };
        let r = read(json!({"totalCount": 40,
            "pageInfo": {"hasNextPage": true, "endCursor": "abc"},
            "nodes": [{"name": "a", "target": {"oid": "a1"}, "compare": null}]}));
        assert_eq!(r["branches"][0]["compared"], false);
        assert_eq!(r["branchesAfter"], "abc");
        assert!(read(Value::Null)["problem"].is_string());
    }

    #[test]
    fn reads_the_rest_of_the_branches() {
        let q = rest_query(r#"{"slug": "o/n", "default": "main", "after": "abc"}"#).unwrap();
        balanced(&q);
        assert!(q.contains("after:\"abc\""), "{q}");
        assert!(q.contains("compare(headRef:\"main\")"), "{q}");
        let response = json!({"data": {"repository": {"refs": {
            "pageInfo": {"hasNextPage": false, "endCursor": "z"},
            "nodes": [
                {"name": "main", "target": {"oid": "m"}, "compare": {"aheadBy": 0, "behindBy": 0}},
                {"name": "squashed", "target": {"oid": "s1"}, "compare": {"aheadBy": 3, "behindBy": 4},
                 "merged": {"nodes": [{"headRefOid": "s1", "isCrossRepository": false}]}},
                {"name": "old", "target": {"oid": "o1"}, "compare": {"aheadBy": 3, "behindBy": 2},
                 "merged": {"nodes": [{"headRefOid": "o0", "isCrossRepository": false}]}}]}}}});
        let out: Value = serde_json::from_str(
            &rest_json(r#"{"url": "u", "default": "main"}"#, &response.to_string()).unwrap(),
        )
        .unwrap();
        assert_eq!(out["after"], Value::Null);
        let of = |i: usize| {
            (
                &out["branches"][i]["name"],
                &out["branches"][i]["mergedByPr"],
            )
        };
        assert_eq!(of(0), (&json!("squashed"), &json!(true)));
        assert_eq!(of(1), (&json!("old"), &json!(false)));
        assert_eq!(out["branches"][1]["notInMain"], 2);
    }

    #[test]
    fn reads_errors_and_more_history() {
        let e = |r: &str| {
            serde_json::from_str::<Value>(&details_json("[]", r).unwrap()).unwrap()["error"].clone()
        };
        assert_eq!(e("<html>"), "GitHub sent something that isn't JSON");
        assert_eq!(
            e(r#"{"errors":[{"message":"Something went wrong"}]}"#),
            "Something went wrong"
        );
        assert_eq!(e(r#"{"message":"Bad credentials"}"#), "Bad credentials");
        assert_eq!(e(r#"{"data":null}"#), "GitHub sent no data");
        let more: Value = serde_json::from_str(&more_json(
            r#"{"data":{"repository":{"h0":{"history":{"nodes":[
              {"oid":"m1","committedDate":"2026-01-01T00:00:10Z","message":"one","author":{"name":"a"},"parents":{"nodes":[]}}]}},
              "h1":null}}}"#,
            2,
        ))
        .unwrap();
        assert_eq!(more["commits"][0]["id"], "m1");
        assert_eq!(more["commits"][0]["subject"], "one");
    }
}
