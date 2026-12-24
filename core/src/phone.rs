//! The phone's way in: its tree laid out by [`crate::graph`], as JSON in and out, so the
//! native library (`android/native`) is a thin JNI wrapper and this stays testable anywhere.

use crate::commits::{Commit, Ref};
use crate::graph::{Class, Context, Layout};
use serde_json::{Value, json};

/// Lays out a phone repo's commits as the PC lays out a clone checked out on its default
/// branch, with each branch a local ref.
///
/// Input: `{"default_branch": "main", "default_tip": id or null, "tips": [[id, [names]]],
/// "commits": [[id, [parent ids]]]}`, commits newest first with children before parents and
/// each tip's names in the order they take a commit (the default branch's first).
///
/// Output: `{"width": n, "branches": [names], "nodes": [lane, class, branch, merge, ...],
/// "edges": [child row, child lane, via, parent row, parent lane, first, ...]}`, flat so the
/// phone reads it fast: a class is 0 trunk, 1 merged, 2 branch; -1 stands for none.
pub fn layout_json(input: &str) -> Result<String, String> {
    let v: Value = serde_json::from_str(input).map_err(|e| e.to_string())?;
    let default = v["default_branch"].as_str().ok_or("no default_branch")?;
    let tip = v["default_tip"].as_str();
    let mut ctx = Context {
        default_branch: Some(default.to_string()),
        default_tip: tip.map(str::to_string),
        ..Context::default()
    };
    ctx.refs.head = tip.map(str::to_string);
    ctx.refs.head_branch = Some(default.to_string());
    for t in v["tips"].as_array().ok_or("no tips")? {
        let id = t[0].as_str().ok_or("bad tip")?;
        for name in t[1].as_array().ok_or("bad tip")? {
            ctx.refs
                .insert(id, Ref::Local(name.as_str().ok_or("bad tip")?.to_string()));
        }
    }
    let commits = v["commits"]
        .as_array()
        .ok_or("no commits")?
        .iter()
        .map(|c| {
            Ok(Commit {
                id: c[0].as_str().ok_or("bad commit")?.to_string(),
                parents: c[1]
                    .as_array()
                    .ok_or("bad commit")?
                    .iter()
                    .map(|p| p.as_str().map(str::to_string).ok_or("bad parent"))
                    .collect::<Result<_, _>>()?,
                author: String::new(),
                email: String::new(),
                time: 0,
                subject: String::new(),
                message: String::new(),
            })
        })
        .collect::<Result<Vec<_>, &str>>()?;
    let mut l = Layout::new(&ctx);
    l.push(&commits, &ctx);
    let none = -1i64;
    let mut nodes = Vec::with_capacity(l.nodes.len() * 4);
    for n in &l.nodes {
        nodes.push(n.lane as i64);
        nodes.push(match n.class {
            Class::Trunk => 0,
            Class::Merged => 1,
            _ => 2,
        });
        nodes.push(n.branch.map_or(none, |b| b as i64));
        nodes.push(i64::from(n.merge));
    }
    let mut edges = Vec::with_capacity(l.edges.len() * 6);
    for e in &l.edges {
        edges.extend([e.child.0 as i64, e.child.1 as i64, e.via as i64]);
        edges.push(e.parent.map_or(none, |p| p.0 as i64));
        edges.push(e.parent.map_or(none, |p| p.1 as i64));
        edges.push(i64::from(e.first));
    }
    Ok(
        json!({ "width": l.width.max(1), "branches": l.branches, "nodes": nodes, "edges": edges })
            .to_string(),
    )
}

/// A clone's state in words, as the PC writes it: input `{"ahead", "behind", "dirty",
/// "has_upstream", "error", "operation", "detached", "unpushed": [names], "stashes"}`, output
/// `{"label", "synced", "tone"}` (`green`, `amber` or `red`).
pub fn status_json(input: &str) -> Result<String, String> {
    let v: Value = serde_json::from_str(input).map_err(|e| e.to_string())?;
    let n = |k: &str| v[k].as_u64().unwrap_or(0) as u32;
    let unpushed: Vec<&str> = v["unpushed"]
        .as_array()
        .map_or(Vec::new(), |a| a.iter().filter_map(Value::as_str).collect());
    let state = crate::status::State {
        ahead: n("ahead"),
        behind: n("behind"),
        dirty: v["dirty"].as_bool().unwrap_or(false),
        has_upstream: v["has_upstream"].as_bool().unwrap_or(false),
        error: v["error"].as_str(),
        operation: v["operation"].as_str(),
        detached: v["detached"].as_str(),
        unpushed,
        stashes: n("stashes"),
    };
    Ok(
        json!({ "label": state.label(), "synced": state.is_synced(), "tone": state.tone().name() })
            .to_string(),
    )
}

