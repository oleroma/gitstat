package gitstat.core

import kotlin.math.abs
import kotlin.math.ceil
import kotlin.math.floor
import kotlin.math.ln
import kotlin.math.roundToLong

/*
 * The chronology's arithmetic, a port of the PC's src/timeline/chrono.rs: a row opened into
 * its chronology lays its commits out on a time ruler every open row shares. Sizes are px;
 * times are Unix seconds, as doubles (a commit's moment parts commits of the same second).
 */

/**
 * How the strip lays its commits out past the deepest zoom: each commit in its own slot, a
 * card wide, or each day, week, month or year in one, its commits stacked there.
 */
enum class Level(val label: String) {
    EACH("each"),
    HOUR("hour"),
    DAY("day"),
    WEEK("week"),
    MONTH("month"),
    YEAR("year");

    /** The next finer level, which a zoom in goes to. */
    fun finer(): Level? = when (this) {
        EACH -> null
        HOUR -> EACH
        DAY -> HOUR
        WEEK -> DAY
        MONTH -> WEEK
        YEAR -> MONTH
    }

    /** The next coarser level, which a zoom out goes to. */
    fun coarser(): Level? = when (this) {
        EACH -> HOUR
        HOUR -> DAY
        DAY -> WEEK
        WEEK -> MONTH
        MONTH -> YEAR
        YEAR -> null
    }

    /** Where the slot holding [time] starts (local time [offset] seconds ahead of UTC): for [EACH], the commit's own moment. */
    fun start(time: Double, offset: Long): Double {
        if (this == EACH) return time
        val local = floor(time).toLong() + offset
        if (this == HOUR) return (Math.floorDiv(local, 3_600L) * 3_600 - offset).toDouble()
        val days = Math.floorDiv(local, 86_400L)
        val day = when (this) {
            DAY -> days
            WEEK -> days - ((weekday(days) + 6) % 7)
            MONTH -> civil(days).let { (y, m, _) -> daysFromCivil(y, m, 1) }
            else -> civil(days).let { (y, _, _) -> daysFromCivil(y, 1, 1) }
        }
        return (day * 86_400 - offset).toDouble()
    }
}

/** The slots of a strip laid out past the deepest zoom: where each starts, oldest first. */
data class Slots(val level: Level, val starts: List<Double>) {
    /** The slot [time] falls in. */
    fun index(time: Double): Int {
        // The first start past it, less one.
        var lo = 0
        var hi = starts.size
        while (lo < hi) {
            val mid = (lo + hi) ushr 1
            if (starts[mid] <= time) lo = mid + 1 else hi = mid
        }
        return (lo - 1).coerceAtLeast(0)
    }

    companion object {
        /** The slots at [level] of the commits made at [moments]. */
        fun of(level: Level, moments: Iterable<Double>, offset: Long): Slots =
            Slots(level, moments.map { level.start(it, offset) }.distinct().sorted())
    }
}

/** The layout a change of layout leaves: its slots (null: in time), its pan, and how far the change has come. */
data class Was(val slots: Slots?, val pan: Double, val e: Float)

/**
 * The ruler as drawn at a moment: seconds per px, px panned into the past, and the time that
 * sits [pad] px in from the strip's right end unpanned; laid out in [slots] instead (each
 * [slot] px wide), and the layout it is changing from.
 */
