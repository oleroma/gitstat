//! Keeping the badge's window where and as big as it has to be, and its tooltip.

use super::*;

/// What the view's size comes from.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Held {
    /// Its width, device px.
    pub(super) width: i32,
    pub(super) radius: f32,
    pub(super) rows: usize,
    pub(super) health: bool,
    /// The lines after its rows.
    pub(super) tail: usize,
}

/// The view's sheet on the screen, grown from the badge at `badge` kept
/// by `corner`: as wide as asked and as tall as its rows, as far as the
/// work area has room that way.
pub(super) fn grown_frame(badge: Rect, corner: Corner, work: Rect, scale: f32, view: Held) -> Rect {
    let (left, top) = match corner {
        Corner::TopLeft => (true, true),
        Corner::TopRight => (false, true),
        Corner::BottomLeft => (true, false),
        Corner::BottomRight => (false, false),
    };
    let room_w = if left {
        work.right - badge.left
    } else {
        badge.right - work.left
    };
    let room_h = if top {
        work.bottom - badge.top
    } else {
        badge.bottom - work.top
    };
    let l = place::layout(&place::Spec {
        scale,
        badge: badge.width(),
        width: view.width.min(room_w),
        max_height: room_h,
        radius: view.radius,
        rows: view.rows,
        health: view.health,
        buttons: 0,
        tail: view.tail,
        scroll: 0,
    });
    place::frame(badge, l.size, corner)
}

/// Idempotent: opens, closes, places, shows or hides the badge to match
/// the config and the state, grown or not. A window that is no longer
/// where or as big as it has to be is replaced by one that is.
pub fn sync(cx: &mut App) {
    let Some(state) = cx.try_global::<Ui>().map(|ui| ui.state.clone()) else {
        return;
    };
    let s = state.read(cx);
    let cfg = &s.config;
    if !cfg.overlay.enabled {
        close(cx);
        return;
    }
    let (corner, diameter, offset) = (cfg.overlay.corner, cfg.overlay_size(), cfg.overlay_offset());
    let hide = (cfg.overlay.hide_when_synced && s.badge() == Badge::AllSynced)
        || (cfg.overlay.hide_in_fullscreen && win::fullscreen_busy());
    let want_grown = cfg.overlay.grown;
    let mon = win::primary_monitor();
    let scale = view::sane_scale(mon.scale);
    // What was changed here stands until the config holds it.
    let cfg_lists = FloatLists::of(cfg);
    let cfg_width = place::px(cfg.float_width(), scale);
    let (held_lists, held_width) = match cx.try_global::<OverlaySlot>() {
        Some(slot) => (
            slot.lists.clone().filter(|l| *l != cfg_lists),
            slot.width.filter(|w| w.1 || w.0 != cfg_width),
        ),
        None => (None, None),
    };
    let view = Held {
        width: held_width.map_or(cfg_width, |w| w.0),
        radius: cfg.overlay_radius(),
        rows: s
            .float_repos_of(held_lists.as_ref().unwrap_or(&cfg_lists), unix_now())
            .len(),
        health: cfg.float.health,
        tail: usize::from(show_prs(cfg) && !s.open_prs().is_empty()),
    };
    // While its edge is dragged its window holds the widest it can get.
    let widest = Held {
        width: place::px(crate::config::FLOAT_MAX_WIDTH, scale),
        ..view
    };
    let ink = cx
        .try_global::<OverlaySlot>()
        .map_or_else(|| (gpui::black(), gpui::black()), |slot| slot.ink);
    let summary = tooltip_text(s, ink);

    ensure_open(state.clone(), cx);
    ensure_timer(cx);

    let physical = |v: f32| (v * scale).round() as i32;
    let pad = layout::badge_pad(scale);
    let panel = panel_over_badge(cx);
    let slot = cx.default_global::<OverlaySlot>();
    slot.summary = summary;
    slot.lists = held_lists;
    slot.width = held_width;
    if slot.drag.is_some_and(|d| d.is_drag()) {
        // The drag moves it.
        return;
    }
    let (badge, corner) = slot.held.unwrap_or_else(|| {
        let badge = layout::corner(
            mon.work,
            corner,
            physical(diameter),
            (physical(offset.0), physical(offset.1)),
        );
        (badge, corner)
    });
    let frame = grown_frame(badge, corner, mon.work, scale, view);

    // Asked to grow or to shrink: from however far grown it is now.
    match slot.grown {
        None => slot.grown = Some(want_grown),
        Some(grown) if grown != want_grown => {
            let (from, _) = slot.growth();
            slot.grown = Some(want_grown);
            slot.anim = Some((from, None));
        }
        Some(_) => {}
    }
    let (g, _) = slot.growth();
    // The window holds the view from before it starts to grow until
    // after it has shrunk.
    let big = want_grown || g > 0.0 || slot.anim.is_some();
    let sizing = big && slot.width.is_some_and(|w| w.1);
    let held = if sizing {
        grown_frame(badge, corner, mon.work, scale, widest)
    } else if big {
        frame
    } else {
        badge
    };
    // The undo plate, beside the view at rest, until it has faded.
    // With it goes what it would have undone.
    if slot.plate_gone() {
        slot.plate = None;
        slot.undo.clear();
    }
    let grown_still = big && g >= 1.0 && slot.anim.is_none() && !sizing;
    if !grown_still && slot.anim.is_some() {
        slot.plate = None;
        slot.undo.clear();
    }
    let plate = slot
        .plate
        .filter(|_| grown_still)
        .map(|_| place::plate(frame, mon.work, scale));
    let around = match plate {
        Some(p) => Rect::new(
            held.left.min(p.left),
            held.top.min(p.top),
            held.right.max(p.right),
            held.bottom.max(p.bottom),
        ),
        None => held,
    };
    let area = around.outset(pad);
    // At rest it is cut to the sheet's own shape (and the plate's); while
    // that changes, to nothing.
    let local = |r: Rect| {
        let r = r.outset(pad);
        Rect::new(
            r.left - area.left,
            r.top - area.top,
            r.right - area.left,
            r.bottom - area.top,
        )
    };
    let shape = (slot.anim.is_none() && !sizing).then(|| {
        let mut cut = vec![(
            local(held),
            physical(view.radius).min(badge.width() / 2) + pad,
        )];
        if let Some(p) = plate {
            cut.push((local(p), physical(place::PLATE_RADIUS) + pad));
        }
        cut
    });
    slot.placed = Some(badge);
    slot.pad = pad;
    let to = Placing {
        area,
        frame,
        plate,
        shape,
    };
    let Some(refresh) = place_window(state, to, hide, panel, cx) else {
        // Hidden: so is what it says, and the wheel is no longer its.
        sync_tooltip(Vec::new(), cx);
        crate::float_tip::sync(cx);
        win::wheel_to(None);
        return;
    };
    if refresh {
        redraw(cx);
    }
    let text = tip_for(cx.default_global::<OverlaySlot>());
    sync_tooltip(text, cx);
    crate::float_tip::sync(cx);
    // The view's trees hear the wheel though it never has the focus.
    let slot = cx.default_global::<OverlaySlot>();
    let view = slot.cur.as_ref().map(|cur| cur.hwnd);
    win::wheel_to(view.filter(|_| slot.grown == Some(true)));
}

