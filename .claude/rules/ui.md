---
paths:
  - "src/**"
---

# GPUI and window traps

- In GPUI 0.2.2 an `.absolute()` child with no inset stays at its flow position, below its sibling, not over it. Give overlay and measuring canvases `.inset_0()` or explicit insets.
- Code running inside a window's own handler can't read that window (GPUI leases it): read its scroll through stored `ScrollHandle`s.
- GPUI window bounds on Windows are workspace coordinates, offset from screen pixels by the primary work area's corner (Olex's taskbar is on the left): `view::window_place` subtracts it.
- GPUI keeps the last mouse position when the mouse leaves a window (stale hover), and `window.dispatch_event` can't be called from app code: `win::tell_mouse` posts a mouse move instead.
- GPUI floors glyph origins and lays out on whole logical pixels: place parts that must line up across views on whole device pixels.
- When a hover or hit test fails, trace the screen rects first (a temp log the PC session can read) rather than guessing. For flip glitches, record frames (Settings > Diagnostics) and run `tools/flip-check.py` on them.