data class Scale(
    val spp: Double,
    val pan: Double,
    val anchor: Double,
    val pad: Float,
    val slot: Float,
    val slots: Slots? = null,
    val was: Was? = null,
) {
    private fun lay(slots: Slots?, pan: Double, right: Float, time: Double): Float {
        if (slots == null) {
            val end = (right - pad).toDouble() + pan
            return (end - (anchor - time) / spp).toFloat()
        }
        // The newest slot's card ends at the strip's end, so no card is pushed into its
        // neighbour's place.
        val end = (right - slot / 2f).toDouble() + pan
        val n = slots.starts.size
        val i = slots.index(time)
        return (end - slot.toDouble() * (n - 1 - i).coerceAtLeast(0)).toFloat()
    }

    /** Where [time] sits on a strip whose right end is at [right]: on the way between two layouts, between where each puts it. */
    fun x(right: Float, time: Double): Float {
        val to = lay(slots, pan, right, time)
        val w = was ?: return to
        if (w.e >= 1f) return to
        val from = lay(w.slots, w.pan, right, time)
        return from + (to - from) * w.e
    }

    /** The time at [x] on a strip whose right end is at [right]: in slots, where the slot there starts. */
    fun time(right: Float, x: Float): Double {
        val s = slots ?: return anchor - ((right - pad - x).toDouble() + pan) * spp
        if (s.starts.isEmpty()) return anchor
        val back = (right - slot / 2f - x).toDouble() + pan
        val n = s.starts.size.toDouble()
        val i = ((n - 1) - Math.round(back / slot).toDouble()).coerceIn(0.0, n - 1)
        return s.starts[i.toInt()]
    }

    /** How far it is laid out in slots: 0 in time, 1 in slots. */
    fun slotted(): Float {
        val to = if (slots != null) 1f else 0f
        val w = was ?: return to
        if (w.e >= 1f) return to
        val from = if (w.slots != null) 1f else 0f
        return from + (to - from) * w.e
    }
}

/**
 * When the commit at [row] of [commits] (newest first) was made, placed within its second:
 * commits made in the same second share it evenly, the oldest first, so a zoom into the second
 * parts them.
 */
fun moment(commits: List<Commit>, row: Int): Double {
    val c = commits.getOrNull(row) ?: return 0.0
    var newer = 0
    var r = row - 1
    while (r >= 0 && commits[r].time == c.time) { newer++; r-- }
    var older = 0
    r = row + 1
    while (r < commits.size && commits[r].time == c.time) { older++; r++ }
    val n = newer + older + 1
    return c.time + older.toDouble() / n
}

/** Spans the zoom settles on, seconds: the strip showing a day, a week or a year. */
private val SNAPS = doubleArrayOf(86_400.0, 7 * 86_400.0, 365.25 * 86_400.0)

/** How near a snap a zoom has to land to settle on it, as a ratio. */
private const val SNAP_NEAR = 1.15

/**
 * Where a zoom from [from] to [to] seconds per px settles, on a strip whose ruler shows [room]
 * px: on a day, a week or a year across it when it passes one or lands near one, unless it
 * starts there (the next step goes on past it).
 */
fun snap(from: Double, to: Double, room: Float): Double {
    val lo = minOf(from, to)
    val hi = maxOf(from, to)
    return SNAPS.map { it / room }
        .filter { abs(ln(from / it)) > 1e-3 }
        .filter { it in lo..hi || abs(ln(to / it)) < ln(SNAP_NEAR) }
        .minByOrNull { abs(ln(to / it)) } ?: to
}

/** Where a pinch let go at [spp] seconds per px settles: on a day, a week or a year across [room] px when near one. */
fun settle(spp: Double, room: Float): Double =
    SNAPS.map { it / room }.filter { abs(ln(spp / it)) < ln(SNAP_NEAR) }.minByOrNull { abs(ln(spp / it)) } ?: spp

/**
 * A card under an open row's tree: the commits it holds, newest first (more than one, it is a
 * stack), and where it is, px from the strip's left end: its left edge, and where its stems
 * meet its top.
 */
data class Group(val rows: List<Int>, val left: Float, val attach: Float)

/** Card sizes for [groups]: its width, the gap between two cards, and the room a stack's plates take on its right. */
data class Cards(val width: Float, val gap: Float, val plates: Float, val inset: Float)

/**
 * Lays the cards out along a strip [width] px wide, from the commits' dots (row, x): from the
 * newest, each card centred under its dot (kept inside the strip while its dot is), and every
 * older commit whose card would run into it stacked behind it. Zoomed in, the dots spread and
 * stacks come apart.
 */
