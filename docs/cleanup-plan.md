# Code cleanup plan

Bring gitstat up to the shared code rules: AGENTS.md step 2 (read `.agents/docs/style.md` before
writing code, every bug fix adds a test, scratch files go in `build/`) and complexity limits in the
full checks. One feature branch per step. Refactors only: behaviour doesn't change, and the tests
pass before and after. Show Olex each step's plan before starting it, and tick steps off here as they merge.

## Where it stands (audit of main, 2026-12-04)
- Stray files: `tools/__pycache__/flip-check.cpython-313.pyc` is committed (Python's compiled
  cache of `tools/flip-check.py`). `.gitignore` doesn't cover `__pycache__/`.
- Complexity (Rust): 1,797 functions; 52 over 100 lines, 19 with CCN over 25, 50 with more than 6
  parameters. Worst: `strip` (`timeline.rs`, 584 lines, CCN 79), `run` (`selftest.rs`, 483 lines,
  CCN 78), `column` (`column.rs`, 463 lines, CCN 57), `float` (`selftest.rs`, CCN 55), `sync`
  (`overlay.rs`, CCN 45), `on_action` (`app.rs`, 170 lines, CCN 44).
- Complexity (Kotlin, phone app): 419 functions, 2 with CCN over 25, 3 over 100 lines.
- Huge files: `timeline.rs` 3,585 lines, `chrono.rs` 3,202, `overlay.rs` 2,727, `folder_icons.rs`
  2,178, `column.rs` 2,156, `git.rs` 2,125.
- Style: about 525 lines with bare numbers, 65 ifs nested 6+ levels, 14 `== true/false`.
- Tests: 2,165 lines of tests for 60k lines of code. Only 2 of 16 fix commits since October added a test.
- Cloud run (Linux, 2026-12-04): `cargo test --locked` passes, 298 tests. On Linux most of the app
  (the Windows-only parts) isn't compiled, so `cargo clippy -D warnings` fails there on dead code
  that Windows uses. That's expected; the real clippy run is the PC's full-check.
- PC baseline (Windows, main at 5992d0b, 2026-12-04): quick-test and full-check both pass.
  - `cargo test --locked`: 276 app tests, 1 self-test (skipped without `GITSTAT_SELF_TEST`), 45
    core tests; none fail. Phone `:core:test` passes (Gradle reused its last run).
  - `cargo clippy --all-targets -D warnings`: clean.
  - Phone `:app:lintRelease`: 0 errors, 26 warnings (UseKtx 8, GradleDependency 7, UnusedAttribute 2,
    ObsoleteSdkInt 2, TrustAllX509TrustManager 2 inside the JGit jar, one each of ModifierParameter
    `Cards.kt:63`, ScopedStorage, OldTargetApi, DataExtractionRules, ChromeOsAbiSupport).
  - Not failing, noted: `proc-macro-error2` 2.0.1 has a Rust future-incompatibility warning; Gradle
    warns the Kotlin plugin loads in both `:app` and `:core`.

## Limits (step 3)
`clippy.toml`: functions up to 200 lines and cognitive complexity 30; clippy's own measure, so its
numbers differ from the audit's CCN. Measured on the PC at 91b40a7: 43 functions over 100 lines, 4 over
complexity 25.
- Allowed by name (`#[allow]`, "split in cleanup step 4"), over 200 lines: `timeline.rs strip` 505,
  `selftest.rs run` 458 (and complexity 50), `column.rs column` 399, `settings.rs badges` 295,
  `panel_scene.rs render_panel` 277, `table_ruler.rs paint_ruler` 271, `chrono.rs deck_card` 268,
  `settings.rs category_card` 265, `overlay.rs lay` 256, `scene/panel.rs layout` 227,
  `window_scene.rs picture` 219, `overlay.rs sync` 210, `timeline.rs chrono_ruler` 205.
  Over complexity 30: the test `folder_icons.rs apply_then_revert` 39.
- Closest under the limits: `selftest.rs float` 199 lines, `probe.rs run` 198, `chrono.rs chrono_cards`
  191, `window_scene.rs window_scene` 188, `timeline.rs card_lines` 178, `ruler_bar` 175,
  `maxed.rs maxed_view` 173; complexity `timeline.rs paint_strip` 28, `table_ruler.rs paint_ruler`'s
  content-mask closure 27.

