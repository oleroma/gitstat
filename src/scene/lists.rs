//! What moves by itself in the panel's list: its rows on their way to other
//! places, the washes of the ones that changed, the marks of the ones being
//! checked, and the keyboard's mark. The panel lays its list out as it is
//! to be, and this says how far everything still is from there.

use super::panel::Layout;
use crate::config::Section;
use crate::icon::FolderState;
use crate::layout::Rect;
use crate::motion::{self, PLACE_EPS, Place, Pulse, STRENGTH_EPS, Shifts, Spring};
use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// A repo is marked as being checked once its check has run this long: most
/// are over sooner.
pub const CHECK_SHOWS: Duration = Duration::from_millis(300);
/// The mark comes and goes over this long, and breathes once in that long,
/// down to that much of its strength.
const MARK_EASE: Duration = Duration::from_millis(160);
const BREATH: f32 = 1.4;
const BREATH_LOW: f32 = 0.4;
/// What follows the rows grew or shrank by more than this, device px: the
/// list glides there. By less, it is there at once.
const TAIL_JUMP: i32 = 20;

/// A thing of the list that has a place of its own.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Item {
    Heading(Section),
    Row(PathBuf),
    Tail(usize),
    /// The panel's own bottom edge.
    Foot,
}

/// What a row shows for a while.
#[derive(Default)]
struct Look {
    state: Option<FolderState>,
    pulse: Option<Pulse>,
    check: Option<Spring>,
    /// As last drawn.
    mark: f32,
}

/// The list as it is laid out for a frame.
pub struct Frame<'a> {
    /// Each row's repo, state and since when it is being checked, as the
    /// layout has the rows.
    pub rows: Vec<(&'a Path, FolderState, Option<Instant>)>,
    pub filter: &'a str,
    /// How far the list was scrolled before the layout cut that short,
    /// device px.
    pub wanted: i32,
    /// Not while a flip draws the panel: all stays as it was drawn last.
    pub live: bool,
}

/// How a row is drawn now, 0 to 1 each.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RowShown {
    /// The row itself, coming in.
    pub strength: f32,
    /// Its wash, and its mark.
    pub wash: f32,
    pub mark: f32,
}

/// How the list is drawn now.
#[derive(Default)]
pub struct Shown {
    pub rows: Vec<RowShown>,
    pub headings: Vec<f32>,
    pub tail: Vec<f32>,
    /// The rows drawn over the others, by index, the last one topmost.
    pub lifted: Vec<usize>,
    /// Where the keyboard's mark is, and the row it is of, by index.
    pub cursor: Option<(Rect, usize)>,
    /// The next frame differs.
    pub moving: bool,
    /// Something is on its way that a flip waits for.
    pub settling: bool,
}

#[derive(Default)]
pub struct ListMotion {
    shifts: Shifts<Item>,
    /// What followed the rows was this tall, and how often that jumped.
    tail: Vec<i32>,
    jumps: u32,
    /// The panel's height as the filter was typed: it stays that tall.
    held: Option<i32>,
    height: i32,
    looks: HashMap<PathBuf, Look>,
    filter: String,
    cursor: Option<PathBuf>,
    /// The repo it was drawn on, where, from the list's top, and how far
    /// it still is from its row.
    cursor_was: Option<(PathBuf, i32)>,
    cursor_off: Option<Spring>,
    /// The rows as last laid out, each with its band's top and bottom, and
    /// the list's height, its scroll and how far that goes.
    rows: Vec<(PathBuf, i32, i32)>,
    list: (i32, i32, i32),
}

/// Which way an arrow key goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Go {
    Up,
    Down,
}

