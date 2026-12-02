//! The chronology: a panel row double-clicked open grows into a strip
//! laid out in time. Its dots glide from their even steps to where their
//! commits were made on a time ruler that every open row shares, so rows
//! opened together line up by time. The wheel zooms the ruler, a drag
//! pans it, and a double click closes the row the same way back.

use super::{PAD, PRELOAD, RepoGraph, STEP, Timelines, progress};
use gpui::Context;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Logical px the time ruler takes above an open row's tree.
pub const RULER: f32 = 18.0;
/// How long a row takes to open into its chronology, or close.
const MORPH: Duration = Duration::from_millis(340);
/// A wheel step's zoom glides over this long.
const ZOOM_GLIDE: Duration = Duration::from_millis(160);
/// One wheel notch zooms by this much.
const ZOOM_STEP: f32 = 1.3;
/// The closest and the farthest the ruler zooms: seconds per px.
const MIN_SPP: f32 = 2.0;
const MAX_SPP: f32 = 86_400.0 * 30.0;
/// Opened alone, a row's newest this many commits fill its strip.
const FIT: usize = 20;

/// A row's opening or closing.
#[derive(Clone, Copy)]
pub(super) struct Chrono {
    open: bool,
    /// Where it set off from, 0 closed to 1 open, along a straight time
    /// line; and when.
    from: f32,
    start: Instant,
    /// How long it takes all the way.
    over: Duration,
}

impl Chrono {
    /// How far open it is at `now` along a straight time line.
    fn linear(&self, now: Instant) -> f32 {
        let d = now.saturating_duration_since(self.start).as_secs_f32() / self.over.as_secs_f32();
        if self.open {
            (self.from + d).min(1.0)
        } else {
            (self.from - d).max(0.0)
        }
    }

    /// How far open it shows at `now`, eased the same both ways, and
    /// whether it is on its way.
    pub(super) fn shown(&self, now: Instant) -> (f32, bool) {
        let l = self.linear(now);
        let moving = if self.open { l < 1.0 } else { l > 0.0 };
        (l * l * (3.0 - 2.0 * l), moving)
    }
}

/// The time ruler every open row shares.
#[derive(Clone, Copy)]
pub(super) struct Ruler {
    /// Seconds per logical px.
    spp: f32,
    /// Px the ruler is panned into the past from `anchor`'s place, PAD in
    /// from the strip's right end.
    pan: f32,
    /// The newest commit's time among the open rows: what sits at the
    /// right end, unpanned.
    anchor: f64,
    /// A zoom or an anchor's change glides: from what, since when.
    glide: Option<(f32, f32, f64, Instant, Duration)>,
}

impl Default for Ruler {
    fn default() -> Self {
        Self {
            spp: 3_600.0,
            pan: 0.0,
            anchor: 0.0,
            glide: None,
        }
    }
}

/// The ruler as drawn at a moment: seconds per px, pan and anchor.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Scale {
    pub spp: f32,
    pub pan: f32,
    pub anchor: f64,
}

impl Scale {
    /// Where `time` sits on a strip whose right end is at `right`.
    pub fn x(&self, right: f32, time: f64) -> f32 {
        right - PAD - ((self.anchor - time) / self.spp as f64) as f32 + self.pan
    }

    /// The time at `x` on a strip whose right end is at `right`.
    pub fn time(&self, right: f32, x: f32) -> f64 {
        self.anchor - (right - PAD + self.pan - x) as f64 * self.spp as f64
    }
}

impl Ruler {
    pub(super) fn shown(&self, now: Instant) -> (Scale, bool) {
        let to = Scale {
            spp: self.spp,
            pan: self.pan,
            anchor: self.anchor,
        };
        let Some((spp, pan, anchor, start, over)) = self.glide else {
            return (to, false);
        };
        let t = progress(start, now, over);
        if t >= 1.0 {
            return (to, false);
        }
        // Zoomed in steps of a ratio: glides evenly in its log.
        let spp = (spp.ln() + (to.spp.ln() - spp.ln()) * t).exp();
        (
            Scale {
                spp,
                pan: pan + (to.pan - pan) * t,
                anchor: anchor + (to.anchor - anchor) * t as f64,
            },
            true,
        )
    }

    fn glide_from(&mut self, now: Instant, over: Duration) {
        let (s, _) = self.shown(now);
        self.glide = Some((s.spp, s.pan, s.anchor, now, over));
    }
}

/// A press on an open row: a drag pans the ruler, a press let go where it
/// went down is a click.
pub(super) struct Press {
    pub path: PathBuf,
    pub x: f32,
    pub pan: f32,
    pub moved: bool,
}

/// Px a press may wander and still be a click.
const SLOP: f32 = 4.0;

