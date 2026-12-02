---
name: cloud-check
description: Compile-check and test gitstat in a cloud session, where the exe and the Android app can't be built. Use before handing over a cloud-made change, or when the PC is offline.
---

# Checking gitstat in a cloud session

A cloud session can't build `gitstat.exe` or the Android app. It can still catch most mistakes on Linux. Run from the repo root; everything goes in `build/`.

1. Lint the code that compiles on Linux. Windows-only code shows up as dead code there, so allow that one lint (the PC and CI run the full lints):
   ```
   CARGO_TARGET_DIR=build/target cargo clippy --locked --all-targets -- -D warnings -A dead_code
   ```
2. Run the tests (status detection, watching, layout, config, folder icons; about 270, all run on Linux):
   ```
   CARGO_TARGET_DIR=build/target cargo test --locked
   ```
3. When `android/` changed, test `:core` (from `android/`; Google's Maven is blocked, so `:app` is left out):
   ```
   GITSTAT_CORE_ONLY=1 gradle --project-cache-dir ../build/android/.gradle -Pkotlin.project.persistent.dir="$PWD/../build/android/kotlin" :core:test
   ```

What doesn't work: cross-checking the Windows target (`--target x86_64-pc-windows-gnu`) fails in `gpui`, whose build script compiles its DirectX shaders only on a Windows host. So `#[cfg(windows)]` code, the release build, anything on screen (animations, rims, shadows) and the Android app need a PC build: say so plainly when handing over.
