//! The mouse on the badge and its view: clicks, drags, reorders, resizes and the undo plate.

use super::*;

/// Whether the view is at rest on the screen: nothing of it grows,
/// changes windows or is hidden.
pub(super) fn steady(slot: &OverlaySlot) -> bool {
    slot.next.is_none() && slot.anim.is_none() && slot.visible
}

/// The left button went down on `spot`.
pub(super) fn down(spot: Spot, cx: &mut App) {
    let slot = cx.default_global::<OverlaySlot>();
    match spot {
        Spot::Edge => start_resize(cx),
        Spot::Icon(row) => {
            slot.icon_press = slot
                .names
                .get(row)
                .map(|(path, _)| (path.clone(), win::cursor_pos()));
        }
        Spot::Undo => slot.armed = Some(spot),
        // The sheet, and an empty spot of it: the view's or the badge's
        // to drag, and a click on the sheet opens the panel.
        Spot::Sheet | Spot::Tail => {
            slot.press_opens = true;
            press(cx);
        }
        Spot::Strip(_) => {
            slot.press_opens = false;
            press(cx);
        }
        Spot::Off => {}
    }
}

/// The mouse moved, the left button `pressed` or not: whatever it has
/// hold of follows. A move without the button means the release went
/// elsewhere (capture lost): what it had ends there.
pub(super) fn moved(pressed: bool, cx: &mut App) {
    let slot = cx.default_global::<OverlaySlot>();
    if !pressed {
        slot.armed = None;
        slot.icon_press = None;
    }
    if let Some((path, from)) = slot.icon_press.clone() {
        // A press on an icon that goes far enough takes its row.
        let at = win::cursor_pos();
        let far = (at.0 - from.0).abs().max((at.1 - from.1).abs()) >= layout::DRAG_THRESHOLD;
        if far {
            slot.icon_press = None;
            start_reorder(path, from.1, cx);
        }
        return;
    }
    if slot.resize.is_some() {
        if pressed {
            resize_to(cx);
        } else {
            end_resize(cx);
        }
    } else if slot.reorder.is_some() {
        if pressed {
            reorder_to(cx);
        } else {
            end_reorder(cx);
        }
    } else if slot.drag.is_some() {
        drag_to(pressed, cx);
    }
}

/// The left button came up on `spot`.
pub(super) fn up(spot: Spot, click_count: Option<usize>, cx: &mut App) {
    let slot = cx.default_global::<OverlaySlot>();
    if slot.resize.is_some() {
        end_resize(cx);
    } else if slot.reorder.is_some() {
        end_reorder(cx);
    } else if let Some((path, _)) = slot.icon_press.take() {
        // A click: the repo on GitHub.
        if let Spot::Icon(row) = spot
            && slot.names.get(row).is_some_and(|(p, _)| *p == path)
        {
            open_row(row, true, cx);
        }
    } else if let Some(armed) = slot.armed.take() {
        // A click is a press and a release on the same button.
        if armed == spot && armed == Spot::Undo {
            undo(cx);
        }
    } else {
        release(click_count, cx);
    }
}

/// Opens a row's repo: on GitHub, or its folder. A repo only on GitHub
/// has no folder.
pub(super) fn open_row(row: usize, web: bool, cx: &mut App) {
    let Some((path, _)) = cx.default_global::<OverlaySlot>().names.get(row).cloned() else {
        return;
    };
    let remote_only = cx.try_global::<Ui>().is_some_and(|ui| {
        let s = ui.state.read(cx);
        s.remote_statuses.iter().any(|r| r.path == path)
    });
    if web || remote_only {
        crate::repo_menu::open_github(&path, cx);
    } else {
        cx.open_with_system(&path);
    }
}

