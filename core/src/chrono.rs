//! The time maths of the chronology, which the PC's panel rows and its
//! table's columns share, as the phone may: the calendar (in local time,
//! given its offset from UTC), the ruler's ticks and their words, the
//! side by side levels, where a zoom settles, and where each commit of a
//! column goes when it is laid out in time.

use crate::commits::Commit;

/// How the strip lays its commits out side by side: each commit in its
/// own slot, a card wide, or each minute, hour, day, week, month or year
/// in one,
/// its commits stacked there.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Level {
    Each,
    Minute,
    Hour,
    Day,
    Week,
    Month,
    Year,
}

impl Level {
    pub const ALL: [Level; 7] = [
        Level::Each,
        Level::Minute,
        Level::Hour,
        Level::Day,
        Level::Week,
        Level::Month,
        Level::Year,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Level::Each => "each",
            Level::Minute => "minute",
            Level::Hour => "hour",
            Level::Day => "day",
            Level::Week => "week",
            Level::Month => "month",
            Level::Year => "year",
        }
    }

    /// The next finer level, which a zoom in goes to.
    pub fn finer(self) -> Option<Level> {
        let i = Level::ALL.iter().position(|&l| l == self)?;
        i.checked_sub(1).map(|i| Level::ALL[i])
    }

    /// The next coarser level, which a zoom out goes to.
    pub fn coarser(self) -> Option<Level> {
        let i = Level::ALL.iter().position(|&l| l == self)?;
        Level::ALL.get(i + 1).copied()
    }

    /// Where the slot holding `time` starts (local time `offset` seconds
    /// ahead of UTC): for `Each`, the commit's own moment.
    pub fn start(self, time: f64, offset: i64) -> f64 {
        let local = time.floor() as i64 + offset;
        let days = local.div_euclid(86_400);
        let day = match self {
            Level::Each => return time,
            Level::Minute => return (local.div_euclid(60) * 60 - offset) as f64,
            Level::Hour => return (local.div_euclid(3_600) * 3_600 - offset) as f64,
            Level::Day => days,
            Level::Week => days - ((weekday(days) + 6) % 7) as i64,
            Level::Month => {
                let (y, m, _) = civil(days);
                days_from_civil(y, m, 1)
            }
            Level::Year => {
                let (y, _, _) = civil(days);
                days_from_civil(y, 1, 1)
            }
        };
        (day * 86_400 - offset) as f64
    }

    /// [`Level::start`] where clocks change over the year: `offset_at`
    /// says how many seconds local time was ahead of UTC at a moment. A
    /// month the clocks change in still starts at its own midnight.
    pub fn start_local(self, time: f64, offset_at: impl Fn(f64) -> i64) -> f64 {
        if self == Level::Each {
            return time;
        }
        let offset = offset_at(time);
        let start = self.start(time, offset);
        start + (offset - offset_at(start)) as f64
    }
}

/// What a slot of `level` starting at `start` (local time `offset`
/// seconds ahead of UTC) says on the ruler, and the span around it the
/// ruler's coarse tier marks: its key, and what it says.
pub fn slot_words(level: Level, start: f64, offset: i64) -> (String, i64, String) {
    let local = start.floor() as i64 + offset;
    let days = local.div_euclid(86_400);
    let (y, m, d) = civil(days);
    let mon = MONTHS[(m - 1) as usize];
    let secs = local.rem_euclid(86_400);
    match level {
        Level::Each => (
            format!(
                "{:02}:{:02}:{:02}",
                secs / 3_600,
                secs % 3_600 / 60,
                secs % 60
            ),
            days,
            format!("{} {mon} {d}, {y}", DAYS[weekday(days)]),
        ),
        Level::Minute => (
            format!("{:02}:{:02}", secs / 3_600, secs % 3_600 / 60),
            days,
            format!("{} {mon} {d}, {y}", DAYS[weekday(days)]),
        ),
        Level::Hour => (
            format!("{:02}:00", secs / 3_600),
            days,
            format!("{} {mon} {d}, {y}", DAYS[weekday(days)]),
        ),
        Level::Day => (
            format!("{} {d}", DAYS[weekday(days)]),
            y * 12 + m,
            format!("{mon} {y}"),
        ),
        Level::Week => (format!("{mon} {d}"), y * 12 + m, format!("{mon} {y}")),
        Level::Month => (mon.to_string(), y, y.to_string()),
        Level::Year => (y.to_string(), 0, String::new()),
    }
}

