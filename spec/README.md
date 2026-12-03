# Shared spec

What the PC (`src/`) and the phone (`android/core`) must agree on, as cases both test against.
The PC's code is the reference: its tests write each case's `expect` when run with
`GITSTAT_BLESS=1`, and the phone's tests check they give the same. A case that fails on one
side is drift: fix that side, or change the case and bless it again when the PC is what changes.

| Folder | What | PC test | Phone test |
|---|---|---|---|
| `tree/` | Tree layout: lanes, edges, colours and branches of each commit | `graph::tests::lays_out_the_shared_spec_cases` | `SpecTreeTest` |
| `status/` | A repo's status text and whether it's in sync | `git::tests::labels_the_shared_spec_cases` | `SpecStatusTest` |

## Tree cases

Each `tree/*.json` holds `commits` in row order (newest first, children before parents),
`branches` (name to tip commit) and `default_branch`. Both sides lay it out as a repo checked
out on the default branch, its branches local refs: the default branch first, then the rest by
name. `expect` gives `width`, each node's `lane`, `class` (`trunk`, `merged` or `branch`),
`branch` and `merge`, and each edge's `child` and `parent` (row and lane), `via` lane and
`first` (first parent).

## Status cases

`status/labels.json` lists a repo's state (`ahead`, `behind`, `dirty`, `has_upstream`,
`error`, `fetch_failed`, `operation`, `detached`, `unpushed` branches, `stashes`) and the
`label` and `synced` it gives.

Run them: `cargo test --locked spec` on the PC side, `:core:test` on the phone side
(see `.claude/skills/cloud-check`).
