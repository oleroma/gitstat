---
paths:
  - "android/**"
---

# The phone app

- `android/core` is plain Kotlin (GitHub reader, trees, model) and builds anywhere; `android/app` is the Android app and widget, which builds only on the PC or in CI.
- `Tree.kt` is a port of `src/graph.rs` lanes: a change to one usually belongs in the other.
- `android/app/gitstat-phone.keystore` is committed on purpose, so PC and CI builds update each other on the phone.
- In a cloud session Google's Maven is blocked: only `:core` builds there, with `GITSTAT_CORE_ONLY=1` (see the `cloud-check` skill).