/// A middle click on a row's icon: asks, then takes the repo out of the
/// view.
pub(super) fn ask_take_out(row: usize, cx: &mut App) {
    let Some((_, name)) = cx.default_global::<OverlaySlot>().names.get(row).cloned() else {
        return;
    };
    let asked = win::confirm_box(format!(
        "Take {name} out of the floating view?\n\nUndo brings it back, and so does pinning it \
         from its menu in the panel."
    ));
    cx.spawn(async move |cx| {
        let yes = cx
            .background_executor()
            .spawn(async move { asked.join().unwrap_or(false) })
            .await;
        if yes {
            cx.update(|cx| take_out(&name, cx)).ok();
        }
    })
    .detach();
}

/// Takes the repo listed as `name` out of the view.
pub(super) fn take_out(name: &str, cx: &mut App) {
    let Some(mut lists) = lists_now(cx) else {
        return;
    };
    let before = lists.clone();
    let same = |n: &String| crate::config::same_name(n, name);
    lists.pinned.retain(|n| !same(n));
    lists.order.retain(|n| !same(n));
    if !lists.hidden.iter().any(same) {
        lists.hidden.push(name.to_string());
    }
    // Out until something new happens in it.
    lists.taken_out.retain(|n, _| !same(n));
    lists.taken_out.insert(name.to_string(), unix_now());
    changed(before, lists, cx);
}

/// The self-test's way to take the first row out, as a middle click and
/// a yes would; whether there was one.
/// The window that shows the badge or the view now.
pub fn hwnd(cx: &App) -> Option<isize> {
    Some(cx.try_global::<OverlaySlot>()?.cur.as_ref()?.hwnd)
}

/// Where that window's inside starts on the screen, physical px.
pub fn origin(cx: &App) -> Option<(i32, i32)> {
    let area = cx.try_global::<OverlaySlot>()?.cur.as_ref()?.area?;
    Some((area.left, area.top))
}

/// The first row's tree on the screen, and its repo: for the self-test.
pub fn first_strip(cx: &App) -> Option<(Rect, PathBuf)> {
    let slot = cx.try_global::<OverlaySlot>()?;
    let r = slot.first_strip?;
    let area = slot.cur.as_ref()?.area?;
    let path = slot.names.first()?.0.clone();
    Some((
        Rect::new(
            area.left + r.left,
            area.top + r.top,
            area.left + r.right,
            area.top + r.bottom,
        ),
        path,
    ))
}

pub fn take_out_first(cx: &mut App) -> bool {
    let name = cx
        .default_global::<OverlaySlot>()
        .names
        .first()
        .map(|(_, name)| name.clone());
    if let Some(name) = &name {
        take_out(name, cx);
    }
    name.is_some()
}

/// Goes back one change, as the undo button does.
pub fn undo(cx: &mut App) {
    let Some(change) = cx.default_global::<OverlaySlot>().undo.pop() else {
        return;
    };
    let Some(lists) = lists_now(cx).map(|now| now.undone(&change.before, &change.after)) else {
        return;
    };
    let slot = cx.default_global::<OverlaySlot>();
    let now = Instant::now();
    if let Some(plate) = slot.plate.as_mut() {
        // Gone with the last change; kept while there are more.
        plate.until = if slot.undo.is_empty() {
            now.max(
                plate
                    .shown
                    .map_or(now, |t| t + Duration::from_secs_f32(PLATE_FADE)),
            )
        } else {
            now + PLATE_STAYS
        };
    }
    apply_lists(lists, cx);
    wake_plate(cx);
}

/// Whether the undo plate shows, or is on its way.
pub fn plate_showing(cx: &App) -> bool {
    cx.try_global::<OverlaySlot>()
        .is_some_and(|slot| slot.plate.is_some())
}