## Plan
1. ✅ **Stray files.** `git rm --cached tools/__pycache__/flip-check.cpython-313.pyc`, add
   `__pycache__/` to `.gitignore`. Check `git ls-files` for any other build output or scratch files.
2. ✅ **Baseline.** Run quick-test and full-check on the PC on main (exe and apk parts) and note the
   result, so later steps can show nothing broke.
3. ✅ **Complexity limits in full-check** (a hook change: Olex tests it himself). full-check already
   runs `cargo clippy --all-targets -D warnings`: turn on `cognitive_complexity` and
   `too_many_lines` as warnings in Cargo.toml `[lints.clippy]`, with loose limits in `clippy.toml`
   so today's code passes, and list the functions closest to them. Allow today's worst offenders by
   name (`#[allow]` with a one-line reason) rather than raising the limits for everyone.
   Kotlin: none for now (detekt would be a new tool; ask Olex first).
4. ✅ **Split the worst functions,** one area per branch, worst first: `timeline.rs strip`, then
   `selftest.rs` (`run`, `float`), `column.rs column`, `overlay.rs sync`, `app.rs on_action`.
   Add tests first where a function has none. After each, remove its `#[allow]` and lower the limits.
5. ✅ **Split the huge files** by responsibility while doing step 4 (no file over ~1,500 lines).
6. ✅ **Style pass** per area, alongside step 4: named constants for bare numbers, `match` for nested
   ifs, early returns. Don't churn code you aren't otherwise touching.

## Done (steps 4–6, one branch: `split-big-functions`)
Olex asked for the rest in one branch rather than one per step.
- Step 4: every function that carried an `#[allow]` is split into named helpers (paint and pointer
  structs for canvases, one helper per settings card or self-test round), and no `#[allow]` for
  `too_many_lines` or `cognitive_complexity` is left. The limits stay at 200 lines and complexity
  30: the longest functions now sit just under 200 (`selftest.rs float`, `probe.rs run`,
  `chrono.rs chrono_cards`), so lowering the line limit would mean splitting those too.
- Step 5: no Rust file is over 1,500 lines. Test modules over a few hundred lines moved to their own
  `tests.rs` (`config`, `git`, `watch`, `monitor`, `repo_icon`, `folder_icons`); the big UI files
  became modules: `timeline/{card,paint,ruler}.rs`, `timeline/chrono/{view,stacks,cards}.rs`,
  `timeline/column/{geometry,glance,paint}.rs`, `overlay/{scene,mouse,placing}.rs`,
  `settings/{controls,categories}.rs`, `view/prs.rs`. Code moved as it was.
- Step 6: no churn. The code that was split was tidied where it was rewritten (early returns, fewer
  nested closures); moved code was left as it was. The style rules apply to code as it's next changed.

- Phone app (Olex asked for it on the same branch): detekt 1.23.8 runs in the phone's full check
  (`phone-gradle detekt :app:lintRelease`) with the same limits as clippy, 200 lines and cognitive
  complexity 30 (`android/detekt.yml`, those two rules only). Every Kotlin function over them is
  split: draw code into pen classes over `DrawScope` (`StripPen`, `TreePen`, `RulerPen`), gestures
  into `ChronoTouch`, big composables into one per part. The app's own lint warnings are fixed
  (UseKtx, ModifierParameter, UnusedAttribute, DataExtractionRules: nothing goes to a backup
  or a new phone, as `allowBackup="false"` already said for older Androids); left as they are: GradleDependency
  (library upgrades, not cleanup), OldTargetApi (a target SDK upgrade), TrustAllX509TrustManager
  (inside the JGit jar), ScopedStorage (cloning needs all-files access) and ChromeOsAbiSupport (the
  Rust core is built for arm64 only). One ObsoleteSdkInt stays too: without its `-v26`, the launcher icon
  folder (`mipmap-anydpi-v26`) broke the PC's resource linking.

Keep this apart from the git.exe spawning fix (the PC memory leak): that's a bug fix with its own
test, not a refactor.
