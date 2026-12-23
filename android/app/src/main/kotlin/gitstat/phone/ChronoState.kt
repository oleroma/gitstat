package gitstat.phone

import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import gitstat.core.Commit
import gitstat.core.Level
import gitstat.core.Repo
import gitstat.core.Scale
import gitstat.core.Slots
import gitstat.core.Was
import gitstat.core.moment
import gitstat.core.settle
import gitstat.core.snap
import kotlin.math.abs
import kotlin.math.exp
import kotlin.math.ln
import kotlin.math.pow

/*
 * The horizontal view's chronology, as the PC's panel has it (src/timeline/chrono.rs): a row
 * opened grows into a strip laid out in time on a ruler every open row shares. Its dots glide
 * from their even steps to when their commits were made; a pinch zooms the ruler about the
 * point between the fingers, which stays exactly put on every frame, down to a second a card
 * wide; a drag pans it. A button lays the strip out side by side instead, each commit in its
 * own slot, or each hour, day, week, month or year in one; a pinch there goes finer or
 * coarser. The layouts morph into each other. Times are
 * System.nanoTime(), as frames are.
 */

/** How long a row takes to open into its chronology, or close; and a layout to morph. */
private const val MORPH_NS = 340_000_000L
/** A zoom's glide. */
private const val ZOOM_NS = 160_000_000L
/** How long a stack takes to open over its row, or shut. */
const val EXPAND_NS = 220_000_000L
/** One step of zoom (side by side, a pinch this much goes a level finer or coarser). */
const val ZOOM_STEP = 1.3
/** The farthest the ruler zooms out: seconds per px, a month a px. */
private const val MAX_SPP = 86_400.0 * 30
/** Opened alone, a row's newest this many commits fill its strip. */
private const val FIT = 20

/** Something opening (to 1) or closing (to 0): from where along a straight time line, since when, over how long. */
data class Morph(val open: Boolean, val from: Float, val start: Long, val over: Long) {
    fun linear(now: Long): Float {
        val d = ((now - start).coerceAtLeast(0)).toFloat() / over
        return if (open) minOf(from + d, 1f) else maxOf(from - d, 0f)
    }

    /** How far open it shows at [now], eased the same both ways, and whether it is on its way. */
    fun shown(now: Long): Pair<Float, Boolean> {
        val l = linear(now)
        val moving = if (open) l < 1f else l > 0f
        return l * l * (3 - 2 * l) to moving
    }
}

private data class Glide(val spp: Double, val pan: Double, val anchor: Double, val start: Long, val over: Long)

/** What a zoom keeps put while it glides: a time, at [x] px from the left end of a strip [right] px wide. */
private data class Pivot(val time: Double, val x: Float, val right: Float)

/** The ruler every open row shares: seconds per px, px panned into the past, the newest open commit's time at the right end; laid out in slots at [level]. */
private data class Ruler(
    val spp: Double = 3_600.0,
    val pan: Double = 0.0,
    val anchor: Double = 0.0,
    val glide: Glide? = null,
    val pivot: Pivot? = null,
    val level: Level? = null,
)

/** A change of layout: from which (null: in time), at what pan. */
private data class Shift(val from: Level?, val pan: Double, val morph: Morph)

/** A stack's column in the stack view: its commits newest first, and its card's left edge along the strip. */
data class Pile(val ids: List<String>, val left: Float)

/** The stack view: whose row, its stacks oldest first, the one it opened on, and its fading in or out. */
data class Big(val slug: String, val piles: List<Pile>, val start: Int, val morph: Morph)

@Stable
class ChronoState {
    /** The open rows' repos, as the view last gave them. */
    var repos: Map<String, Repo> = emptyMap()

    /** Px: the strips' width, the newest dot's distance from their right end, a slot's width. */
    var right by mutableFloatStateOf(0f)
    var pad = 1f
    var slot = 1f
    /** Seconds per px at the deepest zoom: a second a card wide. */
    private val minSpp get() = 1.0 / slot

    /** Each open row's opening or closing, by repo. */
    val rows = mutableStateMapOf<String, Morph>()
    private var ruler by mutableStateOf(Ruler())
    private var shift by mutableStateOf<Shift?>(null)
    /** Which commit each stack shows, by its newest commit's id; and the commit last chosen, which its stack shows. */
    val picks = mutableStateMapOf<String, Int>()
    var chosen by mutableStateOf<String?>(null)
    var big by mutableStateOf<Big?>(null)

