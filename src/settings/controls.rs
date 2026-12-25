//! The settings window's building blocks: groups, rows, switches, sliders and buttons.

use super::*;
use crate::motion::{Glow, HOVER_IN, Spring, Washes};
use gpui::{ElementId, HitboxBehavior};
use std::cell::RefCell;
use std::rc::Rc;

pub(super) fn config_banner(e: &str, p: &Palette) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .px_4()
        .py_3()
        .rounded_lg()
        .border_1()
        .border_color(p.red.opacity(0.5))
        .bg(p.red.opacity(0.08))
        .child(
            div().text_sm().text_color(p.red).child(
                "config.json has an error, so changes made here aren't saved until it's fixed.",
            ),
        )
        .child(div().text_xs().text_color(p.muted).child(e.to_string()))
        .into_any_element()
}

/// A heading over a card of rows.
pub(super) fn group(title: &'static str, rows: Vec<AnyElement>, p: &Palette) -> AnyElement {
    group_with_note(title, "", rows, p)
}

pub(super) fn group_with_note(
    title: &'static str,
    note: &'static str,
    rows: Vec<AnyElement>,
    p: &Palette,
) -> AnyElement {
    let count = rows.len();
    let mut card = div()
        .flex()
        .flex_col()
        .rounded_lg()
        .border_1()
        .border_color(p.border)
        .bg(p.surface)
        .overflow_hidden();
    for (i, row) in rows.into_iter().enumerate() {
        card = card.child(row);
        if i + 1 < count {
            card = card.child(div().mx_4().h(px(1.)).bg(p.border.opacity(0.7)));
        }
    }
    div()
        .flex()
        .flex_col()
        .gap_2()
        .child(
            div()
                .px_1()
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .child(title),
        )
        .when(!note.is_empty(), |d| {
            d.child(div().px_1().text_xs().text_color(p.muted).child(note))
        })
        .child(card)
        .into_any_element()
}

pub(super) fn row_base() -> Div {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap_4()
        .px_4()
        .py_3()
        .min_h(px(56.))
}

/// The title and description on a row's left.
pub(super) fn row_text(
    title: impl Into<SharedString>,
    desc: impl Into<SharedString>,
    p: &Palette,
) -> Div {
    let desc: SharedString = desc.into();
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .gap(px(2.))
        .child(div().text_sm().child(title.into()))
        .when(!desc.is_empty(), |d| {
            d.child(div().text_xs().text_color(p.muted).child(desc))
        })
}

/// A row with a control on its right.
pub(super) fn setting_row(
    title: &'static str,
    desc: &'static str,
    control: impl IntoElement,
    p: &Palette,
) -> AnyElement {
    row_base()
        .child(row_text(title, desc, p))
        .child(control)
        .into_any_element()
}

/// A switch for one of the on/off settings.
pub(super) fn flag(
    id: &'static str,
    title: &'static str,
    desc: &'static str,
    setting: Setting,
    enabled: bool,
    cfg: &Config,
    p: &Palette,
) -> AnyElement {
    let on = setting.is_on(cfg);
    toggle_row(id, title, desc, on, enabled, TrayAction::Toggle(setting), p)
}

/// A row that flips a switch; the whole row is the hit target.
pub(super) fn toggle_row(
    id: &'static str,
    title: &'static str,
    desc: &'static str,
    on: bool,
    enabled: bool,
    action: TrayAction,
    p: &Palette,
) -> AnyElement {
    row_base()
        .id(id)
        .child(motion::lit(p.wash(0.0).faint(0.5), enabled))
        .child(row_text(title, desc, p))
        .child(switch(on, p))
        .when(!enabled, |r| r.opacity(0.45))
        .when(enabled, |r| {
            r.cursor_pointer()
                .on_click(move |_, _, cx| send(action.clone(), cx))
        })
        .into_any_element()
}

/// The slider the mouse has hold of, by its id; 0 for none.
pub(super) static SLIDING: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// Nearer its place than this on a slider's run, the knob is there: under
/// a px of it.
const SHARE_EPS: f32 = 0.002;

