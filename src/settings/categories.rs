//! The Categories page: each category's card, its filters and rows.

use super::*;

/// Steps through the orders a category or the floating view can have:
/// the panel's (`None`), then each of `SORTS`. `set` makes the action
/// that picks one.
pub(super) fn sort_stepper(
    id: &'static str,
    now: Option<RepoSort>,
    set: impl Fn(Option<RepoSort>) -> TrayAction,
    p: &Palette,
) -> AnyElement {
    let choices: Vec<Option<RepoSort>> = std::iter::once(None)
        .chain(SORTS.iter().map(|&(s, _, _)| Some(s)))
        .collect();
    let at = choices.iter().position(|c| *c == now).unwrap_or(0);
    let label = match now {
        None => "As the panel".to_string(),
        Some(s) => SORTS
            .iter()
            .find(|(x, _, _)| *x == s)
            .map_or_else(String::new, |(_, l, _)| (*l).to_string()),
    };
    stepper(
        id,
        label,
        (at > 0).then(|| set(choices[at - 1])),
        (at + 1 < choices.len()).then(|| set(choices[at + 1])),
        p,
    )
}

/// The categories with `change` made to them, to send as one action.
/// Their order stays; one more may be added at the end.
pub(super) fn edited(cfg: &Config, change: impl FnOnce(&mut Vec<Category>)) -> TrayAction {
    let mut categories = cfg.categories();
    let before = categories.len();
    change(&mut categories);
    let from = (0..categories.len())
        .map(|i| (i < before).then_some(i))
        .collect();
    TrayAction::SetCategories(categories, from)
}

/// The categories put in the order `place` leaves their places in, to
/// send as one action; one it takes out is removed.
fn placed(cfg: &Config, place: impl FnOnce(&mut Vec<usize>)) -> TrayAction {
    let categories = cfg.categories();
    let mut from: Vec<usize> = (0..categories.len()).collect();
    place(&mut from);
    let placed = from.iter().map(|&i| categories[i].clone()).collect();
    TrayAction::SetCategories(placed, from.into_iter().map(Some).collect())
}

/// The Categories page: one card per category, top to bottom in the
/// order repos are sorted into them.
pub(super) fn categories_page(
    cfg: &Config,
    editing: Option<&(usize, String)>,
    view: &Entity<SettingsView>,
    p: &Palette,
) -> Vec<AnyElement> {
    let categories = cfg.categories();
    let n = categories.len();
    let mut out: Vec<AnyElement> = vec![
        div()
            .px_1()
            .text_xs()
            .text_color(p.muted)
            .child(
                "Each repo goes in the first category that picks it, top to bottom. A category \
                 with no filter picks every repo left; a repo no category picks isn't listed.",
            )
            .into_any_element(),
    ];
    for (i, c) in categories.iter().enumerate() {
        out.push(category_card(cfg, i, n, c, editing, view, p));
    }
    out.push(
        div()
            .flex()
            .gap_2()
            .child(text_button("category-add", "Add category", p).on_click({
                let action = edited(cfg, |v| v.push(Category::default()));
                move |_, _, cx| send(action.clone(), cx)
            }))
            .child(
                text_button("category-reset", "Back to the defaults", p).on_click({
                    let action = {
                        let defaults = Category::defaults(&cfg.folds);
                        let from = vec![None; defaults.len()];
                        TrayAction::SetCategories(defaults, from)
                    };
                    move |_, _, cx| send(action.clone(), cx)
                }),
            )
            .into_any_element(),
    );
    out
}

pub(super) fn category_card(
    cfg: &Config,
    i: usize,
    n: usize,
    c: &Category,
    editing: Option<&(usize, String)>,
    view: &Entity<SettingsView>,
    p: &Palette,
) -> AnyElement {
    // The label, typed into in place; its colour; its place.
    let head = div()
        .flex()
        .items_center()
        .gap_3()
        .px_4()
        .py_3()
        .child(category_label(i, c, editing, view, p))
        .child(category_tones(cfg, i, c, p))
        .child(category_place(cfg, i, n, p));
    // Its filters, any or all of them.
    let mut rows = vec![
        head.into_any_element(),
        category_filters(cfg, i, c, p).into_any_element(),
    ];
    rows.extend(category_rows(cfg, i, c, p));
    let count = rows.len();
    // Its place names it, and so everything in it: the cards' buttons and
    // rows have the same ids.
    let mut card = div()
        .id(("category-card", i))
        .flex()
        .flex_col()
        .rounded_lg()
        .border_1()
        .border_color(p.border)
        .bg(p.surface)
        .overflow_hidden();
    for (k, row) in rows.into_iter().enumerate() {
        card = card.child(row);
        if k + 1 < count {
            card = card.child(div().mx_4().h(px(1.)).bg(p.border.opacity(0.7)));
        }
    }
    card.into_any_element()
}