/// Where the view's window has to be, physical px: its inside, the
/// view's sheet and the undo plate in it, and the shape it is cut to.
pub(super) struct Placing {
    pub(super) area: Rect,
    pub(super) frame: Rect,
    pub(super) plate: Option<Rect>,
    pub(super) shape: Option<Vec<(Rect, i32)>>,
}

/// Puts the view's window where it has to be, or hides it: shows it
/// there, has a new window take over there, or changes the one it is in.
/// Gives whether it has to be drawn again, or nothing when it is hidden
/// or has no window.
pub(super) fn place_window(
    state: Entity<AppState>,
    to: Placing,
    hide: bool,
    panel: Option<isize>,
    cx: &mut App,
) -> Option<bool> {
    let Placing {
        area,
        frame,
        plate,
        shape,
    } = to;
    let slot = cx.default_global::<OverlaySlot>();
    let cur = slot.cur.as_mut()?;
    let h = cur.hwnd;
    if hide {
        if slot.visible {
            slot.visible = false;
            slot.drag = None;
            cx.spawn(async move |_| unsafe { win::hide(h) }).detach();
        }
        return None;
    }
    let mut refresh = false;
    if !slot.visible || cur.area.is_none() {
        // Not on the screen: placed as it is to be, and shown, topmost
        // and without activation. An open panel goes back above it in
        // the same task, so the badge never covers it.
        slot.visible = true;
        cur.area = Some(area);
        cur.frame = frame;
        cur.plate = plate;
        cur.shape = Some(shape.clone());
        refresh = true;
        cx.spawn(async move |_| unsafe {
            win::place_overlay(h, area, shape.as_deref());
            if let Some(p) = panel {
                win::panel_restack(p);
            }
        })
        .detach();
    } else if cur.area != Some(area) {
        // On the screen, and to be elsewhere or another size: a new
        // window comes up there, cloaked, and takes over once it has
        // drawn the same picture.
        if let Some(next) = slot.next.as_mut().filter(|n| n.area == Some(area))
            && (next.frame, next.plate) != (frame, plate)
        {
            next.frame = frame;
            next.plate = plate;
            refresh = true;
        }
        if slot.next.is_none()
            && let Some((handle, hwnd)) = open(state, true, cx)
        {
            cx.default_global::<OverlaySlot>().next = Some(Pane {
                handle,
                hwnd,
                area: Some(area),
                frame,
                plate,
                shape: Some(shape.clone()),
                drawn: 0,
            });
            cx.spawn(async move |_| unsafe {
                win::style_overlay(hwnd);
                win::place_overlay(hwnd, area, shape.as_deref());
                if let Some(p) = panel {
                    win::panel_restack(p);
                }
            })
            .detach();
        }
    } else {
        let reshape = cur.shape.as_ref() != Some(&shape);
        cur.shape = Some(shape.clone());
        // The same window, the view in it wider or narrower.
        if (cur.frame, cur.plate) != (frame, plate) {
            cur.frame = frame;
            cur.plate = plate;
            refresh = true;
        }
        // The window holds the plate: it comes now.
        if let Some(p) = slot.plate.as_mut().filter(|p| p.shown.is_none())
            && plate.is_some()
        {
            p.shown = Some(Instant::now());
            refresh = true;
        }
        // The window holds it: a growth waiting for that sets off.
        if let Some((from, None)) = slot.anim {
            slot.anim = Some((from, Some(Instant::now())));
            refresh = true;
        }
        if reshape {
            cx.spawn(async move |_| unsafe { win::shape_overlay(h, shape.as_deref()) })
                .detach();
        }
    }
    Some(refresh)
}

