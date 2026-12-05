# Style pass

One pass over this repo for three rules in `.agents/docs/style.md`: "Enums over strings and flags", "Change the data, not add a flag" and "Split only where it makes sense".

- One feature branch, one PR, for the whole pass. Start from the latest main; if a cleanup branch is still open, stop and tell Olex.
- First list the cases worth fixing, worst first, and show Olex before changing code:
  - values that are one of a few strings, or several true/false flags: make them enums;
  - functions that pass the same values to each other: group the values in a struct, or join pieces that were split only to meet a limit.
- Check every function split from the cleanup pass (the "Split ..." commits since 2026-12-03). Long parameter lists found there so far:
  - GyroPhone: `OverlayForm.ShouldDraw` (8) passes 7 of them straight to `Changed`.
  - gitstat: `timeline/strip.rs` `strip` (8), `strip_maxed` and `strip_label` (7 each, called once).
  - oryx-win: `panel_element`, `deck_fades`, `side_buttons`, `stream_answer` (6 each, called once).
- Behaviour stays the same. Saved settings and files still load: an enum keeps reading and writing the same stored text.
- Leave engine copies of shared module code alone. Don't change code only to move a complexity number.
- When the PR merges, delete this file in it.