/// A slider from `min` to `max` in whole `step`s. A press on it, and a
/// drag from there, send what `action` makes of the value under the mouse.
pub(super) fn slider(
    id: u32,
    value: f32,
    (min, max, step): (f32, f32, f32),
    enabled: bool,
    action: fn(f32) -> TrayAction,
    p: &Palette,
) -> AnyElement {
    use gpui::{DispatchPhase, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent};
    use std::sync::atomic::Ordering;
    let dim = if enabled { 1.0 } else { 0.45 };
    let (track, filled, knob) = (
        p.border.opacity(dim),
        p.button.opacity(dim),
        p.text.opacity(dim),
    );
    let span = (max - min).max(f32::EPSILON);
    let share = ((value - min) / span).clamp(0.0, 1.0);
    gpui::canvas(
        |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
        move |bounds, hitbox, window, _| {
            // The knob glides to the step the mouse is at, and grows a
            // little under it.
            let over = enabled && window.is_window_hovered() && hitbox.is_hovered(window);
            let state = ElementId::from(("slider", id as usize));
            let now = motion::now();
            let (share, moving, glow) = window.with_global_id(state, |state, window| {
                window.with_element_state(state, |was: Option<(Spring, _)>, _| {
                    let (mut place, glow): (Spring, Rc<RefCell<Glow>>) =
                        was.unwrap_or_else(|| (Spring::at_rest(share), Rc::default()));
                    place.go(share, HOVER_IN, SHARE_EPS, now);
                    let (at, moving) = place.shown(now, SHARE_EPS);
                    ((at, moving, glow.clone()), (place, glow))
                })
            });
            let (hover, _, growing) = glow.borrow_mut().drawn(over, Washes::Live, now);
            if moving || growing {
                window.request_animation_frame();
            }
            if enabled {
                motion::react(&hitbox, over, &glow, window);
            }
            let (h, d) = (px(4.), px(12.));
            let top = bounds.origin.y + (bounds.size.height - h) / 2.;
            let run = bounds.size.width - d;
            let line = |from: gpui::Pixels, w: gpui::Pixels, color| {
                gpui::fill(Bounds::new(point(from, top), size(w, h)), color).corner_radii(px(2.))
            };
            window.paint_quad(line(bounds.origin.x, bounds.size.width, track));
            window.paint_quad(line(bounds.origin.x, run * share + d / 2., filled));
            let at = Bounds::new(
                point(
                    bounds.origin.x + run * share,
                    bounds.origin.y + (bounds.size.height - d) / 2.,
                ),
                size(d, d),
            )
            .dilate(px(hover));
            window.paint_quad(gpui::fill(at, knob).corner_radii(at.size.width / 2.));
            if !enabled {
                return;
            }
            let pick = move |x: gpui::Pixels, cx: &mut App| {
                let t = (f32::from(x - bounds.origin.x - d / 2.) / f32::from(run).max(1.0))
                    .clamp(0.0, 1.0);
                let v = (min + (t * span / step).round() * step).clamp(min, max);
                if (v - value).abs() > step / 4.0 {
                    send(action(v), cx);
                }
            };
            window.on_mouse_event(move |e: &MouseDownEvent, phase, _, cx| {
                if phase == DispatchPhase::Bubble
                    && e.button == MouseButton::Left
                    && bounds.contains(&e.position)
                {
                    SLIDING.store(id, Ordering::Relaxed);
                    pick(e.position.x, cx);
                }
            });
            window.on_mouse_event(move |e: &MouseMoveEvent, phase, _, cx| {
                if phase != DispatchPhase::Bubble || SLIDING.load(Ordering::Relaxed) != id {
                    return;
                }
                if e.pressed_button == Some(MouseButton::Left) {
                    pick(e.position.x, cx);
                } else {
                    SLIDING.store(0, Ordering::Relaxed);
                }
            });
            window.on_mouse_event(move |e: &MouseUpEvent, phase, _, _| {
                if phase == DispatchPhase::Bubble && e.button == MouseButton::Left {
                    SLIDING.store(0, Ordering::Relaxed);
                }
            });
        },
    )
    .flex_none()
    .w(px(160.))
    .h(px(20.))
    .into_any_element()
}

/// A switch, whose knob glides across as it turns on or off.
pub(super) fn switch(on: bool, p: &Palette) -> impl IntoElement + use<> {
    /// How far the knob goes.
    const RUN: f32 = 20.0;
    let (button, knob, muted) = (p.button, p.button_text, p.muted);
    motion::follow("switch", on, move |on| {
        div()
            .flex()
            .flex_none()
            .items_center()
            .w(px(40.))
            .h(px(20.))
            .px(px(3.))
            .rounded_full()
            .border_1()
            .border_color(lerp_color(muted, button, on))
            .when(on > 0.0, |d| d.bg(button.opacity(on)))
            .child(
                div()
                    .ml(px(RUN * on))
                    .size(px(12.))
                    .rounded_full()
                    .bg(lerp_color(muted, knob, on)),
            )
            .into_any_element()
    })
}