/// Spans the zoom settles on, seconds: the strip showing a day, a week or
/// a year.
pub const SNAPS: [f32; 3] = [86_400.0, 7.0 * 86_400.0, 365.25 * 86_400.0];
/// How near a snap a zoom has to land to settle on it, as a ratio.
pub const SNAP_NEAR: f32 = 1.15;

/// Where a zoom from `from` to `to` seconds per px settles, on a strip
/// whose ruler shows `room` px: on a day, a week or a year across it when
/// it passes one or lands near one, unless it starts there (the next
/// step goes on past it).
pub fn snap(from: f32, to: f32, room: f32) -> f32 {
    let (lo, hi) = (from.min(to), from.max(to));
    SNAPS
        .iter()
        .map(|span| span / room)
        .filter(|&at| (from / at).ln().abs() > 1e-3)
        .filter(|&at| (lo..=hi).contains(&at) || (to / at).ln().abs() < SNAP_NEAR.ln())
        .min_by(|a, b| (to / a).ln().abs().total_cmp(&(to / b).ln().abs()))
        .unwrap_or(to)
}

/// A tick's step on the ruler, seconds, and how its labels read.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Unit {
    Seconds(i64),
    Minutes(i64),
    Hours(i64),
    Days(i64),
    Months(i64),
    Years(i64),
}