/// The view's lists changed here from `before` to `after`: kept as a
/// step to undo, and the undo plate shows for a while.
pub(super) fn changed(before: FloatLists, after: FloatLists, cx: &mut App) {
    remember(
        Change {
            before,
            after: after.clone(),
        },
        cx,
    );
    let slot = cx.default_global::<OverlaySlot>();
    let until = Instant::now() + PLATE_STAYS;
    match slot.plate.as_mut() {
        // Still going: it comes back from however far it went.
        Some(plate) => plate.until = until,
        None => slot.plate = Some(Plate { shown: None, until }),
    }
    apply_lists(after, cx);
    wake_plate(cx);
}

/// Wakes the view when the undo plate is to go, to fade it.
pub(super) fn wake_plate(cx: &mut App) {
    let Some(plate) = cx.default_global::<OverlaySlot>().plate else {
        return;
    };
    let wait = plate.until.saturating_duration_since(Instant::now());
    cx.spawn(async move |cx| {
        cx.background_executor().timer(wait).await;
        cx.update(redraw).ok();
    })
    .detach();
}

/// The lists the view shows now: the ones changed here that the config
/// doesn't hold yet, else the config's.
pub(super) fn lists_now(cx: &mut App) -> Option<FloatLists> {
    if let Some(lists) = cx.default_global::<OverlaySlot>().lists.clone() {
        return Some(lists);
    }
    let ui = cx.try_global::<Ui>()?;
    Some(FloatLists::of(&ui.state.read(cx).config))
}

/// Keeps `change` as a step to undo.
pub(super) fn remember(change: Change, cx: &mut App) {
    let undo = &mut cx.default_global::<OverlaySlot>().undo;
    undo.push(change);
    if undo.len() > UNDO_STEPS {
        undo.remove(0);
    }
}

/// The view lists `lists` from now on: at once here, and in the config
/// as soon as app.rs has saved them.
pub(super) fn apply_lists(lists: FloatLists, cx: &mut App) {
    cx.default_global::<OverlaySlot>().lists = Some(lists.clone());
    if let Some(ui) = cx.try_global::<Ui>() {
        ui.input.unbounded_send(Input::FloatLists(lists)).ok();
    }
    // Windows are opened and placed outside the mouse event this came in.
    cx.defer(sync);
    redraw(cx);
}

/// The row of `path` is taken hold of by its icon, the press at `start`
/// (screen y).
pub(super) fn start_reorder(path: PathBuf, start: i32, cx: &mut App) {
    let slot = cx.default_global::<OverlaySlot>();
    if !steady(slot) {
        return;
    }
    let Some(row) = slot.names.iter().position(|(p, _)| *p == path) else {
        return;
    };
    slot.reorder = Some(Reorder {
        path,
        from: row,
        to: row,
        start,
        dy: 0,
    });
    sync_tooltip(Vec::new(), cx);
    reorder_to(cx);
    redraw(cx);
}

/// The row taken hold of follows the mouse, up and down among the rows.
pub(super) fn reorder_to(cx: &mut App) {
    let slot = cx.default_global::<OverlaySlot>();
    let (rows, strip) = (slot.names.len() as i32, slot.strip.max(1));
    let Some(r) = slot.reorder.as_mut() else {
        return;
    };
    let from = r.from as i32;
    let dy = (win::cursor_pos().1 - r.start).clamp(-from * strip, (rows - 1 - from) * strip);
    let to = ((from * strip + dy) as f32 / strip as f32).round() as i32;
    let to = to.clamp(0, (rows - 1).max(0)) as usize;
    if (dy, to) != (r.dy, r.to) {
        r.dy = dy;
        r.to = to;
        redraw(cx);
    }
}