pub(super) fn radio_row(
    id: (&'static str, usize),
    title: impl Into<SharedString>,
    desc: &'static str,
    on: bool,
    action: TrayAction,
    p: &Palette,
) -> AnyElement {
    let (button, muted) = (p.button, p.muted);
    div()
        .id(id)
        .child(motion::lit(p.wash(0.0).faint(0.5), !on))
        .flex()
        .items_center()
        .gap_3()
        .px_4()
        .py(px(10.))
        .child(motion::follow("dot", on, move |on| {
            div()
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(px(18.))
                .rounded_full()
                .border_2()
                .border_color(lerp_color(muted, button, on))
                .when(on > 0.0, |d| {
                    d.child(div().size(px(8. * on)).rounded_full().bg(button))
                })
                .into_any_element()
        }))
        .child(row_text(title, desc, p))
        .when(!on, |r| {
            r.cursor_pointer()
                .on_click(move |_, _, cx| send(action.clone(), cx))
        })
        .into_any_element()
}

/// A row of buttons, one of them picked.
pub(super) fn segmented(
    id: &'static str,
    options: Vec<(&'static str, bool, TrayAction)>,
    enabled: bool,
    p: &Palette,
) -> AnyElement {
    let (text, muted, on_text, button) = (p.text, p.muted, p.button_text, p.button);
    let mark = Mark::default();
    div()
        .relative()
        .flex()
        .flex_none()
        .p(px(2.))
        .gap(px(2.))
        .rounded_md()
        .border_1()
        .border_color(p.border)
        .bg(p.bg)
        .when(!enabled, |d| d.opacity(0.45))
        .child(mark.clone().glide(id, move |at, window| {
            window.paint_quad(gpui::fill(at, button).corner_radii(px(4.)));
        }))
        .children(
            options
                .into_iter()
                .enumerate()
                .map(|(i, (label, on, action))| {
                    div()
                        .id((id, i))
                        .px_3()
                        .py_1()
                        .rounded(px(4.))
                        .text_xs()
                        .child(motion::lit(p.wash(4.0), enabled && !on))
                        .when(on, |b| b.child(mark.here()).text_color(on_text))
                        .when(!on, |b| b.text_color(muted))
                        .when(enabled && !on, |b| {
                            b.cursor_pointer()
                                .hover(|s| s.text_color(text))
                                .on_click(move |_, _, cx| send(action.clone(), cx))
                        })
                        .child(label)
                }),
        )
        .into_any_element()
}

/// − value +, each button off at its end of the range.
pub(super) fn stepper(
    id: &'static str,
    value: String,
    down: Option<TrayAction>,
    up: Option<TrayAction>,
    p: &Palette,
) -> AnyElement {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap_1()
        .child(step_button((id, 0), "−", down, p))
        .child(div().w(px(84.)).text_center().text_sm().child(value))
        .child(step_button((id, 1), "+", up, p))
        .into_any_element()
}

pub(super) fn step_button(
    id: (&'static str, usize),
    glyph: &'static str,
    action: Option<TrayAction>,
    p: &Palette,
) -> AnyElement {
    div()
        .id(id)
        .flex()
        .items_center()
        .justify_center()
        .size_7()
        .rounded_md()
        .border_1()
        .border_color(p.border)
        .bg(p.bg)
        // Inside its border.
        .child(motion::lit(p.wash(5.0), action.is_some()))
        .child(glyph)
        .map(|b| match action {
            Some(action) => b
                .cursor_pointer()
                .on_click(move |_, _, cx| send(action.clone(), cx)),
            None => b.opacity(0.35),
        })
        .into_any_element()
}

pub(super) fn text_button(
    id: impl Into<gpui::ElementId>,
    label: &'static str,
    p: &Palette,
) -> gpui::Stateful<Div> {
    div()
        .id(id)
        .flex_none()
        .px_3()
        .py_1()
        .rounded_md()
        .border_1()
        .border_color(p.border)
        .bg(p.bg)
        .text_xs()
        .cursor_pointer()
        // Inside its border.
        .child(motion::lit(p.wash(5.0), true))
        .child(label)
}

/// Folder `i` of the list (0 is `path`), with its buttons.
pub(super) fn folder_row(
    i: usize,
    path: &str,
    fate: Option<&crate::config::Folder>,
    p: &Palette,
) -> AnyElement {
    use crate::config::Folder;
    // A folder another one already covers is never looked in on its own.
    let desc = match fate {
        Some(Folder::Covered(earlier)) => {
            format!("Not looked in: {} already covers it", earlier.display())
        }
        Some(Folder::Holds(earlier)) => format!(
            "Not looked in: it holds {}, which is watched already. Remove that one to watch all of this.",
            earlier.display()
        ),
        _ if i == 0 => "Main folder".to_string(),
        _ => String::new(),
    };
    let shown = if path.trim().is_empty() {
        "(none)".to_string()
    } else {
        path.to_string()
    };
    row_base()
        .child(
            div()
                .flex()
                .items_center()
                .gap_3()
                .flex_1()
                .min_w_0()
                .child(div().flex_none().text_color(p.muted).child("▭"))
                .child(row_text(shown, desc, p)),
        )
        .child(
            div()
                .flex()
                .flex_none()
                .gap_2()
                .child(
                    text_button(("change-folder", i), "Change…", p)
                        .on_click(move |_, _, cx| pick_folder(Some(i), cx)),
                )
                .when(i > 0, |d| {
                    d.child(text_button(("remove-folder", i), "Remove", p).on_click(
                        move |_, _, cx| {
                            let cfg = cx.global::<Ui>().state.read(cx).config.clone();
                            let mut more = cfg.more_paths;
                            if i - 1 < more.len() {
                                more.remove(i - 1);
                                send(TrayAction::SetFolders(cfg.path, more), cx);
                            }
                        },
                    ))
                }),
        )
        .into_any_element()
}
