# Shared modules

- Code two or more apps share lives in the private `oleroma/modules` repo, one folder per module, each with a spec, shared test cases and a Kotlin and/or Rust implementation. An app gets a new module version only through the PR that modules opens in it for each release, named after the module and version; build, test and merge it like a feature.
- Never edit a module's copy inside an app (its folder's README says so). When a feature needs a module changed, tell Olex: the change is made in modules, released, and comes back through that PR.
- modules is a library repo: it has no `build` hook, so it makes no builds. `agent-build` ends `no-build`, and the full checks (`agent-check`) are its test before the merge: on the PC when it's online, else in the cloud session. Its own rules are below the end marker of its `AGENTS.md`.