/// The newest commit's time in `g`: in date order, among its first rows.
fn newest(g: &RepoGraph) -> Option<i64> {
    g.commits.iter().take(32).map(|c| c.time).max()
}

impl Timelines {
    /// How far `path`'s row is open into its chronology at `now`, and
    /// whether it is on its way.
    pub(super) fn chrono_shown(&self, path: &Path, now: Instant) -> (f32, bool) {
        self.chrono.get(path).map_or((0.0, false), |c| c.shown(now))
    }

    pub(super) fn chrono_moving(&self, now: Instant) -> bool {
        self.chrono.values().any(|c| c.shown(now).1) || self.ruler.shown(now).1
    }

    /// The ruler as it shows now.
    pub(super) fn scale(&self, now: Instant) -> (Scale, bool) {
        self.ruler.shown(now)
    }

    /// Whether `path`'s row is open, or opening.
    pub(super) fn chrono_open(&self, path: &Path) -> bool {
        self.chrono.get(path).is_some_and(|c| c.open)
    }

    /// The newest commit among the open rows.
    fn open_newest(&self) -> Option<i64> {
        self.chrono
            .iter()
            .filter(|(_, c)| c.open)
            .filter_map(|(p, _)| self.slots.get(p)?.graph.as_deref().and_then(newest))
            .max()
    }

    /// Opens `path`'s row into its chronology, or closes it. `width` is
    /// its strip's, logical px: opened alone, its newest commits fill it.
    pub(super) fn toggle_chrono(&mut self, path: &Path, width: f32, cx: &mut Context<Self>) {
        let now = Instant::now();
        self.chrono_width = width;
        let was_alone = !self.chrono.values().any(|c| c.open);
        let open = !self.chrono_open(path);
        let from = self.chrono.get(path).map_or(0.0, |c| c.linear(now));
        self.chrono.insert(
            path.to_path_buf(),
            Chrono {
                open,
                from,
                start: now,
                over: MORPH,
            },
        );
        if open && was_alone {
            // The first open row sets the ruler: its newest commits across
            // its strip, from its newest at the right end.
            if let Some(g) = self.slots.get(path).and_then(|s| s.graph.as_deref())
                && let Some(top) = newest(g)
            {
                let n = g.commits.len().min(FIT);
                let oldest = g.commits[..n].iter().map(|c| c.time).min().unwrap_or(top);
                let room = (width - 2.0 * PAD).max(STEP);
                let span = (top - oldest).max(60) as f32;
                self.ruler = Ruler {
                    spp: (span / room).clamp(MIN_SPP, MAX_SPP),
                    pan: 0.0,
                    anchor: top as f64,
                    glide: None,
                };
            }
        } else if let Some(top) = self.open_newest() {
            // The right end follows the newest open row's newest commit.
            if (top as f64 - self.ruler.anchor).abs() > 0.5 {
                self.ruler.glide_from(now, MORPH);
                self.ruler.anchor = top as f64;
            }
        }
        self.chrono_more(cx);
        self.unhover();
        cx.notify();
    }

    /// Every open row closes, the way a double click closes it, all the
    /// way in `over` at most: true when any was open.
    pub(super) fn close_chrono(&mut self, over: Duration) -> bool {
        let now = Instant::now();
        let mut any = false;
        for c in self.chrono.values_mut().filter(|c| c.open) {
            c.from = c.linear(now);
            c.open = false;
            c.start = now;
            c.over = over.min(MORPH);
            any = true;
        }
        any
    }

    /// Zooms the ruler by `notches` of the wheel (up zooms in). With the
    /// newest commit in view it stays put, else the time under `x` does:
    /// px from the left end of a strip `right` px wide.
    pub(super) fn zoom(&mut self, notches: f32, x: f32, right: f32, cx: &mut Context<Self>) {
        let now = Instant::now();
        self.chrono_width = right;
        let to = (self.ruler.spp / ZOOM_STEP.powf(notches)).clamp(MIN_SPP, MAX_SPP);
        if (to - self.ruler.spp).abs() < f32::EPSILON {
            return;
        }
        let at = Scale {
            spp: self.ruler.spp,
            pan: self.ruler.pan,
            anchor: self.ruler.anchor,
        };
        // The newest sits at `right - PAD + pan`, whatever the zoom.
        let newest = right - PAD + at.pan;
        let pan = if newest <= right {
            at.pan
        } else {
            let time = at.time(right, x);
            let new = Scale { spp: to, ..at };
            // Keep `time` under `x`.
            at.pan + (x - new.x(right, time))
        };
        self.ruler.glide_from(now, ZOOM_GLIDE);
        self.ruler.spp = to;
        self.ruler.pan = pan.max(0.0);
        self.chrono_more(cx);
        self.unhover();
        cx.notify();
    }