/// What the view says on hover, off its rows: the tray's summary, then a
/// line per repo that isn't synced.
pub(super) fn tooltip_text(s: &AppState, (text, muted): (Hsla, Hsla)) -> Lines {
    let problem = s.problem();
    let summary = crate::tray::summary(
        &crate::tray::TraySnapshot {
            statuses: &s.statuses,
            checking: s.sweeping,
            has_result: crate::tray::known(s),
            problem: problem.as_deref(),
            incomplete: s.capped.is_some(),
        },
        s.unsynced(),
    );
    let mut lines = vec![(format!("gitstat: {summary}"), text)];
    if let Some(note) = s.badge_note() {
        lines.push((format!("Badge: {note}"), muted));
    }
    const SHOWN: usize = 12;
    let unsynced: Vec<_> = s
        .in_order()
        .into_iter()
        .filter(|r| !r.is_synced())
        .collect();
    for r in unsynced.iter().take(SHOWN) {
        lines.push((format!("{}: {}", r.name, r.label()), muted));
    }
    if unsynced.len() > SHOWN {
        lines.push((format!("…and {} more", unsynced.len() - SHOWN), muted));
    }
    lines
}

/// Asks for the tooltip `lines` say, none when empty. As GPUI's own: it
/// shows once the mouse has rested on what it is of for a moment, a px
/// off the mouse; one that shows takes new words in place.
pub(super) fn sync_tooltip(lines: Lines, cx: &mut App) {
    let slot = cx.default_global::<OverlaySlot>();
    if slot.tip_text == lines {
        return;
    }
    // The same thing says something new: in place. Another: after the
    // wait, where the mouse is then.
    let same_spot = slot.tip_spot == slot.spot && !slot.tip_text.is_empty() && !lines.is_empty();
    slot.tip_spot = slot.spot;
    slot.tip_text = lines.clone();
    slot.tip_asked += 1;
    if let (true, Some(at)) = (same_spot, slot.tip_at) {
        // The same thing says something new.
        crate::float_tip::set_lines(Some((lines, at)), cx);
        return;
    }
    let asked = slot.tip_asked;
    // One shows: the mouse may be on its way onto it. It stays a moment
    // for the mouse to get there, and as long as the mouse is on it.
    if slot.tip_at.is_some() && crate::float_tip::shown_hwnd(cx).is_some() {
        cx.spawn(async move |cx| {
            let tick = Duration::from_millis(40);
            let mut off = Duration::ZERO;
            loop {
                cx.background_executor().timer(tick).await;
                let done = cx
                    .update(|cx| {
                        if cx.default_global::<OverlaySlot>().tip_asked != asked {
                            return true;
                        }
                        if crate::float_tip::holds_mouse(cx) {
                            off = Duration::ZERO;
                            return false;
                        }
                        off += tick;
                        if off < crate::float_tip::GRACE {
                            return false;
                        }
                        replace_tooltip(asked, cx);
                        true
                    })
                    .unwrap_or(true);
                if done {
                    break;
                }
            }
        })
        .detach();
        return;
    }
    replace_tooltip(asked, cx);
}

/// The tooltip that shows goes, and the one asked for (`asked`) shows
/// once the mouse has rested a moment, where it is then.
pub(super) fn replace_tooltip(asked: u64, cx: &mut App) {
    let slot = cx.default_global::<OverlaySlot>();
    slot.tip_at = None;
    let empty = slot.tip_text.is_empty();
    crate::float_tip::set_lines(None, cx);
    if empty {
        return;
    }
    cx.spawn(async move |cx| {
        cx.background_executor()
            .timer(crate::float_tip::DELAY)
            .await;
        cx.update(|cx| {
            let slot = cx.default_global::<OverlaySlot>();
            if slot.tip_asked != asked || !steady(slot) {
                return;
            }
            let at = win::cursor_pos();
            slot.tip_at = Some(at);
            let lines = slot.tip_text.clone();
            crate::float_tip::set_lines(Some((lines, at)), cx);
        })
        .ok();
    })
    .detach();
}