    /** The frame being drawn, and a count of changes: each starts the frames anew. */
    var frame by mutableLongStateOf(System.nanoTime())
    var version by mutableIntStateOf(0)

    private var layouts = HashMap<Level, Pair<List<Pair<Int, Long>>, Slots>>()
    /** A pinch's zoom beyond the deepest, or within a slot layout, gathered towards a step. */
    private var gathered = 1.0

    val layout: Level? get() = ruler.level

    fun isOpen(slug: String): Boolean = rows[slug]?.open == true

    /** How far [slug]'s row is open at the frame. */
    fun shown(slug: String): Float = rows[slug]?.shown(frame)?.first ?: 0f

    /** How far the ruler shows: as far as the most open row. */
    fun rulerShown(): Float = rows.values.maxOfOrNull { it.shown(frame).first } ?: 0f

    fun moving(now: Long): Boolean =
        rows.values.any { it.shown(now).second } ||
            ruler.glide?.let { now - it.start < it.over } == true ||
            shift?.morph?.shown(now)?.second == true ||
            big?.morph?.shown(now)?.second == true

    private fun changed() { version++ }

    private fun plain(r: Ruler): Scale = Scale(r.spp, r.pan, r.anchor, pad, slot)

    private fun rulerAt(now: Long): Scale {
        val r = ruler
        val g = r.glide ?: return plain(r)
        val t = ((now - g.start).coerceAtLeast(0).toFloat() / g.over).coerceAtMost(1f)
        if (t >= 1f) return plain(r)
        // Zoomed in steps of a ratio: glides evenly in its log.
        val spp = exp(ln(g.spp) + (ln(r.spp) - ln(g.spp)) * t)
        val anchor = g.anchor + (r.anchor - g.anchor) * t
        var s = Scale(spp, g.pan + (r.pan - g.pan) * t, anchor, pad, slot)
        // A zoom's pivot stays exactly where it is on every frame, not only where the glide ends.
        r.pivot?.let { p ->
            s = s.copy(pan = 0.0)
            s = s.copy(pan = (p.x - s.x(p.right, p.time)).toDouble())
        }
        return s
    }

    /** The ruler as it shows at [now]: in slots past the deepest zoom, and on its way from one layout to another. */
    fun scale(now: Long = frame): Scale {
        var s = rulerAt(now).copy(slots = ruler.level?.let { slotsFor(it) })
        shift?.let { sh ->
            val (e, _) = sh.morph.shown(now)
            if (e < 1f) s = s.copy(was = Was(sh.from?.let { slotsFor(it) }, sh.pan, e))
        }
        return s
    }

    private fun openRepos(): List<Repo> = rows.filter { it.value.open }.keys.mapNotNull { repos[it] }

    /**
     * The rows the slots are laid out for, by repo: the open ones, or while the last of them
     * closes, that one, so its commits glide home from their slots.
     */
    private var ruled: List<String> = emptyList()

    /** The slots of the [ruled] rows' commits at [level], kept until their history changes. */
    private fun slotsFor(level: Level): Slots {
        val open = ruled.mapNotNull { repos[it] }
        val key = open.map { it.commits.size to (it.commits.firstOrNull()?.time ?: 0) }
        layouts[level]?.let { (k, s) -> if (k == key) return s }
        val offset = localOffset()
        val s = Slots.of(level, open.flatMap { r -> r.commits.indices.map { moment(r.commits, it) } }, offset)
        layouts[level] = key to s
        return s
    }

    private fun glideFrom(now: Long, over: Long) {
        val s = rulerAt(now)
        ruler = ruler.copy(glide = Glide(s.spp, s.pan, s.anchor, now, over), pivot = null)
    }

    /** Whatever glides ends where it shows at [now]. */
    private fun settleAt(now: Long) {
        val s = rulerAt(now)
        ruler = ruler.copy(spp = s.spp, pan = s.pan, anchor = s.anchor, glide = null, pivot = null)
    }

    private fun newest(commits: List<Commit>): Long? = commits.take(32).maxOfOrNull { it.time }

    private fun openNewest(): Long? = openRepos().mapNotNull { newest(it.commits) }.maxOrNull()