    /// Pans the ruler to `pan` px into the past, at once (a drag).
    pub(super) fn pan_to(&mut self, pan: f32, cx: &mut Context<Self>) {
        let now = Instant::now();
        let (shown, gliding) = self.ruler.shown(now);
        if gliding {
            // Whatever glides finishes where it shows now.
            self.ruler.spp = shown.spp;
            self.ruler.anchor = shown.anchor;
            self.ruler.glide = None;
        }
        self.ruler.pan = pan.max(0.0);
        self.chrono_more(cx);
        self.unhover();
        cx.notify();
    }

    /// Pans the ruler by `dx` px into the past, gliding (the wheel).
    pub(super) fn pan_by(&mut self, dx: f32, cx: &mut Context<Self>) {
        let now = Instant::now();
        self.ruler.glide_from(now, ZOOM_GLIDE);
        self.ruler.pan = (self.ruler.pan + dx).max(0.0);
        self.chrono_more(cx);
        self.unhover();
        cx.notify();
    }

    /// Loads older history for open rows whose loaded commits end within
    /// reach of the strip's left end.
    fn chrono_more(&mut self, cx: &mut Context<Self>) {
        let s = Scale {
            spp: self.ruler.spp,
            pan: self.ruler.pan,
            anchor: self.ruler.anchor,
        };
        let width = self.chrono_width;
        let more: Vec<PathBuf> = self
            .chrono
            .iter()
            .filter(|(_, c)| c.open)
            .filter_map(|(p, _)| {
                let g = self.slots.get(p)?.graph.as_deref()?;
                let oldest = g.commits.last()?.time as f64;
                // In strip units: the right end at `width`.
                (!g.end && s.x(width, oldest) > -PRELOAD).then(|| p.clone())
            })
            .collect();
        for p in more {
            self.load_more(&p, cx);
        }
    }

    /// A press on an open row at `x`.
    pub(super) fn chrono_press(&mut self, path: &Path, x: f32) {
        self.chrono_press = Some(Press {
            path: path.to_path_buf(),
            x,
            pan: self.ruler.pan,
            moved: false,
        });
    }

    /// The mouse moved to `x` with the button down: past the slop, the
    /// ruler pans with it. True while a drag goes on.
    pub(super) fn chrono_drag(&mut self, x: f32, cx: &mut Context<Self>) -> bool {
        let Some(press) = &mut self.chrono_press else {
            return false;
        };
        if !press.moved && (x - press.x).abs() < SLOP {
            return false;
        }
        press.moved = true;
        let pan = press.pan + (x - press.x);
        self.pan_to(pan, cx);
        true
    }

    /// The button went up: whether the press was a click (it didn't drag).
    pub(super) fn chrono_release(&mut self) -> Option<bool> {
        self.chrono_press.take().map(|p| !p.moved)
    }

    pub(super) fn chrono_dragging(&self) -> bool {
        self.chrono_press.as_ref().is_some_and(|p| p.moved)
    }
}

/// A tick's step on the ruler, seconds, and how its labels read.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Unit {
    Minutes(i64),
    Hours(i64),
    Days(i64),
    Months(i64),
    Years(i64),
}

/// The finest step whose ticks are at least `min_px` apart at `spp`.
pub(super) fn unit(spp: f32, min_px: f32) -> Unit {
    let secs = spp as f64 * min_px as f64;
    const STEPS: [Unit; 17] = [
        Unit::Minutes(1),
        Unit::Minutes(5),
        Unit::Minutes(15),
        Unit::Minutes(30),
        Unit::Hours(1),
        Unit::Hours(3),
        Unit::Hours(6),
        Unit::Hours(12),
        Unit::Days(1),
        Unit::Days(2),
        Unit::Days(7),
        Unit::Months(1),
        Unit::Months(3),
        Unit::Months(6),
        Unit::Years(1),
        Unit::Years(5),
        Unit::Years(10),
    ];
    STEPS
        .into_iter()
        .find(|u| u.approx_secs() >= secs)
        .unwrap_or(Unit::Years(10))
}

impl Unit {
    fn approx_secs(self) -> f64 {
        match self {
            Unit::Minutes(n) => n as f64 * 60.0,
            Unit::Hours(n) => n as f64 * 3_600.0,
            Unit::Days(n) => n as f64 * 86_400.0,
            Unit::Months(n) => n as f64 * 30.44 * 86_400.0,
            Unit::Years(n) => n as f64 * 365.25 * 86_400.0,
        }
    }
}