impl ListMotion {
    /// Moves what `layout` places to where it shows at `now`.
    pub fn frame(&mut self, layout: &mut Layout, f: &Frame, now: Instant) -> Shown {
        if f.live {
            self.place(layout, f, now);
        }
        let mut shown = Shown {
            headings: vec![1.0; layout.headings.len()],
            tail: vec![1.0; layout.tail.len()],
            ..Shown::default()
        };
        if f.live {
            self.shift(layout, f, now, &mut shown);
        }
        let still = f.live && self.shifts.still();
        for &(path, state, since) in &f.rows {
            let look = self.looks.entry(path.to_path_buf()).or_default();
            let strength = match f.live {
                true => self.shifts.strength(&Item::Row(path.to_path_buf())),
                false => 1.0,
            };
            if f.live && look.state.replace(state).is_some_and(|was| was != state) {
                look.pulse = Some(Pulse::default());
            }
            let wash = look.pulse.as_mut().map(|p| p.at(still, now));
            if wash == Some(None) {
                look.pulse = None;
            }
            if f.live {
                look.check(since, now, &mut shown.moving);
            }
            shown.moving |= f.live && look.pulse.is_some();
            shown.rows.push(RowShown {
                strength,
                wash: wash.flatten().unwrap_or(0.0),
                mark: look.mark,
            });
        }
        // Every row has its look by now: with more, some are of rows gone.
        if self.looks.len() > f.rows.len() {
            let here: HashSet<&Path> = f.rows.iter().map(|(p, ..)| *p).collect();
            self.looks.retain(|p, _| here.contains(p.as_path()));
        }
        self.mark(layout, f, now, &mut shown);
        shown.moving |= shown.settling;
        shown
    }

    /// Where the list has everything, once it is still.
    fn place(&mut self, layout: &mut Layout, f: &Frame, now: Instant) {
        // While the filter thins the list out, the panel stays as tall.
        match (f.filter.is_empty(), self.held) {
            (true, _) => self.held = None,
            (false, None) if self.height > 0 => self.held = Some(self.height),
            _ => {}
        }
        if let Some(held) = self.held {
            layout.stretch((held - layout.size.1).max(0));
        }
        self.height = layout.size.1;

        let heights: Vec<i32> = layout.tail.iter().map(Rect::height).collect();
        let same = heights.len() == self.tail.len();
        let jumped = |(a, b): (&i32, &i32)| (a - b).abs() >= TAIL_JUMP;
        if same && heights.iter().zip(&self.tail).any(jumped) {
            self.jumps = self.jumps.wrapping_add(1);
        }
        self.tail = heights;

        let mut order = DefaultHasher::new();
        let places = self.places(layout, f);
        for p in &places {
            p.key.hash(&mut order);
        }
        (self.held.is_some(), self.jumps).hash(&mut order);
        self.shifts.settle(order.finish(), places, now);
    }

    fn places(&self, layout: &Layout, f: &Frame) -> Vec<Place<Item>> {
        // From the top of what the list holds, however it is scrolled.
        let from = layout.list.top - layout.scroll;
        let jump = (f.wanted - layout.scroll) as f32;
        let place = |key: Item, top: i32| Place {
            fixed: !matches!(key, Item::Row(_)),
            key,
            at: (top - from) as f32,
            jump,
        };
        let mut places = Vec::new();
        let mut rows = layout.rows.iter().zip(&f.rows).peekable();
        for (i, h) in layout.headings.iter().enumerate() {
            places.push(place(Item::Heading(h.section), h.rect.top));
            while let Some((row, (path, ..))) = rows.next_if(|(row, _)| row.section == i) {
                places.push(place(Item::Row(path.to_path_buf()), row.rect.top));
            }
        }
        let tail = layout.tail.iter().enumerate();
        places.extend(tail.map(|(i, r)| place(Item::Tail(i), r.top)));
        places.push(Place {
            key: Item::Foot,
            fixed: true,
            at: layout.size.1 as f32,
            jump: 0.0,
        });
        places
    }

