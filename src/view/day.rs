//! The last 24 hours of every repo as a strip of bars in either view's top
//! bar: a part the flip carries, and over it where the mouse finds a bar.

use super::panel_scene::width;
use super::{Palette, Ui, glance, tip_by};
use crate::fleet::Fleet;
use crate::layout::Rect;
use crate::motion;
use crate::repo_menu::{self, Pick};
use crate::scene::day::{self, DAY_SECS, Place, work_since};
use crate::scene::panel::TINY;
use crate::scene::parts::{Key, Part, What};
use crate::scene::text::Look;
use crate::state::{AppState, unix_now};
use crate::timeline::clock;
use crate::tray::TrayAction;
use gitstat_core::day::{BAR_SECS, BARS, Bar};
use gpui::{
    AnyElement, App, Hsla, IntoElement, MouseButton, ParentElement, Styled, Window, div,
    prelude::*, px,
};
use std::rc::Rc;
use std::sync::Arc;

/// Repos a bar's tooltip names.
const NAMED: usize = 6;

#[derive(Clone)]
pub(super) struct DayPart {
    fleet: Arc<Fleet>,
    words: String,
    p: Palette,
    /// How far its room is open, and how strongly it shows in it, 0 to 1.
    room: f32,
    shown: f32,
}

/// The strip as `state` has it, when it shows.
pub(super) fn part(state: &AppState, p: &Palette, window: &Window) -> Option<DayPart> {
    let (room, shown) = glance::day_shows(window)?;
    Some(DayPart {
        words: format!("{}/h", state.fleet.day.last_hour),
        fleet: state.fleet.clone(),
        p: *p,
        room,
        shown,
    })
}

impl DayPart {
    /// The width of the words beside it, device px, and how far its room is
    /// open.
    pub(super) fn room(&self, window: &Window) -> (i32, f32) {
        (width(&self.words, TINY, window), self.room)
    }

    /// The shown bar you last looked during.
    fn look(&self, halved: bool) -> Option<usize> {
        let bar = self.fleet.day.bar(self.fleet.last_looked())?;
        Some(if halved { bar / 2 } else { bar })
    }

    /// What the scene draws, its boxes moved by `sh`.
    pub(super) fn parts(&self, at: &Place, sh: impl Fn(Rect) -> Rect) -> [Part; 2] {
        let p = self.p;
        let mut bars = day::counts(&self.fleet.day.bars, at.halved);
        // Nothing left in it while it shows: its ticks alone.
        if bars.is_empty() {
            bars = vec![(0, 0); if at.halved { BARS / 2 } else { BARS }];
        }
        let strip = Part::new(
            Key::Day,
            sh(at.strip),
            What::Day {
                bars: bars.into(),
                look: self.look(at.halved),
                colors: [p.blue, p.muted, p.border, p.text.opacity(0.7)],
            },
        );
        let look = Look::new(TINY, p.muted);
        let words = Part::words(Key::DayWords, sh(at.words), self.words.clone(), look);
        [strip, words].map(|part| Part {
            alpha: self.shown,
            ..part
        })
    }

    /// Over the strip, as big as it: each bar with commits lights, says
    /// what it holds and takes the trees to its time; a right click copies
    /// the day.
    pub(super) fn slot(&self, at: &Place, s: f32) -> AnyElement {
        let halved = at.halved;
        let bars = day::counts(&self.fleet.day.bars, halved);
        let look = self.look(halved);
        let n = bars.len();
        let long = if halved { 2 } else { 1 };
        let day = Rc::new(self.clone());
        let hits = bars
            .iter()
            .enumerate()
            .filter(|(i, (agents, others))| agents + others > 0 || look == Some(*i))
            .map(|(i, _)| {
                let (left, right) = day::across(at.strip, i, n, s);
                let starts = self.fleet.day.starts(i * long);
                let ends = starts + long as i64 * BAR_SECS;
                let day = day.clone();
                let lines = move |_: &App| {
                    let bar = &day::shown(&day.fleet.day.bars, halved)[i];
                    day.lines(bar, (starts, ends), look == Some(i))
                };
                div()
                    .id(("day-bar", i))
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left(px((left - at.strip.left) as f32 / s))
                    .w(px((right - left + day::gap(s)) as f32 / s))
                    .cursor_pointer()
                    .child(motion::lit(self.p.wash(0.0), true))
                    .tooltip(tip_by(lines, &self.p))
                    .on_click(move |_, _, cx| glide(ends - 1, cx))
            })
            .collect::<Vec<_>>();
        div()
            .id("day")
            .relative()
            .size_full()
            .on_mouse_down(MouseButton::Right, |_, window, cx| {
                cx.stop_propagation();
                copy_menu(None, window, cx);
            })
            .children(hits)
            .into_any_element()
    }

    fn lines(&self, bar: &Bar, (starts, ends): (i64, i64), look: bool) -> Vec<(String, Hsla)> {
        let p = self.p;
        let total = bar.total();
        let commits = match total {
            0 => "no commits".to_string(),
            1 => "1 commit".to_string(),
            n => format!("{n} commits"),
        };
        let when = format!("{} to {}", clock(starts), clock(ends));
        let mut lines = vec![(format!("{when} · {commits}"), p.text)];
        let named = bar.repos.iter().take(NAMED);
        let mut repos: Vec<String> = named.map(|(r, n)| format!("{r} {n}")).collect();
        if bar.repos.len() > NAMED {
            repos.push(format!("{} more", bar.repos.len() - NAMED));
        }
        if !repos.is_empty() {
            lines.push((repos.join(", "), p.muted));
        }
        if bar.agents > 0 {
            lines.push((format!("{} by agents", bar.agents), p.blue));
        }
        if look {
            let at = clock(self.fleet.last_looked());
            lines.push((format!("You last looked at {at}"), p.muted));
        }
        lines
    }
}

/// Glides every tree to `time`.
fn glide(time: i64, cx: &mut App) {
    if crate::flip::running(cx) {
        return;
    }
    if let Some(t) = cx.try_global::<Ui>().map(|ui| ui.timelines.clone()) {
        t.update(cx, |t, cx| t.glide_to_time(time, cx));
    }
}

/// The menu that copies what was done as Markdown: since `looked`, the last
/// look, when that is what was clicked, and the last 24 hours. It offers
/// what there is work of, and says from when that is known.
pub(super) fn copy_menu(looked: Option<i64>, window: &Window, cx: &App) {
    let Some(ui) = cx.try_global::<Ui>() else {
        return;
    };
    let fleet = &ui.state.read(cx).fleet;
    let now = unix_now();
    let ends: Vec<i64> = fleet.runs.iter().map(|r| r.run.end).collect();
    let since_looked = looked.and_then(|looked| {
        let since = work_since(&ends, looked, now)?;
        let words = match since > looked {
            true => format!("Copy the work since {}, no older is kept", clock(since)),
            false => format!("Copy the work since {}", clock(since)),
        };
        Some((since, words))
    });
    let day = work_since(&ends, now - DAY_SECS, now).map(|since| {
        let words = match since > now - DAY_SECS {
            true => format!("Copy the last 24 hours, from {}", clock(since)),
            false => "Copy the last 24 hours".to_string(),
        };
        (since, words)
    });
    let items: repo_menu::Items = since_looked
        .into_iter()
        .chain(day)
        .map(|(since, words)| Some((TrayAction::Pick(Pick::CopyWork(since)), words)))
        .collect();
    if !items.is_empty() {
        repo_menu::popup(items, crate::win::hwnd(window), cx);
    }
}