/// Days from 1970-01-01 to `y-m-d` (Howard Hinnant's days_from_civil).
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// `(y, m, d)` of day `days` from 1970-01-01.
fn civil(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// The ticks of `unit` from `from` to `to` (Unix seconds, local time
/// `offset` seconds ahead of UTC): each one's time and its label.
pub(super) fn ticks(unit: Unit, from: f64, to: f64, offset: i64) -> Vec<(i64, String)> {
    let mut out = Vec::new();
    let (from, to) = (from.floor() as i64 + offset, to.ceil() as i64 + offset);
    let label_day = |t: i64| {
        let (_, m, d) = civil(t.div_euclid(86_400));
        format!("{} {d}", MONTHS[(m - 1) as usize])
    };
    match unit {
        Unit::Minutes(_) | Unit::Hours(_) | Unit::Days(_) => {
            let step = unit.approx_secs() as i64;
            // Days and weeks from midnight; a week from a Monday.
            let base = match unit {
                Unit::Days(7) => 4 * 86_400,
                _ => 0,
            };
            let mut t = (from - base).div_euclid(step) * step + base;
            while t <= to && out.len() < 400 {
                if t >= from {
                    let secs = t.rem_euclid(86_400);
                    let label = if secs == 0 {
                        label_day(t)
                    } else {
                        format!("{:02}:{:02}", secs / 3_600, secs % 3_600 / 60)
                    };
                    out.push((t - offset, label));
                }
                t += step;
            }
        }
        Unit::Months(n) | Unit::Years(n) => {
            let months = if let Unit::Years(_) = unit { n * 12 } else { n };
            let (y0, m0, _) = civil(from.div_euclid(86_400));
            let mut k = (y0 * 12 + m0 - 1).div_euclid(months) * months;
            loop {
                let (y, m) = (k.div_euclid(12), k.rem_euclid(12) + 1);
                let t = days_from_civil(y, m, 1) * 86_400;
                if t > to || out.len() >= 400 {
                    break;
                }
                if t >= from {
                    let label = if m == 1 {
                        y.to_string()
                    } else {
                        MONTHS[(m - 1) as usize].to_string()
                    };
                    out.push((t - offset, label));
                }
                k += months;
            }
        }
    }
    out
}

/// Seconds local time is ahead of UTC now.
#[cfg(windows)]
pub(super) fn local_offset() -> i64 {
    use windows_sys::Win32::System::SystemInformation::{GetLocalTime, GetSystemTime};
    let mut l = unsafe { std::mem::zeroed() };
    let mut u = unsafe { std::mem::zeroed() };
    unsafe {
        GetLocalTime(&mut l);
        GetSystemTime(&mut u);
    }
    let secs = |t: &windows_sys::Win32::Foundation::SYSTEMTIME| {
        days_from_civil(t.wYear as i64, t.wMonth as i64, t.wDay as i64) * 86_400
            + t.wHour as i64 * 3_600
            + t.wMinute as i64 * 60
    };
    // To the quarter hour, which every zone keeps to.
    ((secs(&l) - secs(&u)) as f64 / 900.0).round() as i64 * 900
}

#[cfg(not(windows))]
pub(super) fn local_offset() -> i64 {
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn civil_round_trips() {
        for days in [-1000, 0, 1, 59, 365, 10_957, 20_000, 20_789] {
            let (y, m, d) = civil(days);
            assert_eq!(days_from_civil(y, m, d), days);
        }
        assert_eq!(civil(0), (1970, 1, 1));
    }

    #[test]
    fn scale_maps_time_both_ways() {
        let s = Scale {
            spp: 60.0,
            pan: 30.0,
            anchor: 1_000_000.0,
        };
        let x = s.x(400.0, 994_000.0);
        assert!((s.time(400.0, x) - 994_000.0).abs() < 1e-3);
        assert!((s.x(400.0, 1_000_000.0) - (400.0 - PAD + 30.0)).abs() < 1e-3);
    }

    #[test]
    fn units_grow_with_zoom() {
        assert_eq!(unit(1.0, 60.0), Unit::Minutes(1));
        assert_eq!(unit(60.0, 60.0), Unit::Hours(1));
        assert_eq!(unit(86_400.0, 60.0), Unit::Months(3));
    }

    #[test]
    fn day_ticks_land_on_local_midnight() {
        // 2026-12-01 00:00 UTC, an hour ahead.
        let t0 = days_from_civil(2026, 12, 1) * 86_400;
        let ticks = ticks(Unit::Days(1), t0 as f64, (t0 + 2 * 86_400) as f64, 3_600);
        assert_eq!(ticks[0], (t0 + 86_400 - 3_600, "Dec 2".to_string()));
    }

    #[test]
    fn month_ticks_say_the_year_in_january() {
        let t0 = days_from_civil(2025, 11, 15) * 86_400;
        let t1 = days_from_civil(2026, 2, 15) * 86_400;
        let labels: Vec<String> = ticks(Unit::Months(1), t0 as f64, t1 as f64, 0)
            .into_iter()
            .map(|(_, l)| l)
            .collect();
        assert_eq!(labels, ["Dec", "2026", "Feb"]);
    }
}