/// A repo's health, as the PC's health view works it out: input `{"now", "stops_at":
/// the newest commit time whose parents weren't read or null, "times": [commit times], "branches": [{"name", "merged", "time", "pr": "open", "draft",
/// "merged", "closed" or null}]}`, output `{"days": [30, oldest first], "partial", "words",
/// "merged", "in_review", "hanging": [branch names, in the order shown]}`.
pub fn health_json(input: &str) -> Result<String, String> {
    use crate::graph::PrState;
    use crate::health::{Activity, Branch, summarize};
    use std::collections::HashMap;
    let v: Value = serde_json::from_str(input).map_err(|e| e.to_string())?;
    let now = v["now"].as_i64().ok_or("no now")?;
    let times = v["times"]
        .as_array()
        .ok_or("no times")?
        .iter()
        .filter_map(Value::as_i64);
    let activity = Activity::of(times, now, v["stops_at"].as_i64());
    let mut prs = HashMap::new();
    let branches: Vec<Branch> = v["branches"]
        .as_array()
        .ok_or("no branches")?
        .iter()
        .map(|b| {
            let name = b["name"].as_str().unwrap_or_default().to_string();
            let pr = match b["pr"].as_str() {
                Some("open") => Some(PrState::Open),
                Some("draft") => Some(PrState::Draft),
                Some("merged") => Some(PrState::Merged),
                Some("closed") => Some(PrState::Closed),
                _ => None,
            };
            if let Some(pr) = pr {
                prs.insert(name.clone(), pr);
            }
            Branch {
                name,
                local: false,
                remote: true,
                merged: b["merged"].as_bool().unwrap_or(false),
                time: b["time"].as_i64().unwrap_or(0),
            }
        })
        .collect();
    let s = summarize(&branches, |name| prs.get(name).copied());
    let names = |list: &[Branch]| list.iter().map(|b| b.name.clone()).collect::<Vec<_>>();
    Ok(json!({
        "days": activity.days.to_vec(),
        "partial": activity.partial,
        "words": activity.words(),
        "merged": names(&s.merged),
        "in_review": names(&s.in_review),
        "hanging": names(&s.hanging),
    })
    .to_string())
}

/// The pull requests with news since the last read, by the PC's rules: input `{"want":
/// {"review", "opened", "checks"}, "old": [prs], "new": [prs]}`, each pr `{"number", "open",
/// "review", "failing", "head"}`; output `[[number, "review", "opened" or "checks"]]`.
pub fn news_json(input: &str) -> Result<String, String> {
    use crate::news::{PrFacts, PrNews, Wanted, pr_news};
    let v: Value = serde_json::from_str(input).map_err(|e| e.to_string())?;
    let facts = |key: &str| -> Result<Vec<PrFacts<'_>>, String> {
        v[key]
            .as_array()
            .ok_or_else(|| format!("no {key}"))?
            .iter()
            .map(|p| {
                Ok(PrFacts {
                    number: p["number"].as_u64().ok_or("bad pr")?,
                    open: p["open"].as_bool().unwrap_or(true),
                    review_requested: p["review"].as_bool().unwrap_or(false),
                    checks_failing: p["failing"].as_bool().unwrap_or(false),
                    head: p["head"].as_str().unwrap_or(""),
                })
            })
            .collect()
    };
    let w = &v["want"];
    let want = Wanted {
        review: w["review"].as_bool().unwrap_or(false),
        opened: w["opened"].as_bool().unwrap_or(false),
        checks: w["checks"].as_bool().unwrap_or(false),
    };
    let out: Vec<Value> = pr_news(want, &facts("old")?, &facts("new")?)
        .into_iter()
        .map(|(n, what)| {
            let what = match what {
                PrNews::ReviewAsked => "review",
                PrNews::Opened => "opened",
                PrNews::ChecksFailed => "checks",
            };
            json!([n, what])
        })
        .collect();
    Ok(Value::Array(out).to_string())
}