/// The row is let go: it stays where it was brought, and every row
/// glides the rest of its way from where it is drawn now.
pub(super) fn end_reorder(cx: &mut App) {
    let slot = cx.default_global::<OverlaySlot>();
    let Some(r) = slot.reorder.take() else {
        return;
    };
    let strip = slot.strip.max(1) as f32;
    let old: Vec<(PathBuf, String)> = slot.names.clone();
    if r.from >= old.len() || r.to >= old.len() {
        redraw(cx);
        return;
    }
    // The dragged row glides on from where the mouse left it.
    let mut offsets: Vec<(PathBuf, f32)> = slot.offsets.clone();
    match offsets.iter_mut().find(|(p, _)| *p == r.path) {
        Some(o) => o.1 = r.dy as f32,
        None => offsets.push((r.path.clone(), r.dy as f32)),
    }
    if r.to == r.from {
        slot.offsets = offsets;
        redraw(cx);
        return;
    }
    let mut new = old.clone();
    let row = new.remove(r.from);
    new.insert(r.to, row);
    // Each row is drawn where it was, however its place changed.
    let drawn = |path: &Path| offsets.iter().find(|(p, _)| p == path).map_or(0.0, |o| o.1);
    slot.offsets = old
        .iter()
        .enumerate()
        .filter_map(|(i, (path, _))| {
            let j = new.iter().position(|(p, _)| p == path)?;
            let d = (i as f32 - j as f32) * strip + drawn(path);
            (d != 0.0).then(|| (path.clone(), d))
        })
        .collect();
    slot.offsets_at = None;
    slot.names = new.clone();
    let Some(mut lists) = lists_now(cx) else {
        return;
    };
    let before = lists.clone();
    lists.order = new.into_iter().map(|(_, name)| name).collect();
    changed(before, lists, cx);
}

/// The view's free side edge is taken hold of, to make it wider or
/// narrower. Its window grows to hold the widest it can get, and the
/// one the press landed in is kept while the drag lasts.
pub(super) fn start_resize(cx: &mut App) {
    let slot = cx.default_global::<OverlaySlot>();
    if !steady(slot) || slot.growth().0 < 1.0 {
        return;
    }
    let Some(width) = slot.cur.as_ref().map(|cur| cur.frame.width()) else {
        return;
    };
    slot.resize = Some((win::cursor_pos().0, width));
    slot.width = Some((width, true));
    hold(cx);
    sync_tooltip(Vec::new(), cx);
    cx.defer(sync);
}

/// The view is as wide as the mouse has dragged its edge.
pub(super) fn resize_to(cx: &mut App) {
    let scale = view::sane_scale(win::primary_monitor().scale);
    let free_left = cx
        .default_global::<OverlaySlot>()
        .held
        .is_some_and(|(_, c)| matches!(c, Corner::TopRight | Corner::BottomRight));
    let slot = cx.default_global::<OverlaySlot>();
    let Some((start, from)) = slot.resize else {
        return;
    };
    let dx = win::cursor_pos().0 - start;
    let width = (if free_left { from - dx } else { from + dx }).clamp(
        place::px(crate::config::FLOAT_MIN_WIDTH, scale),
        place::px(crate::config::FLOAT_MAX_WIDTH, scale),
    );
    if slot.width != Some((width, true)) {
        slot.width = Some((width, true));
        cx.defer(sync);
    }
}

/// The edge is let go: the view keeps its width, and its window is cut
/// back to it.
pub(super) fn end_resize(cx: &mut App) {
    let scale = view::sane_scale(win::primary_monitor().scale);
    let slot = cx.default_global::<OverlaySlot>();
    if slot.resize.take().is_none() {
        return;
    }
    let width = slot.width.map(|(width, _)| width);
    slot.width = width.map(|width| (width, false));
    let captor = slot.captor.take();
    if let (Some(width), Some(ui)) = (width, cx.try_global::<Ui>()) {
        ui.input
            .unbounded_send(Input::FloatWidth(width as f32 / scale))
            .ok();
    }
    if let Some(captor) = captor {
        // Not from inside its own mouse event.
        cx.defer(move |cx| view::remove(captor.handle.into(), cx));
    }
    cx.defer(drop_saved);
}