fun groups(dots: List<Pair<Int, Float>>, width: Float, c: Cards): List<Group> {
    val sorted = dots.filter { it.second > -c.width && it.second < width + c.width }
        .sortedWith(compareByDescending<Pair<Int, Float>> { it.second }.thenBy { it.first })
    val out = mutableListOf<Group>()
    val rows = mutableListOf<MutableList<Int>>()
    for ((row, x) in sorted) {
        val last = out.lastOrNull()
        // Its own card, centred under it, would reach this one's.
        if (last != null && x + c.width / 2 + c.gap > last.left) {
            rows.last() += row
            continue
        }
        var left = x - c.width / 2
        if (x in 0f..width && width >= c.width) left = left.coerceIn(0f, width - c.width)
        if (last != null) left = minOf(left, last.left - c.gap - c.width)
        val attach = x.coerceIn(left + c.inset, maxOf(left + c.inset, left + c.width - c.plates - c.inset))
        out += Group(emptyList(), left, attach)
        rows += mutableListOf(row)
    }
    return out.mapIndexed { i, g -> g.copy(rows = rows[i]) }
}

/**
 * The cards along a strip laid out in slots: one for each slot, holding exactly the commits in
 * it (a commit, or a day's, week's, month's or year's), never merged with a neighbour's however
 * near.
 */
fun slotGroups(dots: List<Pair<Int, Float>>, width: Float, c: Cards): List<Group> {
    val sorted = dots.filter { it.second > -c.width && it.second < width + c.width }
        .sortedWith(compareByDescending<Pair<Int, Float>> { it.second }.thenBy { it.first })
    val out = mutableListOf<Group>()
    val rows = mutableListOf<MutableList<Int>>()
    for ((row, x) in sorted) {
        val last = out.lastOrNull()
        if (last != null && abs(last.attach - x) < 1f) {
            rows.last() += row
            continue
        }
        out += Group(emptyList(), x - c.width / 2, x)
        rows += mutableListOf(row)
    }
    return out.mapIndexed { i, g -> g.copy(rows = rows[i]) }
}

/** A tick's step on the ruler: [n] seconds, minutes, hours, days, months or years. */
data class Unit(val kind: Kind, val n: Long) {
    enum class Kind { SECONDS, MINUTES, HOURS, DAYS, MONTHS, YEARS }

    fun approxSecs(): Double = n * when (kind) {
        Kind.SECONDS -> 1.0
        Kind.MINUTES -> 60.0
        Kind.HOURS -> 3_600.0
        Kind.DAYS -> 86_400.0
        Kind.MONTHS -> 30.44 * 86_400.0
        Kind.YEARS -> 365.25 * 86_400.0
    }

    /** What one tick is, in words. */
    fun words(): String {
        fun w(one: String, many: String) = if (n == 1L) one else "$n $many"
        return when (kind) {
            Kind.SECONDS -> w("second", "seconds")
            Kind.MINUTES -> w("minute", "minutes")
            Kind.HOURS -> w("hour", "hours")
            Kind.DAYS -> if (n == 7L) "week" else w("day", "days")
            Kind.MONTHS -> w("month", "months")
            Kind.YEARS -> w("year", "years")
        }
    }

    companion object {
        private val STEPS = listOf(
            Unit(Kind.SECONDS, 1), Unit(Kind.SECONDS, 5), Unit(Kind.SECONDS, 15), Unit(Kind.SECONDS, 30),
            Unit(Kind.MINUTES, 1), Unit(Kind.MINUTES, 5), Unit(Kind.MINUTES, 15), Unit(Kind.MINUTES, 30),
            Unit(Kind.HOURS, 1), Unit(Kind.HOURS, 3), Unit(Kind.HOURS, 6), Unit(Kind.HOURS, 12),
            Unit(Kind.DAYS, 1), Unit(Kind.DAYS, 2), Unit(Kind.DAYS, 7),
            Unit(Kind.MONTHS, 1), Unit(Kind.MONTHS, 3), Unit(Kind.MONTHS, 6),
            Unit(Kind.YEARS, 1), Unit(Kind.YEARS, 5), Unit(Kind.YEARS, 10),
        )

        /** The finest step whose ticks are at least [minPx] apart at [spp]. */
        fun of(spp: Double, minPx: Float): Unit {
            val secs = spp * minPx
            return STEPS.firstOrNull { it.approxSecs() >= secs } ?: STEPS.last()
        }
    }
}