/// What may run in a clone, from its own config ([`crate::repo_config`]): input `[[key, value or
/// null], ...]`, output `{"read", "fetch", "warning"}`: whether its state may be read, whether
/// it may be fetched, and what to show when not both. The phone's git library reads none of the
/// settings the core doesn't list, so those pass.
pub fn guard_json(input: &str) -> Result<String, String> {
    use crate::repo_config::{Entry, Guard, classify};
    let v: Value = serde_json::from_str(input).map_err(|e| e.to_string())?;
    let entries = v
        .as_array()
        .ok_or("no entries")?
        .iter()
        .map(|e| {
            let key = e[0].as_str().ok_or("bad entry")?.to_ascii_lowercase();
            Ok((key, e[1].as_str().map(str::to_string)))
        })
        .collect::<Result<Vec<Entry>, &str>>()?;
    let guard = classify(&entries, &|_| false);
    Ok(json!({
        "read": matches!(guard, Guard::Safe | Guard::Risky(_)),
        "fetch": guard == Guard::Safe,
        "warning": guard.warning(),
    })
    .to_string())
}

/// `owner/name` of a remote's address on GitHub, or an empty string for any other address.
pub fn slug(url: &str) -> Result<String, String> {
    Ok(crate::github::slug_of_url(url).unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lays_out_a_branch_off_the_trunk() {
        let out = layout_json(
            r#"{"default_branch":"main","default_tip":"c",
                "tips":[["c",["main"]],["f1",["feat"]]],
                "commits":[["f1",["b"]],["c",["b"]],["b",[]]]}"#,
        )
        .unwrap();
        let v: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(v["width"], 2);
        assert_eq!(v["branches"], json!(["feat", "main"]));
        // f1 in lane 1 on its branch, c and b on the trunk in lane 0.
        assert_eq!(v["nodes"], json!([1, 2, 0, 0, 0, 0, 1, 0, 0, 0, 1, 0]));
        assert_eq!(v["edges"], json!([0, 1, 1, 2, 0, 1, 1, 0, 0, 2, 0, 1]));
    }

    #[test]
    fn words_a_clones_state() {
        let out = status_json(
            r#"{"ahead":2,"behind":1,"dirty":true,"has_upstream":true,"unpushed":[],"stashes":0}"#,
        )
        .unwrap();
        assert_eq!(
            out,
            r#"{"label":"⬆2 ⬇1 diverged dirty","synced":false,"tone":"red"}"#
        );
    }

    #[test]
    fn sums_up_a_repos_health() {
        let out = health_json(
            r#"{"now":864000,"stops_at":863990,"times":[863990],
                "branches":[{"name":"a","merged":false,"time":5,"pr":null},
                            {"name":"b","merged":false,"time":1,"pr":null},
                            {"name":"c","merged":false,"time":3,"pr":"open"},
                            {"name":"d","merged":true,"time":2,"pr":null}]}"#,
        )
        .unwrap();
        let v: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(v["hanging"], json!(["b", "a"]));
        assert_eq!(v["in_review"], json!(["c"]));
        assert_eq!(v["merged"], json!(["d"]));
        assert_eq!(
            v["words"],
            "1 commit in 30 days, on 1 day (of the commits read so far)"
        );
    }

    #[test]
    fn guards_a_clone_from_its_config() {
        // Compared as values: on Windows another crate has serde_json keep the keys' own order.
        let guard = |entries: &str| -> Value {
            serde_json::from_str(&guard_json(entries).unwrap()).unwrap()
        };
        assert_eq!(
            guard(r#"[["core.fileMode","false"],["sometool.x",null]]"#),
            json!({"fetch":true,"read":true,"warning":null})
        );
        assert_eq!(
            guard(r#"[["http.proxy","http://x"]]"#),
            json!({"fetch":false,"read":true,"warning":"unsafe .git/config (http.proxy): not fetched"})
        );
        assert_eq!(
            guard(r#"[["filter.x.clean","sh"]]"#),
            json!({"fetch":false,"read":false,"warning":"unsafe .git/config (filter.x.clean): not checked"})
        );
    }

    #[test]
    fn says_what_is_wrong_with_bad_input() {
        assert!(layout_json("{}").is_err());
        assert!(layout_json("nope").is_err());
    }
}