/// Left button down on the badge, or on the view's sheet: maybe a click,
/// maybe a drag.
pub(super) fn press(cx: &mut App) {
    let slot = cx.default_global::<OverlaySlot>();
    // Not while it changes windows or shape.
    if !steady(slot) {
        return;
    }
    if let Some(rect) = slot.shape() {
        slot.drag = Some(Drag::new(win::cursor_pos(), rect));
        slot.shake = Shake::default();
    }
}

/// Turns of a shake: a drag that turns back sharply, again and again.
#[derive(Default)]
pub(super) struct Shake {
    pub(super) last: Option<(i32, i32)>,
    /// Per axis: the way it goes (-1, 0, 1) and how far it has gone so.
    pub(super) runs: [(i32, i32); 2],
    /// When it last turned back after a long enough run.
    pub(super) turns: Vec<Instant>,
}

/// Px a shake runs one way, at the least, before it turns back.
pub(super) const SHAKE_RUN: i32 = 30;

/// Turns back within `SHAKE_WITHIN` that make a shake.
pub(super) const SHAKE_TURNS: usize = 4;

pub(super) const SHAKE_WITHIN: Duration = Duration::from_millis(900);

impl Shake {
    /// The cursor is at `at`: true once that makes a shake.
    pub(super) fn moved(&mut self, at: (i32, i32), now: Instant) -> bool {
        let Some(last) = self.last.replace(at) else {
            return false;
        };
        for (axis, d) in [at.0 - last.0, at.1 - last.1].into_iter().enumerate() {
            if d == 0 {
                continue;
            }
            let (way, run) = &mut self.runs[axis];
            if d.signum() == *way {
                *run += d.abs();
            } else {
                if *run >= SHAKE_RUN {
                    self.turns.push(now);
                }
                *way = d.signum();
                *run = d.abs();
            }
        }
        self.turns
            .retain(|t| now.duration_since(*t) <= SHAKE_WITHIN);
        if self.turns.len() >= SHAKE_TURNS {
            self.turns.clear();
            return true;
        }
        false
    }
}

/// The view's rows back in its own order: the order put in by hand goes.
pub(super) fn reset_order(cx: &mut App) {
    let Some(mut lists) = lists_now(cx) else {
        return;
    };
    if lists.order.is_empty() {
        return;
    }
    let before = lists.clone();
    lists.order.clear();
    changed(before, lists, cx);
}

/// The cursor moved while a press is on: once it is a drag, the badge
/// follows, kept on the primary work area. A move without the button means
/// the release went elsewhere (capture lost): end the press there.
pub(super) fn drag_to(pressed: bool, cx: &mut App) {
    if !pressed {
        release(None, cx);
        return;
    }
    let work = win::primary_monitor().work;
    let at = win::cursor_pos();
    let slot = cx.default_global::<OverlaySlot>();
    let Some(drag) = slot.drag.as_mut() else {
        return;
    };
    let Some(rect) = drag.track(at, work) else {
        return;
    };
    // Shaken hard, the view's rows go back to its own order.
    let dragging = drag.is_drag();
    let shaken = dragging && slot.growth().0 >= 1.0 && slot.shake.moved(at, Instant::now());
    hold(cx);
    move_to(rect, cx);
    if shaken {
        reset_order(cx);
    }
}

/// A drag has it: from here on it is kept where the drag puts it, by the
/// corner the config has, until the config holds the new place.
pub(super) fn hold(cx: &mut App) {
    if cx.default_global::<OverlaySlot>().held.is_some() {
        return;
    }
    let corner = cx
        .try_global::<Ui>()
        .map(|ui| ui.state.read(cx).config.overlay.corner)
        .unwrap_or_default();
    let slot = cx.default_global::<OverlaySlot>();
    slot.held = slot.placed.map(|badge| (badge, corner));
}