    /// Moves everything from its place to where it shows.
    fn shift(&self, layout: &mut Layout, f: &Frame, now: Instant, shown: &mut Shown) {
        let shifts = &self.shifts;
        for (h, k) in layout.headings.iter_mut().zip(&mut shown.headings) {
            let item = Item::Heading(h.section);
            h.down(shifts.of(&item, now));
            *k = shifts.strength(&item);
        }
        for (row, (path, ..)) in layout.rows.iter_mut().zip(&f.rows) {
            row.down(shifts.of(&Item::Row(path.to_path_buf()), now));
        }
        for (i, (r, k)) in layout.tail.iter_mut().zip(&mut shown.tail).enumerate() {
            *r = r.down(shifts.of(&Item::Tail(i), now));
            *k = shifts.strength(&Item::Tail(i));
        }
        layout.stretch(shifts.of(&Item::Foot, now));
        shown.lifted = shifts
            .crossing()
            .iter()
            .filter_map(|item| {
                let Item::Row(path) = item else { return None };
                f.rows.iter().position(|(p, ..)| p == path)
            })
            .collect();
        shown.settling |= shifts.moving();
    }

    /// Puts the keyboard's mark on its row, gliding there from the row it
    /// was on. While the list is filtered it starts on the first match.
    fn mark(&mut self, layout: &Layout, f: &Frame, now: Instant, shown: &mut Shown) {
        let from = layout.list.top - layout.scroll;
        if f.live {
            self.rows = layout
                .rows
                .iter()
                .zip(&f.rows)
                .map(|(row, (path, ..))| {
                    let (top, bottom) = (row.band.top - from, row.band.bottom - from);
                    (path.to_path_buf(), top, bottom)
                })
                .collect();
            self.list = (layout.list.height(), layout.scroll, layout.max_scroll);
            let first = f.rows.first().map(|(p, ..)| p.to_path_buf());
            if self.filter != f.filter {
                self.filter = f.filter.to_string();
                if !f.filter.is_empty() {
                    self.cursor = first;
                }
            }
        }
        let at = |path: &PathBuf| f.rows.iter().position(|(p, ..)| p == path);
        let Some(i) = self.cursor.as_ref().and_then(at) else {
            self.cursor = None;
            self.cursor_was = None;
            self.cursor_off = None;
            return;
        };
        let (path, row) = (f.rows[i].0, &layout.rows[i]);
        let top = row.band.top - from;
        if f.live
            && let Some((was, y)) = &self.cursor_was
            && was != path
        {
            self.cursor_off
                .get_or_insert_with(|| Spring::at_rest(0.0))
                .push((y - top) as f32, motion::CURSOR, PLACE_EPS, now);
        }
        let (off, moving) = match &self.cursor_off {
            Some(off) if f.live => off.shown(now, PLACE_EPS),
            _ => (0.0, false),
        };
        if !moving {
            self.cursor_off = None;
        }
        let off = off.round() as i32;
        self.cursor_was = Some((path.to_path_buf(), top + off));
        shown.settling |= moving;
        let band = Rect::new(
            row.label.left,
            row.band.top,
            row.label.right,
            row.band.bottom,
        );
        shown.cursor = Some((band.down(off), i));
    }

    /// An arrow key: the mark goes to the next row that way, from none to
    /// the first or the last. Gives where the list has to be scrolled to
    /// for it to show, and how far it goes, device px.
    pub fn go(&mut self, go: Go) -> Option<(i32, i32)> {
        let last = self.rows.len().checked_sub(1)?;
        let at = self
            .cursor
            .as_ref()
            .and_then(|c| self.rows.iter().position(|(p, ..)| p == c));
        let to = match (go, at) {
            (Go::Down, None) => 0,
            (Go::Up, None) => last,
            (Go::Down, Some(i)) => (i + 1).min(last),
            (Go::Up, Some(i)) => i.saturating_sub(1),
        };
        let (path, top, bottom) = &self.rows[to];
        self.cursor = Some(path.clone());
        let (tall, scroll, max) = self.list;
        // A row's height of room, for the next one or its heading to show.
        let room = bottom - top;
        let to = match to {
            0 => 0,
            _ => scroll.max(bottom + room - tall).min(top - room),
        };
        Some((to.clamp(0, max), max))
    }

    /// The repo the keyboard's mark is on; none while the list by `filter`
    /// is yet to be drawn.
    pub fn cursor(&self, filter: &str) -> Option<&PathBuf> {
        self.cursor.as_ref().filter(|_| self.filter == filter)
    }
}

