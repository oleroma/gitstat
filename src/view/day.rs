//! The last 24 hours of every repo as a strip of bars in either view's top
//! bar: a part the flip carries, and over it where the mouse finds a bar.

use super::panel_scene::width;
use super::{Palette, Ui, glance, tip};
use crate::fleet::Fleet;
use crate::layout::Rect;
use crate::motion;
use crate::repo_menu::{self, Pick};
use crate::scene::day::{self, Place};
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
use std::sync::Arc;

/// Repos a bar's tooltip names.
const NAMED: usize = 6;

pub(super) struct DayPart {
    fleet: Arc<Fleet>,
    words: String,
    p: Palette,
}

/// The strip as `state` has it, when it shows.
pub(super) fn part(state: &AppState, p: &Palette) -> Option<DayPart> {
    glance::day_shows(state).then(|| DayPart {
        words: format!("{}/h", state.fleet.day.last_hour),
        fleet: state.fleet.clone(),
        p: *p,
    })
}

impl DayPart {
    /// The width of the words beside it, device px.
    pub(super) fn width(&self, window: &Window) -> i32 {
        width(&self.words, TINY, window)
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
        [
            strip,
            Part::words(Key::DayWords, sh(at.words), self.words.clone(), look),
        ]
    }

    /// Over the strip, as big as it: each bar with commits lights, says
    /// what it holds and takes the trees to its time; a right click copies
    /// the day.
    pub(super) fn slot(&self, at: &Place, s: f32) -> AnyElement {
        let bars = day::shown(&self.fleet.day.bars, at.halved);
        let look = self.look(at.halved);
        let n = bars.len();
        let hits = bars
            .iter()
            .enumerate()
            .filter(|(i, bar)| bar.total() > 0 || look == Some(*i))
            .map(|(i, bar)| {
                let (left, right) = day::across(at.strip, i, n, s);
                let long = if at.halved { 2 } else { 1 };
                let starts = self.fleet.day.starts(i * long);
                let ends = starts + long as i64 * BAR_SECS;
                let lines = self.lines(bar, (starts, ends), look == Some(i));
                div()
                    .id(("day-bar", i))
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left(px((left - at.strip.left) as f32 / s))
                    .w(px((right - left + day::gap(s)) as f32 / s))
                    .cursor_pointer()
                    .child(motion::lit(self.p.wash(0.0), true))
                    .tooltip(tip(lines, &self.p))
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
/// look, when that is what was clicked, and the last 24 hours.
pub(super) fn copy_menu(looked: Option<i64>, window: &Window, cx: &App) {
    let copy = |since, words: String| Some((TrayAction::Pick(Pick::CopyWork(since)), words));
    let looked = looked.map(|t| copy(t, format!("Copy the work since {}", clock(t))));
    let day = copy(unix_now() - 86_400, "Copy the last 24 hours".into());
    let items = looked.into_iter().chain([day]).collect();
    repo_menu::popup(items, crate::win::hwnd(window), cx);
}
