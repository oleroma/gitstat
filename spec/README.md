# Shared spec

What the PC (`src/`) and the phone (`android/core`) must agree on. Both get it from the same Rust
code, so each case is tested once, on the PC side. The tests write each case's `expect` when run
with `GITSTAT_BLESS=1`: do that when the code is meant to change.

| Folder | What | Test |
|---|---|---|
| `tree/` | Tree layout: lanes, edges, colours and branches of each commit | `graph::tests::lays_out_the_shared_spec_cases` |
| `status/` | A repo's status text and whether it's in sync | `git::tests::labels_the_shared_spec_cases` |

## Tree cases

Each `tree/*.json` holds `commits` in row order (newest first, children before parents),
`branches` (name to tip commit) and `default_branch`. It is laid out as a repo checked
out on the default branch, its branches local refs: the default branch first, then the rest by
name. `expect` gives `width`, each node's `lane`, `class` (`trunk`, `merged` or `branch`),
`branch` and `merge`, and each edge's `child` and `parent` (row and lane), `via` lane and
`first` (first parent).

## Status cases

`status/labels.json` lists a repo's state (`ahead`, `behind`, `dirty`, `has_upstream`,
`error`, `fetch_failed`, `operation`, `detached`, `unpushed` branches, `stashes`) and the
`label` and `synced` it gives.

Run them: `cargo test --locked spec` (see `.claude/skills/cloud-check`).