    /** Opens [slug]'s row into its chronology, or closes it ([open] to say which). */
    fun toggle(slug: String, open: Boolean = !isOpen(slug)) {
        if (open == isOpen(slug) && rows.containsKey(slug)) return
        val now = System.nanoTime()
        val alone = rows.none { it.value.open }
        val from = rows[slug]?.linear(now) ?: 0f
        rows[slug] = Morph(open, from, now, MORPH_NS)
        rows.filter { it.value.open }.keys.toList().let { if (it.isNotEmpty()) ruled = it }
        val repo = repos[slug]
        if (open && alone && repo != null) {
            // The first open row sets the ruler: its newest commits across its strip.
            val top = newest(repo.commits)
            if (top != null) {
                val n = minOf(repo.commits.size, FIT)
                val oldest = repo.commits.take(n).minOf { it.time }
                val room = maxOf(right - 2 * pad, 2 * pad)
                val span = maxOf(top - oldest, 60L).toDouble()
                ruler = Ruler(spp = (span / room).coerceIn(minSpp, MAX_SPP), anchor = top.toDouble(), level = ruler.level)
                shift = null
            }
        } else {
            // The right end follows the newest open row's newest commit.
            openNewest()?.let { top ->
                if (abs(top - ruler.anchor) > 0.5) {
                    glideFrom(now, MORPH_NS)
                    ruler = ruler.copy(anchor = top.toDouble())
                }
            }
        }
        if (!open && big?.slug == slug) big = null
        changed()
    }

    /** A row's closing has ended: it leaves. */
    fun closed(slug: String) {
        if (rows[slug]?.open == false) rows.remove(slug)
    }

    /** The layout: in time (null), or in slots at a level; changed about [x] px along the strip, where what shows stays put. */
    fun layOut(to: Level?, x: Float) {
        if (ruler.level == to) return
        val now = System.nanoTime()
        val time = scale(now).time(right, x)
        settleAt(now)
        val from = ruler.level to ruler.pan
        ruler = ruler.copy(level = to)
        val new = Scale(ruler.spp, 0.0, ruler.anchor, pad, slot, slots = to?.let { slotsFor(it) })
        ruler = ruler.copy(pan = (x - new.x(right, time)).toDouble())
        shift = Shift(from.first, from.second, Morph(true, 0f, now, MORPH_NS))
        gathered = 1.0
        big = null
        changed()
    }

    /** The level side by side lays the strip out at, kept while the timeline shows. */
    var sideLevel by mutableStateOf(Level.EACH)
        private set

    /** Side by side at [level], about [x]. */
    fun side(level: Level, x: Float) {
        sideLevel = level
        layOut(level, x)
    }

    /** The button: the timeline, or side by side at the level it had, about [x]. */
    fun toggleSide(x: Float) {
        if (ruler.level == null) layOut(sideLevel, x) else layOut(null, x)
    }

    private fun shifting(now: Long) = shift?.morph?.shown(now)?.second == true

    /** Zooms by [notches] steps (in: positive) about [x], gliding (a stack's count tapped). */
    fun zoom(notches: Double, x: Float) {
        val now = System.nanoTime()
        if (shifting(now)) return
        ruler.level?.let { level ->
            // Side by side, a step in goes finer and a step out coarser; it never leaves for the timeline.
            (if (notches > 0) level.finer() else level.coarser())?.let { side(it, x) }
            return
        }
        // In the timeline, it stops at the deepest zoom.
        val to = snap(ruler.spp, (ruler.spp / ZOOM_STEP.pow(notches)).coerceIn(minSpp, MAX_SPP), maxOf(right - 2 * pad, 1f))
        if (abs(to - ruler.spp) < 1e-9) return
        glideTo(to, x, now)
    }

    private fun glideTo(to: Double, x: Float, now: Long) {
        val time = scale(now).time(right, x)
        val new = Scale(to, 0.0, ruler.anchor, pad, slot)
        glideFrom(now, ZOOM_NS)
        ruler = ruler.copy(spp = to, pan = (x - new.x(right, time)).toDouble(), pivot = Pivot(time, x, right))
        changed()
    }

    /** A pinch starts: whatever glides stops where it shows. */
    fun pinchStart() {
        settleAt(System.nanoTime())
        gathered = 1.0
        changed()
    }