impl Look {
    /// The mark while its repo is being checked, `since` when: only once
    /// that takes a while.
    fn check(&mut self, since: Option<Instant>, now: Instant, moving: &mut bool) {
        let ran = since.map(|s| now.saturating_duration_since(s));
        let to = match ran {
            Some(ran) if ran >= CHECK_SHOWS => 1.0,
            _ => 0.0,
        };
        if to == 0.0 && self.check.is_none() {
            self.mark = 0.0;
            return;
        }
        let spring = self.check.get_or_insert_with(|| Spring::at_rest(0.0));
        spring.go(to, MARK_EASE, STRENGTH_EPS, now);
        let (k, on) = spring.shown(now, STRENGTH_EPS);
        if k <= 0.0 && !on {
            self.check = None;
            self.mark = 0.0;
            return;
        }
        *moving = true;
        // The check over, it goes from the strength it has.
        self.mark = match ran.filter(|_| to > 0.0) {
            Some(ran) => {
                let turns = (ran - CHECK_SHOWS).as_secs_f32() / BREATH;
                let breath = 0.5 + 0.5 * (turns * std::f32::consts::TAU).cos();
                k * (BREATH_LOW + (1.0 - BREATH_LOW) * breath)
            }
            None => self.mark.min(k),
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::panel::{RowSpec, SectionSpec, Spec, layout};

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    fn laid(rows: usize, scroll: i32) -> Layout {
        layout(&Spec {
            scale: 1.0,
            width: 520,
            max_height: 400,
            sections: vec![SectionSpec {
                section: Section::Category(0),
                count: rows,
                arrow: 8,
                rows: Some(vec![RowSpec::default(); rows]),
            }],
            footer: Some(30),
            scroll,
            ..Spec::default()
        })
    }

    fn frame<'a>(names: &'a [&'a str], filter: &'a str) -> Frame<'a> {
        Frame {
            rows: names
                .iter()
                .map(|n| (Path::new(*n), FolderState::Synced, None))
                .collect(),
            filter,
            wanted: 0,
            live: true,
        }
    }

    fn draw(m: &mut ListMotion, names: &[&str], filter: &str, now: Instant) -> (Layout, Shown) {
        let mut l = laid(names.len(), 0);
        let shown = m.frame(&mut l, &frame(names, filter), now);
        (l, shown)
    }

    #[test]
    fn at_rest_the_layout_is_left_as_it_is() {
        let t0 = Instant::now();
        let mut m = ListMotion::default();
        for i in 0..2 {
            let (l, shown) = draw(&mut m, &["a", "b"], "", t0 + ms(i));
            assert_eq!(l, laid(2, 0));
            assert!(!shown.moving && shown.lifted.is_empty());
        }
        // Another order: on its way, then exactly there.
        let (l, shown) = draw(&mut m, &["b", "a"], "", t0 + ms(9));
        assert!(l.rows[0].rect.top > l.rows[1].rect.top);
        assert!(shown.moving && shown.settling && shown.lifted.len() == 1);
        let (l, shown) = draw(&mut m, &["b", "a"], "", t0 + ms(900));
        assert_eq!(l, laid(2, 0));
        assert!(!shown.moving);
    }

    #[test]
    fn a_row_gone_takes_the_panel_with_it() {
        let t0 = Instant::now();
        let mut m = ListMotion::default();
        draw(&mut m, &["a", "b", "c"], "", t0);
        let mut last = i32::MAX;
        for i in 0..100 {
            let (l, _) = draw(&mut m, &["b", "c"], "", t0 + ms(i * 5));
            // The rows and the bottom edge keep together.
            assert_eq!(
                l.size.1 - l.rows[1].rect.bottom,
                laid(2, 0).size.1 - laid(2, 0).rows[1].rect.bottom
            );
            assert_eq!(l.footer.unwrap().bottom, l.size.1);
            assert!(l.size.1 <= last);
            last = l.size.1;
        }
        assert_eq!(last, laid(2, 0).size.1);
    }

    #[test]
    fn filtering_keeps_the_panel_as_tall_and_marks_the_first() {
        let t0 = Instant::now();
        let mut m = ListMotion::default();
        draw(&mut m, &["a", "b", "c"], "", t0);
        for i in 0..100 {
            let (l, shown) = draw(&mut m, &["c"], "c", t0 + ms(i * 5));
            assert_eq!(l.size.1, laid(3, 0).size.1);
            assert!(shown.cursor.is_some());
        }
        assert_eq!(m.cursor("c"), Some(&PathBuf::from("c")));
        assert_eq!(m.cursor("ca"), None);
        let (l, _) = draw(&mut m, &["a", "b", "c"], "", t0 + ms(2000));
        assert_eq!(l.size.1, laid(3, 0).size.1);
    }

    #[test]
    fn the_mark_glides_from_row_to_row() {
        let t0 = Instant::now();
        let mut m = ListMotion::default();
        let names = ["a", "b", "c"];
        assert_eq!(m.go(Go::Down), None);
        assert!(draw(&mut m, &names, "", t0).1.cursor.is_none());
        m.go(Go::Down);
        let (l, shown) = draw(&mut m, &names, "", t0);
        assert_eq!(shown.cursor.unwrap().0.top, l.rows[0].band.top);
        m.go(Go::Down);
        let (l, shown) = draw(&mut m, &names, "", t0);
        let top = shown.cursor.unwrap().0.top;
        assert!(top < l.rows[1].band.top && top >= l.rows[0].band.top);
        assert!(shown.settling);
        let (l, shown) = draw(&mut m, &names, "", t0 + ms(500));
        assert_eq!(shown.cursor.unwrap().0.top, l.rows[1].band.top);
        assert!(!shown.moving);
        for _ in 0..5 {
            m.go(Go::Down);
        }
        assert_eq!(m.cursor(""), Some(&PathBuf::from("c")));
    }

    #[test]
    fn a_marked_row_out_of_sight_is_scrolled_to() {
        let names: Vec<String> = (0..40).map(|i| format!("r{i}")).collect();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        let mut m = ListMotion::default();
        draw(&mut m, &names, "", Instant::now());
        let (to, max) = m.go(Go::Up).unwrap();
        assert_eq!((to, max), (laid(40, 0).max_scroll, laid(40, 0).max_scroll));
        assert_eq!(m.go(Go::Down).unwrap().0, max);
        m.cursor = None;
        assert_eq!(m.go(Go::Down).unwrap().0, 0);
    }

    #[test]
    fn a_change_washes_its_row_and_a_long_check_marks_it() {
        let t0 = Instant::now();
        let mut m = ListMotion::default();
        let at = |m: &mut ListMotion, state, since, live, t| {
            let mut l = laid(1, 0);
            let f = Frame {
                rows: vec![(Path::new("a"), state, since)],
                live,
                ..frame(&[], "")
            };
            let shown = m.frame(&mut l, &f, t);
            (shown.rows[0], shown.moving)
        };
        use FolderState::{Behind, Synced};
        // The first sight of it is no change.
        assert_eq!(at(&mut m, Synced, None, true, t0).0.wash, 0.0);
        at(&mut m, Behind, None, true, t0 + ms(10));
        let (row, moving) = at(&mut m, Behind, None, true, t0 + ms(100));
        assert!(row.wash > 0.9 && moving);
        // Held in a flip, and on from there after it.
        assert_eq!(at(&mut m, Behind, None, false, t0 + ms(300)).0, row);
        assert_eq!(at(&mut m, Behind, None, true, t0 + ms(400)), (row, true));
        assert!(!at(&mut m, Behind, None, true, t0 + ms(950)).1);
        // A quick check shows nothing and asks for nothing.
        let t = t0 + ms(1000);
        assert!(!at(&mut m, Behind, Some(t), true, t + ms(299)).1);
        assert!(at(&mut m, Behind, Some(t), true, t + ms(300)).1);
        assert!(at(&mut m, Behind, Some(t), true, t + ms(500)).0.mark > 0.5);
        let (row, moving) = at(&mut m, Behind, None, true, t + ms(520));
        assert!(row.mark > 0.0 && moving);
        let (row, moving) = at(&mut m, Behind, None, true, t + ms(1200));
        assert!(row.mark == 0.0 && !moving);
    }
}