/** Ticks on the ruler: each one's time and its label. */
typealias Ticks = List<Pair<Long, String>>

private val MONTHS = listOf("Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec")
private val DAYS = listOf("Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat")

/** Days from 1970-01-01 to y-m-d (Howard Hinnant's days_from_civil). */
fun daysFromCivil(y0: Long, m: Long, d: Long): Long {
    val y = if (m <= 2) y0 - 1 else y0
    val era = Math.floorDiv(y, 400L)
    val yoe = y - era * 400
    val mp = (m + 9) % 12
    val doy = (153 * mp + 2) / 5 + d - 1
    val doe = yoe * 365 + yoe / 4 - yoe / 100 + doy
    return era * 146_097 + doe - 719_468
}

/** (y, m, d) of day [days] from 1970-01-01. */
fun civil(days: Long): Triple<Long, Long, Long> {
    val z = days + 719_468
    val era = Math.floorDiv(z, 146_097L)
    val doe = Math.floorMod(z, 146_097L)
    val yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365
    val doy = doe - (365 * yoe + yoe / 4 - yoe / 100)
    val mp = (5 * doy + 2) / 153
    val d = doy - (153 * mp + 2) / 5 + 1
    val m = if (mp < 10) mp + 3 else mp - 9
    return Triple(yoe + era * 400 + if (m <= 2) 1 else 0, m, d)
}

/** The weekday of local day [days] from 1970-01-01, 0 for Sunday. */
fun weekday(days: Long): Int = Math.floorMod(days + 4, 7L).toInt()

private fun clock(secs: Long, seconds: Boolean): String {
    val h = secs / 3_600
    val m = secs % 3_600 / 60
    val s = secs % 60
    return if (seconds) "%02d:%02d:%02d".format(h, m, s) else "%02d:%02d".format(h, m)
}

/** The ticks of [unit] from [from] to [to] (local time [offset] seconds ahead of UTC): each one's time and its label. */
fun ticks(unit: Unit, from: Double, to: Double, offset: Long): Ticks {
    val lo = floor(from).toLong() + offset
    val hi = ceil(to).toLong() + offset
    return when (unit.kind) {
        Unit.Kind.MONTHS, Unit.Kind.YEARS -> monthTicks(unit, lo, hi, offset)
        else -> stepTicks(unit, lo, hi, offset)
    }
}

/** [ticks] of months or years, from local [lo] to [hi]: on the first of a month. */
private fun monthTicks(unit: Unit, lo: Long, hi: Long, offset: Long): Ticks {
    val out = mutableListOf<Pair<Long, String>>()
    val months = if (unit.kind == Unit.Kind.YEARS) unit.n * 12 else unit.n
    val (y0, m0, _) = civil(Math.floorDiv(lo, 86_400L))
    var k = Math.floorDiv(y0 * 12 + m0 - 1, months) * months
    while (true) {
        val y = Math.floorDiv(k, 12L)
        val m = Math.floorMod(k, 12L) + 1
        val t = daysFromCivil(y, m, 1) * 86_400
        if (t > hi || out.size >= 400) break
        if (t >= lo) out += (t - offset) to (if (m == 1L) y.toString() else MONTHS[(m - 1).toInt()])
        k += months
    }
    return out
}

/** [ticks] of a fixed step (seconds up to weeks), from local [lo] to [hi]. */
private fun stepTicks(unit: Unit, lo: Long, hi: Long, offset: Long): Ticks {
    val out = mutableListOf<Pair<Long, String>>()
    val step = unit.approxSecs().roundToLong()
    // Days and weeks from midnight; a week from a Monday.
    val base = if (unit.kind == Unit.Kind.DAYS && unit.n == 7L) 4 * 86_400L else 0L
    var t = Math.floorDiv(lo - base, step) * step + base
    while (t <= hi && out.size < 400) {
        if (t >= lo) {
            val secs = Math.floorMod(t, 86_400L)
            val label = when {
                secs == 0L -> civil(Math.floorDiv(t, 86_400L)).let { (_, m, d) -> "${MONTHS[(m - 1).toInt()]} $d" }
                secs % 60 != 0L -> clock(secs, true)
                else -> clock(secs, false)
            }
            out += (t - offset) to label
        }
        t += step
    }
    return out
}