/// A category's label, typed into in place.
pub(super) fn category_label(
    i: usize,
    c: &Category,
    editing: Option<&(usize, String)>,
    view: &Entity<SettingsView>,
    p: &Palette,
) -> AnyElement {
    let color = crate::view::tone_color(c.tone, p);
    match editing {
        Some((at, text)) if *at == i => div()
            .flex_1()
            .min_w_0()
            .px_2()
            .py_1()
            .rounded_md()
            .border_1()
            .border_color(p.button)
            .bg(p.bg)
            .text_sm()
            .child(format!("{text}▏"))
            .into_any_element(),
        _ => div()
            .id(("category-label", i))
            .flex_1()
            .min_w_0()
            .px_2()
            .py_1()
            .rounded_md()
            .text_sm()
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(color)
            .cursor_text()
            .child(motion::lit(p.wash(6.0), true))
            .child(format!("{} {}", c.glyph(), c.label))
            .on_click({
                let view = view.clone();
                let label = c.label.clone();
                move |_, window, cx| {
                    view.update(cx, |v, cx| {
                        v.editing = Some((i, label.clone()));
                        window.focus(&v.focus);
                        cx.notify();
                    });
                }
            })
            .into_any_element(),
    }
}

/// A category's colour, one of the tones.
pub(super) fn category_tones(cfg: &Config, i: usize, c: &Category, p: &Palette) -> gpui::Div {
    div()
        .flex()
        .flex_none()
        .gap_1()
        .children(
            crate::config::TONES
                .iter()
                .enumerate()
                .map(|(j, &(tone, _))| {
                    let on = tone == c.tone;
                    div()
                        .id(("category-tone", i * 16 + j))
                        .size(px(16.))
                        .rounded_full()
                        .bg(crate::view::tone_color(tone, p))
                        .border_2()
                        .border_color(if on { p.text } else { p.surface })
                        .when(!on, |d| {
                            let action = edited(cfg, |v| v[i].tone = tone);
                            d.cursor_pointer()
                                .on_click(move |_, _, cx| send(action.clone(), cx))
                        })
                }),
        )
}

/// A category's place among the `n`: up, down, or out.
pub(super) fn category_place(cfg: &Config, i: usize, n: usize, p: &Palette) -> gpui::Div {
    div()
        .flex()
        .flex_none()
        .gap_1()
        .child(step_button(
            ("category-up", i),
            "↑",
            (i > 0).then(|| placed(cfg, |v| v.swap(i, i - 1))),
            p,
        ))
        .child(step_button(
            ("category-down", i),
            "↓",
            (i + 1 < n).then(|| placed(cfg, |v| v.swap(i, i + 1))),
            p,
        ))
        .child(step_button(
            ("category-remove", i),
            "✕",
            (n > 1).then(|| {
                placed(cfg, |v| {
                    v.remove(i);
                })
            }),
            p,
        ))
}

/// Rounder than any chip is tall: its ends are half circles.
const CHIP_ROUND: f32 = 100.0;

/// A category's filters, each a chip that turns it on or off.
pub(super) fn category_chips(cfg: &Config, i: usize, c: &Category, p: &Palette) -> gpui::Div {
    div()
        .flex()
        .flex_wrap()
        .gap_2()
        .children(
            crate::config::FILTERS
                .iter()
                .enumerate()
                .map(|(j, &(filter, words))| {
                    let on = c.filters.contains(&filter);
                    let action = edited(cfg, |v| {
                        let f = &mut v[i].filters;
                        if let Some(at) = f.iter().position(|x| *x == filter) {
                            f.remove(at);
                        } else {
                            f.push(filter);
                        }
                    });
                    div()
                        .id(("category-filter", i * 32 + j))
                        .px_3()
                        .py_1()
                        .rounded_full()
                        .border_1()
                        .text_xs()
                        .cursor_pointer()
                        .when(on, |d| {
                            d.bg(p.button)
                                .border_color(p.button)
                                .text_color(p.button_text)
                        })
                        .when(!on, |d| {
                            d.border_color(p.border)
                                .text_color(p.muted)
                                .child(motion::lit(p.wash(CHIP_ROUND), true))
                        })
                        .child(words)
                        .on_click(move |_, _, cx| send(action.clone(), cx))
                }),
        )
}