/// Moves what shows (the badge, or the view) to `rect`, and its window
/// with it. Moves are coalesced: one task at a time, which takes the
/// latest target when it runs.
pub(super) fn move_to(rect: Rect, cx: &mut App) {
    let slot = cx.default_global::<OverlaySlot>();
    let Some(shape) = slot.shape() else { return };
    let (dx, dy) = (rect.left - shape.left, rect.top - shape.top);
    if (dx, dy) == (0, 0) {
        return;
    }
    let shift = |r: Rect| Rect::new(r.left + dx, r.top + dy, r.right + dx, r.bottom + dy);
    slot.placed = slot.placed.map(shift);
    slot.held = slot.held.map(|(badge, corner)| (shift(badge), corner));
    let Some(cur) = slot.cur.as_mut() else { return };
    cur.frame = shift(cur.frame);
    cur.plate = cur.plate.map(shift);
    cur.area = cur.area.map(shift);
    let (Some(area), h) = (cur.area, cur.hwnd) else {
        return;
    };
    if slot.move_to.replace(Some((area.left, area.top))).is_none() {
        let target = slot.move_to.clone();
        cx.spawn(async move |_| {
            if let Some((left, top)) = target.take() {
                unsafe { win::move_overlay(h, left, top) };
            }
        })
        .detach();
    }
}

/// The square `d` px wide in `sheet`'s corner nearest `corner` of the
/// screen: the badge the view there shrinks back to.
pub(super) fn corner_of(sheet: Rect, corner: Corner, d: i32) -> Rect {
    let (left, top) = match corner {
        Corner::TopLeft => (sheet.left, sheet.top),
        Corner::TopRight => (sheet.right - d, sheet.top),
        Corner::BottomLeft => (sheet.left, sheet.bottom - d),
        Corner::BottomRight => (sheet.right - d, sheet.bottom - d),
    };
    Rect::new(left, top, left + d, top + d)
}

/// The press ended: a click opens the panel, a drag saves where the badge
/// was dropped. `click_count` is `None` when the release wasn't seen.
pub(super) fn release(click_count: Option<usize>, cx: &mut App) {
    let slot = cx.default_global::<OverlaySlot>();
    let Some(mut drag) = slot.drag.take() else {
        return;
    };
    let work = win::primary_monitor().work;
    if let Some(rect) = drag.track(win::cursor_pos(), work) {
        hold(cx);
        move_to(rect, cx);
    }
    let slot = cx.default_global::<OverlaySlot>();
    let input = if drag.is_drag() {
        // The view dropped: it is kept by the corner of the screen it
        // lies nearest now, and the badge is the view's own corner there,
        // so the view stays where it was dropped.
        if let Some(sheet) = slot.shape().filter(|_| slot.growth().0 >= 1.0)
            && let Some(badge) = slot.placed
        {
            let corner = layout::nearest_corner(sheet, work);
            let badge = corner_of(sheet, corner, badge.width());
            slot.placed = Some(badge);
            slot.held = Some((badge, corner));
        }
        slot.held.map(|(badge, _)| Input::OverlayMoved(badge))
    } else {
        // A double-click's second click would close the panel the first
        // one just opened. app.rs resolves overlay_click() and anchors the
        // panel.
        click_count
            .filter(|&n| n <= 1 && slot.press_opens)
            .map(|_| Input::Overlay)
    };
    if let (Some(input), Some(ui)) = (input, cx.try_global::<Ui>()) {
        ui.input.unbounded_send(input).ok();
    }
}

/// Where a dropped badge is kept: its corner and offsets in logical px.
/// app.rs saves them, then calls [`drop_saved`].
pub fn drop_position(rect: Rect) -> (Corner, f32, f32) {
    let mon = win::primary_monitor();
    layout::drop_position(rect, mon.work, view::sane_scale(mon.scale))
}

/// The config now holds the dropped position, so the badge goes back to
/// being placed from it (at the same spot).
pub fn drop_saved(cx: &mut App) {
    cx.default_global::<OverlaySlot>().held = None;
    sync(cx);
}