/**
 * The ruler's two tiers for fine ticks of [unit] from [from] to [to]: the fine ticks, labelled
 * within the coarse ones, and the coarse ones (each day, month or year), the one the view starts
 * inside first.
 */
fun tiers(unit: Unit, from: Double, to: Double, offset: Long): Pair<Ticks, Ticks> {
    val fine = ticks(unit, from, to, offset).map { (t, _) ->
        val local = t + offset
        val (y, m, d) = civil(Math.floorDiv(local, 86_400L))
        val secs = Math.floorMod(local, 86_400L)
        t to when (unit.kind) {
            Unit.Kind.SECONDS -> clock(secs, true)
            Unit.Kind.MINUTES, Unit.Kind.HOURS -> clock(secs, false)
            Unit.Kind.DAYS -> d.toString()
            Unit.Kind.MONTHS -> MONTHS[(m - 1).toInt()]
            Unit.Kind.YEARS -> y.toString()
        }
    }
    val coarse = when (unit.kind) {
        Unit.Kind.SECONDS, Unit.Kind.MINUTES, Unit.Kind.HOURS -> Unit(Unit.Kind.DAYS, 1)
        Unit.Kind.DAYS -> Unit(Unit.Kind.MONTHS, 1)
        Unit.Kind.MONTHS -> Unit(Unit.Kind.YEARS, 1)
        Unit.Kind.YEARS -> return fine to emptyList()
    }
    val big = ticks(coarse, from - coarse.approxSecs() * 1.1, to, offset).map { (t, _) ->
        val days = Math.floorDiv(t + offset, 86_400L)
        val (y, m, d) = civil(days)
        t to when (unit.kind) {
            Unit.Kind.SECONDS, Unit.Kind.MINUTES, Unit.Kind.HOURS -> "${DAYS[weekday(days)]} ${MONTHS[(m - 1).toInt()]} $d, $y"
            Unit.Kind.DAYS -> "${MONTHS[(m - 1).toInt()]} $y"
            else -> y.toString()
        }
    }
    return fine to big
}

/** The span from [from] to [to] in words: "Mar 12 – Jun 3, 2026". */
fun spanWords(from: Double, to: Double, offset: Long): String {
    fun day(t: Double) = civil(Math.floorDiv(floor(t).toLong() + offset, 86_400L))
    val (y0, m0, d0) = day(from)
    val (y1, m1, d1) = day(to)
    val a = MONTHS[(m0 - 1).toInt()]
    val b = MONTHS[(m1 - 1).toInt()]
    return when {
        y0 == y1 && m0 == m1 && d0 == d1 -> "$a $d0, $y0"
        y0 == y1 -> "$a $d0 – $b $d1, $y1"
        else -> "$a $d0, $y0 – $b $d1, $y1"
    }
}

/**
 * What a slot of [level] starting at [start] says on the ruler, and the span around it the
 * ruler's coarse tier marks: what it says, the span's key, and the span's words.
 */
fun slotWords(level: Level, start: Double, offset: Long): Triple<String, Long, String> {
    val local = floor(start).toLong() + offset
    val days = Math.floorDiv(local, 86_400L)
    val (y, m, d) = civil(days)
    val mon = MONTHS[(m - 1).toInt()]
    return when (level) {
        Level.EACH -> Triple(clock(Math.floorMod(local, 86_400L), true), days, "${DAYS[weekday(days)]} $mon $d, $y")
        Level.HOUR -> Triple(clock(Math.floorMod(local, 86_400L), false), days, "${DAYS[weekday(days)]} $mon $d, $y")
        Level.DAY -> Triple("${DAYS[weekday(days)]} $d", y * 12 + m, "$mon $y")
        Level.WEEK -> Triple("$mon $d", y * 12 + m, "$mon $y")
        Level.MONTH -> Triple(mon, y, y.toString())
        Level.YEAR -> Triple(y.toString(), 0, "")
    }
}
