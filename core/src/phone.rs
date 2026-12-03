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
            ctx.refs.insert(id, Ref::Local(name.as_str().ok_or("bad tip")?.to_string()));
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
    Ok(json!({ "width": l.width.max(1), "branches": l.branches, "nodes": nodes, "edges": edges }).to_string())
}

/// A clone's state in words, as the PC writes it: input `{"ahead", "behind", "dirty",
/// "has_upstream", "error", "operation", "detached", "unpushed": [names], "stashes"}`, output
/// `{"label", "synced", "tone"}` (`green`, `amber` or `red`).
pub fn status_json(input: &str) -> Result<String, String> {
    let v: Value = serde_json::from_str(input).map_err(|e| e.to_string())?;
    let n = |k: &str| v[k].as_u64().unwrap_or(0) as u32;
    let unpushed: Vec<&str> = v["unpushed"].as_array().map_or(Vec::new(), |a| a.iter().filter_map(Value::as_str).collect());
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
    Ok(json!({ "label": state.label(), "synced": state.is_synced(), "tone": state.tone().name() }).to_string())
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
        let out = status_json(r#"{"ahead":2,"behind":1,"dirty":true,"has_upstream":true,"unpushed":[],"stashes":0}"#).unwrap();
        assert_eq!(out, r#"{"label":"⬆2 ⬇1 diverged dirty","synced":false,"tone":"red"}"#);
    }

    #[test]
    fn says_what_is_wrong_with_bad_input() {
        assert!(layout_json("{}").is_err());
        assert!(layout_json("nope").is_err());
    }
}