/// A category's filters, any or all of them.
pub(super) fn category_filters(cfg: &Config, i: usize, c: &Category, p: &Palette) -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .gap_3()
        .px_4()
        .py_3()
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap_4()
                .child(row_text(
                    "Picks repos with",
                    if c.filters.is_empty() {
                        "No filter: every repo the categories above leave"
                    } else {
                        ""
                    },
                    p,
                ))
                .child(segmented(
                    "category-match",
                    vec![
                        ("Any of these", !c.all, edited(cfg, |v| v[i].all = false)),
                        ("All of these", c.all, edited(cfg, |v| v[i].all = true)),
                    ],
                    c.filters.len() > 1,
                    p,
                )),
        )
        .child(category_chips(cfg, i, c, p))
}

/// A category's settings under its filters: how far back "lately" looks
/// when a filter asks, its order, and where its repos show.
pub(super) fn category_rows(cfg: &Config, i: usize, c: &Category, p: &Palette) -> Vec<AnyElement> {
    let mut rows = Vec::new();
    if c.filters
        .iter()
        .any(|f| matches!(f, Filter::Active | Filter::Quiet))
    {
        let days = c.days.max(1.0);
        rows.push(setting_row(
            "Lately is",
            "How far back \"Active lately\" and \"Quiet for a while\" look",
            stepper(
                "category-days",
                if days == 1.0 {
                    "1 day".to_string()
                } else {
                    format!("{days} days")
                },
                (days > 1.0).then(|| edited(cfg, |v| v[i].days = (days - 1.0).max(1.0))),
                (days < 90.0).then(|| edited(cfg, |v| v[i].days = days + 1.0)),
                p,
            ),
            p,
        ));
    }
    // Its own order, or the panel's; and whether it is turned round.
    rows.push(setting_row(
        "Order",
        "Its repos' order, or the panel's.",
        sort_stepper(
            "category-sort",
            c.sort,
            |to| edited(cfg, |v| v[i].sort = to),
            p,
        ),
        p,
    ));
    rows.push(setting_row(
        "Turned round",
        "What sorts first comes last: with \"Last worked on\", the latest at the bottom.",
        segmented(
            "category-reverse",
            vec![
                ("Off", !c.reverse, edited(cfg, |v| v[i].reverse = false)),
                ("On", c.reverse, edited(cfg, |v| v[i].reverse = true)),
            ],
            true,
            p,
        ),
        p,
    ));
    let shows = |id: usize,
                 title: &'static str,
                 desc: &'static str,
                 on: bool,
                 set: fn(&mut Category, bool)| {
        let action = edited(cfg, |v| set(&mut v[i], !on));
        row_base()
            .id(("category-show", i * 4 + id))
            .child(motion::lit(p.wash(0.0).faint(0.5), true))
            .child(row_text(title, desc, p))
            .child(switch(on, p))
            .cursor_pointer()
            .on_click(move |_, _, cx| send(action.clone(), cx))
            .into_any_element()
    };
    rows.push(shows(0, "In the panel", "", c.panel, |c, on| c.panel = on));
    rows.push(shows(1, "In the big window", "", c.window, |c, on| {
        c.window = on
    }));
    rows.push(shows(
        2,
        "Pinned to the floating view",
        "Its repos come and go there as they match",
        c.float,
        |c, on| c.float = on,
    ));

    rows
}

/// Typing into a category's label: letters add to it, Backspace takes one
/// off, Enter keeps it, Esc leaves it as it was. True when the key was the
/// label's.
pub(super) fn label_key(
    view: &mut SettingsView,
    event: &gpui::KeyDownEvent,
    cfg: &Config,
    cx: &mut App,
) -> bool {
    let Some((i, text)) = view.editing.as_mut() else {
        return false;
    };
    let k = &event.keystroke;
    let m = &k.modifiers;
    if m.control || m.alt || m.platform || m.function {
        return false;
    }
    match k.key.as_str() {
        "escape" => view.editing = None,
        "backspace" => {
            text.pop();
        }
        "enter" => {
            let (i, label) = (*i, text.trim().to_string());
            view.editing = None;
            if !label.is_empty() {
                send(
                    edited(cfg, |v| {
                        if let Some(c) = v.get_mut(i) {
                            c.label = label;
                        }
                    }),
                    cx,
                );
            }
        }
        _ => match crate::view::typed(k) {
            Some(c) => {
                if text.chars().count() < 40 {
                    text.push_str(c);
                }
            }
            None => return false,
        },
    }
    true
}