    /**
     * The fingers spread by [zoom] about [x] and moved [dx] px: in time, the ruler follows them,
     * the time between them staying exactly put; past the deepest zoom, or in slots, a step's
     * worth of pinch changes the layout.
     */
    fun pinch(zoom: Float, x: Float, dx: Float) {
        val now = System.nanoTime()
        if (shifting(now)) return
        val level = ruler.level
        if (level != null) {
            // Side by side: a step's worth of pinch goes finer or coarser.
            gathered *= zoom
            when {
                gathered > ZOOM_STEP -> level.finer()?.let { side(it, x) } ?: run { gathered = ZOOM_STEP }
                gathered < 1 / ZOOM_STEP -> level.coarser()?.let { side(it, x) } ?: run { gathered = 1 / ZOOM_STEP }
                else -> panTo(ruler.pan + dx)
            }
            return
        }
        // In the timeline, the ruler follows the fingers down to the deepest zoom, and stops there.
        val time = scale(now).time(right, x)
        val to = (ruler.spp / zoom).coerceIn(minSpp, MAX_SPP)
        val new = Scale(to, 0.0, ruler.anchor, pad, slot)
        ruler = ruler.copy(spp = to, pan = (x - new.x(right, time)).toDouble() + dx, glide = null, pivot = null)
        changed()
    }

    /** The pinch let go about [x]: near a day, a week or a year across, it settles there. */
    fun pinchEnd(x: Float) {
        if (ruler.level != null) return
        val to = settle(ruler.spp, maxOf(right - 2 * pad, 1f))
        if (abs(to - ruler.spp) > 1e-9) glideTo(to, x, System.nanoTime())
    }

    /**
     * The pan the ruler may have: the open rows' newest commit kept in view on its left and their
     * oldest on its right. Past the newest end only as far as a zoom has already left it.
     */
    private fun panBounds(): Pair<Double, Double> {
        val open = openRepos()
        val top = open.mapNotNull { newest(it.commits) }.maxOrNull()?.let { it + 0.999 }
        val oldest = open.mapNotNull { r -> r.commits.minOfOrNull { it.time } }.minOrNull()?.toDouble()
        val at = Scale(ruler.spp, 0.0, ruler.anchor, pad, slot, slots = ruler.level?.let { slotsFor(it) })
        val floor = minOf(ruler.pan, 0.0)
        val lo = top?.let { maxOf(floor, (pad - at.x(right, it)).toDouble()) } ?: floor
        val hi = oldest?.let { maxOf((right - pad - at.x(right, it)).toDouble(), lo) } ?: Double.POSITIVE_INFINITY
        return lo to hi
    }

    /** Pans to [pan] px into the past, at once: true when it reached it, false at an end. */
    fun panTo(pan: Double): Boolean {
        val now = System.nanoTime()
        if (ruler.glide != null) settleAt(now)
        val (lo, hi) = panBounds()
        val to = pan.coerceIn(lo, hi)
        ruler = ruler.copy(pan = to, pivot = null)
        changed()
        return abs(to - pan) < 0.5
    }

    val pan: Double get() = ruler.pan

    /** Opens the stack view over [slug]'s row: its stacks [piles], oldest first, at [start]; or shuts the open one. */
    fun toggleBig(slug: String, piles: List<Pile>, start: Int) {
        val now = System.nanoTime()
        val b = big
        big = if (b != null && b.morph.open) {
            b.copy(morph = Morph(false, b.morph.linear(now), now, EXPAND_NS))
        } else {
            Big(slug, piles, start, Morph(true, b?.morph?.linear(now) ?: 0f, now, EXPAND_NS))
        }
        changed()
    }

    /** The stack view shuts. */
    fun shutBig() {
        val b = big ?: return
        if (b.morph.open) toggleBig(b.slug, b.piles, b.start)
    }

    fun bigShut() {
        val b = big ?: return
        if (!b.morph.open && !b.morph.shown(frame).second) big = null
    }

    /** Puts the [k]th commit of the stack led by [lead] on top, and makes [id] the chosen one. */
    fun pick(lead: String, k: Int, id: String) {
        picks[lead] = k
        chosen = id
        changed()
    }
}

/** Seconds local time is ahead of UTC now. */
fun localOffset(): Long = java.util.TimeZone.getDefault().getOffset(System.currentTimeMillis()) / 1000L