/// The finest step whose ticks are at least `min_px` apart at `spp`.
pub fn unit(spp: f32, min_px: f32) -> Unit {
    let secs = spp as f64 * min_px as f64;
    const STEPS: [Unit; 21] = [
        Unit::Seconds(1),
        Unit::Seconds(5),
        Unit::Seconds(15),
        Unit::Seconds(30),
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
    pub fn approx_secs(self) -> f64 {
        match self {
            Unit::Seconds(n) => n as f64,
            Unit::Minutes(n) => n as f64 * 60.0,
            Unit::Hours(n) => n as f64 * 3_600.0,
            Unit::Days(n) => n as f64 * 86_400.0,
            Unit::Months(n) => n as f64 * 30.44 * 86_400.0,
            Unit::Years(n) => n as f64 * 365.25 * 86_400.0,
        }
    }
}

/// Days from 1970-01-01 to `y-m-d` (Howard Hinnant's days_from_civil).
pub fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// `(y, m, d)` of day `days` from 1970-01-01.
pub fn civil(days: i64) -> (i64, i64, i64) {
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

pub const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// The ticks of `unit` from `from` to `to` (Unix seconds, local time
/// `offset` seconds ahead of UTC): each one's time and its label.
pub fn ticks(unit: Unit, from: f64, to: f64, offset: i64) -> Vec<(i64, String)> {
    let mut out = Vec::new();
    let (from, to) = (from.floor() as i64 + offset, to.ceil() as i64 + offset);
    let label_day = |t: i64| {
        let (_, m, d) = civil(t.div_euclid(86_400));
        format!("{} {d}", MONTHS[(m - 1) as usize])
    };
    match unit {
        Unit::Seconds(_) | Unit::Minutes(_) | Unit::Hours(_) | Unit::Days(_) => {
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
                    } else if secs % 60 != 0 {
                        format!(
                            "{:02}:{:02}:{:02}",
                            secs / 3_600,
                            secs % 3_600 / 60,
                            secs % 60
                        )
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

/// Ticks on the ruler: each one's time and its label.
pub type Ticks = Vec<(i64, String)>;

pub const DAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];

/// The weekday of local day `days` from 1970-01-01, 0 for Sunday.
pub fn weekday(days: i64) -> usize {
    (days + 4).rem_euclid(7) as usize
}

/// The ruler's two tiers for fine ticks of `unit` from `from` to `to`
/// (Unix seconds, local time `offset` seconds ahead of UTC): the fine
/// ticks, labelled within the coarse ones, and the coarse ones (each
/// day, month or year), with the one the view starts inside first.
pub fn tiers(unit: Unit, from: f64, to: f64, offset: i64) -> (Ticks, Ticks) {
    let fine = ticks(unit, from, to, offset)
        .into_iter()
        .map(|(t, _)| {
            let local = t + offset;
            let (y, m, d) = civil(local.div_euclid(86_400));
            let label = match unit {
                Unit::Seconds(_) => {
                    let secs = local.rem_euclid(86_400);
                    format!(
                        "{:02}:{:02}:{:02}",
                        secs / 3_600,
                        secs % 3_600 / 60,
                        secs % 60
                    )
                }
                Unit::Minutes(_) | Unit::Hours(_) => {
                    let secs = local.rem_euclid(86_400);
                    format!("{:02}:{:02}", secs / 3_600, secs % 3_600 / 60)
                }
                Unit::Days(_) => d.to_string(),
                Unit::Months(_) => MONTHS[(m - 1) as usize].to_string(),
                Unit::Years(_) => y.to_string(),
            };
            (t, label)
        })
        .collect();
    let coarse = match unit {
        Unit::Seconds(_) | Unit::Minutes(_) | Unit::Hours(_) => Unit::Days(1),
        Unit::Days(_) => Unit::Months(1),
        Unit::Months(_) => Unit::Years(1),
        Unit::Years(_) => return (fine, Vec::new()),
    };
    let coarse = ticks(coarse, from - coarse.approx_secs() * 1.1, to, offset)
        .into_iter()
        .map(|(t, _)| {
            let local = t + offset;
            let days = local.div_euclid(86_400);
            let (y, m, d) = civil(days);
            let label = match unit {
                Unit::Seconds(_) | Unit::Minutes(_) | Unit::Hours(_) => format!(
                    "{} {} {d}, {y}",
                    DAYS[weekday(days)],
                    MONTHS[(m - 1) as usize]
                ),
                Unit::Days(_) => format!("{} {y}", MONTHS[(m - 1) as usize]),
                _ => y.to_string(),
            };
            (t, label)
        })
        .collect();
    (fine, coarse)
}

/// The span from `from` to `to` (Unix seconds, local time `offset`
/// seconds ahead of UTC) in words: "Mar 12 – Jun 3, 2026".
pub fn span_words(from: f64, to: f64, offset: i64) -> String {
    let day = |t: f64| civil((t.floor() as i64 + offset).div_euclid(86_400));
    let ((y0, m0, d0), (y1, m1, d1)) = (day(from), day(to));
    let (a, b) = (MONTHS[(m0 - 1) as usize], MONTHS[(m1 - 1) as usize]);
    if (y0, m0, d0) == (y1, m1, d1) {
        format!("{a} {d0}, {y0}")
    } else if y0 == y1 {
        format!("{a} {d0} – {b} {d1}, {y1}")
    } else {
        format!("{a} {d0}, {y0} – {b} {d1}, {y1}")
    }
}

/// What one fine tick of `unit` is, in words.
pub fn unit_words(unit: Unit) -> String {
    let n = |n: i64, one: &str, many: &str| {
        if n == 1 {
            one.to_string()
        } else {
            format!("{n} {many}")
        }
    };
    match unit {
        Unit::Seconds(k) => n(k, "second", "seconds"),
        Unit::Minutes(k) => n(k, "minute", "minutes"),
        Unit::Hours(k) => n(k, "hour", "hours"),
        Unit::Days(7) => "week".to_string(),
        Unit::Days(k) => n(k, "day", "days"),
        Unit::Months(k) => n(k, "month", "months"),
        Unit::Years(k) => n(k, "year", "years"),
    }
}
/// When the commit at `row` of `commits` (newest first) was made, to the second, and placed
/// within its second: commits made in the same second share it evenly,
/// in their order (the oldest first), so a zoom into the second parts
/// them.
pub fn moment(commits: &[Commit], row: usize) -> f64 {
    let Some(c) = commits.get(row) else {
        return 0.0;
    };
    let same = |r: &usize| commits[*r].time == c.time;
    // Newer rows come first.
    let newer = (0..row).rev().take_while(same).count();
    let older = (row + 1..commits.len()).take_while(same).count();
    let n = newer + older + 1;
    c.time as f64 + older as f64 / n as f64
}

/// Where each commit of a column goes laid out in time: `place` gives the
/// y of a moment, and each row's y is kept at or below the one above it,
/// so a commit dated before its parent (a clock off, a rebase) never
/// draws its tree back up. Rows that land on one another share a y.
pub fn column_ys(commits: &[Commit], place: impl Fn(f64) -> f32) -> Vec<f32> {
    let mut out: Vec<f32> = Vec::with_capacity(commits.len());
    for row in 0..commits.len() {
        let y = place(moment(commits, row));
        let y = out.last().map_or(y, |&above| y.max(above));
        out.push(y);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slots_start_at_midnight_across_a_clock_change() {
        // Clocks go back an hour on 25 October 2026, 01:00 UTC.
        let change = (days_from_civil(2026, 10, 25) * 86_400 + 3_600) as f64;
        let offset = |t: f64| if t < change { 7_200 } else { 3_600 };
        let october = (days_from_civil(2026, 10, 1) * 86_400 - 7_200) as f64;
        let day = 86_400.0;
        for t in [change - 5.0 * day, change + 2.0 * day] {
            assert_eq!(Level::Month.start_local(t, offset), october);
        }
        let today = (days_from_civil(2026, 10, 25) * 86_400 - 7_200) as f64;
        assert_eq!(Level::Day.start_local(change + 3_600.0, offset), today);
        assert_eq!(Level::Hour.start_local(change + 60.0, offset), change);
    }

    #[test]
    fn ruler_tiers() {
        // 2025-12-02 12:00 UTC, an hour ahead locally.
        let t = 1_764_676_800.0;
        let (fine, coarse) = tiers(Unit::Days(1), t - 10.0 * 86_400.0, t, 3_600);
        assert_eq!(fine[0].1, "23");
        assert_eq!(coarse.last().unwrap().1, "Dec 2025");
        let (_, coarse) = tiers(Unit::Hours(3), t - 86_400.0, t, 3_600);
        assert_eq!(coarse.last().unwrap().1, "Tue Dec 2, 2025");
        assert_eq!(
            span_words(t - 4.0 * 86_400.0, t, 3_600),
            "Nov 28 – Dec 2, 2025"
        );
        assert_eq!(unit_words(Unit::Days(7)), "week");
    }

    #[test]
    fn zoom_settles_on_a_day_then_goes_on_past_it() {
        let room = 300.0;
        let day = 86_400.0 / room;
        // Zooming out across a day stops on it.
        assert_eq!(snap(day / 1.5, day * 1.2, room), day);
        // Landing near one settles on it.
        assert_eq!(snap(day * 1.4, day * 1.1, room), day);
        // From it, the next step leaves it.
        assert_eq!(snap(day, day * 1.3, room), day * 1.3);
        // Far from any, nothing changes.
        assert_eq!(snap(day * 2.0, day * 2.6, room), day * 2.6);
    }

    #[test]
    fn civil_round_trips() {
        for days in [-1000, 0, 1, 59, 365, 10_957, 20_000, 20_789] {
            let (y, m, d) = civil(days);
            assert_eq!(days_from_civil(y, m, d), days);
        }
        assert_eq!(civil(0), (1970, 1, 1));
    }

    #[test]
    fn levels_step_finer_and_coarser_and_hours_start_on_the_hour() {
        assert_eq!(Level::Day.finer(), Some(Level::Hour));
        assert_eq!(Level::Hour.finer(), Some(Level::Minute));
        assert_eq!(Level::Minute.finer(), Some(Level::Each));
        assert_eq!(Level::Each.finer(), None);
        assert_eq!(Level::Each.coarser(), Some(Level::Minute));
        assert_eq!(Level::Year.coarser(), None);
        let t = (days_from_civil(2025, 12, 3) * 86_400 + 14 * 3_600 + 1_234) as f64;
        assert_eq!(Level::Hour.start(t, 0), t - 1_234.0);
        // Half an hour ahead, 14:50 local: its hour began at 13:30 UTC.
        assert_eq!(Level::Hour.start(t, 1_800), t - 1_234.0 - 1_800.0);
        assert_eq!(slot_words(Level::Hour, t - 1_234.0, 0).0, "14:00");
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

    #[test]
    fn column_ys_run_down_in_time_and_never_back_up() {
        let c = |time: i64| Commit {
            time,
            ..Commit::default()
        };
        // Newest first; the third is dated after the second.
        let commits = [c(100), c(50), c(60), c(10), c(10)];
        let ys = column_ys(&commits, |t| (100.0 - t) as f32);
        assert_eq!(ys[0], 0.0);
        assert_eq!(ys[1], 50.0);
        assert_eq!(ys[2], 50.0);
        // Two in one second share it evenly, the older lower.
        assert!(ys[3] < ys[4] && ys[4] - ys[3] < 1.0);
    }
}
